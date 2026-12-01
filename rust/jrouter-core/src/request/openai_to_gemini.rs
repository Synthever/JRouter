use crate::capabilities::is_gemini4_model;
use crate::concerns::json::js_truthy;
use crate::entropy::RequestEntropy;
use crate::formats::gemini::{
    clean_json_schema_for_antigravity, convert_openai_content_to_parts, default_safety_settings,
    extract_text_content, generate_project_id, generate_request_id, generate_session_id,
    normalize_gemini_contents, thinking_signatures, try_parse_json,
};
use crate::request::openai_to_claude::openai_to_claude_for_antigravity;
use crate::session::{derive_session_id, to_numeric_session_id};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GeminiCredentials {
    #[serde(alias = "_clientSessionId")]
    pub client_session_id: Option<String>,
    pub project_id: Option<String>,
    pub email: Option<String>,
    pub connection_id: Option<String>,
    /// Pre-resolved thought signatures keyed by original `tool_call_id`.
    pub thought_signatures: HashMap<String, String>,
}

/// Sanitize function names for Gemini API (`^[a-zA-Z_][a-zA-Z0-9_.:-]{0,63}$`).
pub fn sanitize_gemini_function_name(name: &str) -> String {
    if name.is_empty() {
        return "_unknown".to_string();
    }
    let mut sanitized: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if !sanitized
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        sanitized.insert(0, '_');
    }
    sanitized.chars().take(64).collect()
}

struct ToolCallIdUniquifier {
    used: HashSet<String>,
}

impl ToolCallIdUniquifier {
    fn new() -> Self {
        Self {
            used: HashSet::new(),
        }
    }

    fn next(&mut self, id: Option<&str>) -> Option<String> {
        let id = id.filter(|s| !s.is_empty())?;
        if !self.used.contains(id) {
            self.used.insert(id.to_string());
            return Some(id.to_string());
        }
        let mut n = 2usize;
        loop {
            let candidate = format!("{id}-{n}");
            if !self.used.contains(&candidate) {
                self.used.insert(candidate.clone());
                return Some(candidate);
            }
            n += 1;
        }
    }
}

struct PendingToolCall {
    orig_id: Option<String>,
    emit_id: Option<String>,
    name: Option<String>,
}

fn openai_to_gemini_base(
    model: &str,
    body: &Value,
    _stream: bool,
    signature: &str,
    credentials: Option<&GeminiCredentials>,
) -> Value {
    let mut result = Map::new();
    result.insert("model".to_string(), Value::String(model.to_string()));
    result.insert("contents".to_string(), Value::Array(Vec::new()));

    let mut generation_config = Map::new();
    let allow_sampling = !is_gemini4_model(model);
    if allow_sampling && let Some(v) = body.get("temperature") {
        generation_config.insert("temperature".to_string(), v.clone());
    }
    if allow_sampling && let Some(v) = body.get("top_p") {
        generation_config.insert("topP".to_string(), v.clone());
    }
    if allow_sampling && let Some(v) = body.get("top_k") {
        generation_config.insert("topK".to_string(), v.clone());
    }
    if let Some(v) = body.get("max_tokens") {
        generation_config.insert("maxOutputTokens".to_string(), v.clone());
    }
    result.insert(
        "generationConfig".to_string(),
        Value::Object(generation_config),
    );
    result.insert("safetySettings".to_string(), default_safety_settings());

    let messages = body.get("messages").and_then(Value::as_array);

    // Build tool_call_id -> name map
    let mut tc_id_to_name: HashMap<String, String> = HashMap::new();
    if let Some(msgs) = messages {
        for msg in msgs {
            if msg.get("role").and_then(Value::as_str) == Some("assistant")
                && let Some(tcs) = msg.get("tool_calls").and_then(Value::as_array)
            {
                for tc in tcs {
                    if tc.get("type").and_then(Value::as_str) == Some("function")
                        && let Some(id) = tc
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        && let Some(name) = tc
                            .get("function")
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    {
                        tc_id_to_name.insert(id.to_string(), name.to_string());
                    }
                }
            }
        }
    }

    // Build queued tool responses cache (#4273)
    let mut tool_responses: HashMap<String, Vec<Value>> = HashMap::new();
    if let Some(msgs) = messages {
        for msg in msgs {
            if msg.get("role").and_then(Value::as_str) == Some("tool")
                && let Some(tc_id) = msg
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            {
                let content = msg.get("content").cloned().unwrap_or(Value::Null);
                tool_responses
                    .entry(tc_id.to_string())
                    .or_default()
                    .push(content);
            }
        }
    }
    let mut tool_response_cursor: HashMap<String, usize> = HashMap::new();
    let mut uniquifier = ToolCallIdUniquifier::new();

    let mut contents: Vec<Value> = Vec::new();
    let mut system_parts: Vec<Value> = Vec::new();

    if let Some(msgs) = messages {
        for (i, msg) in msgs.iter().enumerate() {
            let role = msg.get("role").and_then(Value::as_str);
            let content = msg.get("content").unwrap_or(&Value::Null);

            match role {
                Some("system" | "developer") => {
                    let text = if let Some(s) = content.as_str() {
                        s.to_string()
                    } else {
                        extract_text_content(content, "")
                    };
                    system_parts.push(json!({ "text": text }));
                }
                Some("user") => {
                    let parts = convert_openai_content_to_parts(content);
                    if !parts.is_empty() {
                        contents.push(json!({ "role": "user", "parts": parts }));
                    }
                }
                Some("assistant") => {
                    let mut parts: Vec<Value> = Vec::new();

                    if let Some(rc) = msg.get("reasoning_content").filter(|v| js_truthy(v)) {
                        parts.push(json!({ "thought": true, "text": rc }));
                        parts.push(json!({ "thoughtSignature": signature, "text": "" }));
                    }

                    if js_truthy(content) {
                        let text = if let Some(s) = content.as_str() {
                            s.to_string()
                        } else {
                            extract_text_content(content, "")
                        };
                        if !text.is_empty() {
                            parts.push(json!({ "text": text }));
                        }
                    }

                    if let Some(tool_calls) = msg.get("tool_calls").and_then(Value::as_array) {
                        let mut pending_calls: Vec<PendingToolCall> = Vec::new();
                        let mut first_fc_seen = false;

                        for tc in tool_calls {
                            if tc.get("type").and_then(Value::as_str) != Some("function") {
                                continue;
                            }
                            let func = tc.get("function");
                            let args_input = func
                                .and_then(|f| f.get("arguments"))
                                .filter(|v| js_truthy(v))
                                .cloned()
                                .unwrap_or_else(|| Value::String("{}".to_string()));
                            let args = try_parse_json(&args_input);

                            let orig_id = tc.get("id").and_then(Value::as_str).map(str::to_string);
                            let cached_sig = orig_id.as_deref().and_then(|id| {
                                credentials
                                    .and_then(|c| c.thought_signatures.get(id))
                                    .map(String::as_str)
                                    .filter(|s| !s.is_empty())
                            });
                            let call_sig = cached_sig.or({
                                if !first_fc_seen && !signature.is_empty() {
                                    Some(signature)
                                } else {
                                    None
                                }
                            });
                            first_fc_seen = true;

                            let emit_id = uniquifier.next(orig_id.as_deref());
                            let raw_name = func.and_then(|f| f.get("name")).and_then(Value::as_str);

                            let mut fc = Map::new();
                            if let Some(ref eid) = emit_id {
                                fc.insert("id".to_string(), Value::String(eid.clone()));
                            }
                            fc.insert(
                                "name".to_string(),
                                Value::String(sanitize_gemini_function_name(
                                    raw_name.unwrap_or(""),
                                )),
                            );
                            fc.insert("args".to_string(), args);

                            let mut part = Map::new();
                            part.insert("functionCall".to_string(), Value::Object(fc));
                            if let Some(sig) = call_sig {
                                part.insert(
                                    "thoughtSignature".to_string(),
                                    Value::String(sig.to_string()),
                                );
                            }
                            parts.push(Value::Object(part));

                            pending_calls.push(PendingToolCall {
                                orig_id,
                                emit_id,
                                name: raw_name.map(str::to_string),
                            });
                        }

                        if !parts.is_empty() {
                            contents.push(json!({ "role": "model", "parts": parts }));
                        }

                        let is_intermediate = i + 1 < msgs.len();
                        let has_actual_responses = pending_calls.iter().any(|pc| {
                            pc.orig_id.as_deref().is_some_and(|oid| {
                                let cur = tool_response_cursor.get(oid).copied().unwrap_or(0);
                                let total = tool_responses.get(oid).map_or(0, Vec::len);
                                cur < total
                            })
                        });

                        if has_actual_responses || is_intermediate {
                            let mut tool_parts: Vec<Value> = Vec::new();
                            for pc in pending_calls {
                                let resp = if let Some(ref oid) = pc.orig_id {
                                    let cur = tool_response_cursor.get(oid).copied().unwrap_or(0);
                                    if let Some(queue) = tool_responses.get(oid)
                                        && cur < queue.len()
                                    {
                                        tool_response_cursor.insert(oid.clone(), cur + 1);
                                        queue[cur].clone()
                                    } else {
                                        Value::String(String::new())
                                    }
                                } else {
                                    Value::String(String::new())
                                };

                                let resolved_name = pc
                                    .name
                                    .as_deref()
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                                    .or_else(|| {
                                        pc.orig_id
                                            .as_deref()
                                            .and_then(|oid| tc_id_to_name.get(oid))
                                            .cloned()
                                    })
                                    .unwrap_or_else(|| {
                                        let oid = pc.orig_id.as_deref().unwrap_or("");
                                        let parts: Vec<&str> = oid.split('-').collect();
                                        if parts.len() > 2 {
                                            parts[..parts.len() - 2].join("-")
                                        } else {
                                            oid.to_string()
                                        }
                                    });

                                let parsed = try_parse_json(&resp);
                                let parsed_resp = if parsed.is_null() {
                                    json!({ "result": resp })
                                } else if !parsed.is_object() && !parsed.is_array() {
                                    json!({ "result": parsed })
                                } else {
                                    parsed
                                };

                                let mut fr = Map::new();
                                if let Some(eid) = pc.emit_id {
                                    fr.insert("id".to_string(), Value::String(eid));
                                }
                                fr.insert(
                                    "name".to_string(),
                                    Value::String(sanitize_gemini_function_name(&resolved_name)),
                                );
                                fr.insert("response".to_string(), json!({ "result": parsed_resp }));
                                tool_parts.push(json!({ "functionResponse": Value::Object(fr) }));
                            }
                            if !tool_parts.is_empty() {
                                contents.push(json!({ "role": "user", "parts": tool_parts }));
                            }
                        }
                    } else if !parts.is_empty() {
                        contents.push(json!({ "role": "model", "parts": parts }));
                    }
                }
                _ => {}
            }
        }
    }

    if !system_parts.is_empty() {
        result.insert(
            "systemInstruction".to_string(),
            json!({ "role": "user", "parts": system_parts }),
        );
    }

    // Convert tools
    if let Some(tools) = body.get("tools").and_then(Value::as_array)
        && !tools.is_empty()
    {
        let mut function_declarations: Vec<Value> = Vec::new();
        for t in tools {
            if t.get("name").is_some_and(js_truthy)
                && let Some(input_schema) = t.get("input_schema").filter(|v| js_truthy(v))
            {
                let mut cleaned = input_schema.clone();
                clean_json_schema_for_antigravity(&mut cleaned);
                let name = t.get("name").and_then(Value::as_str).unwrap_or("");
                let desc = t.get("description").and_then(Value::as_str).unwrap_or("");
                function_declarations.push(json!({
                    "name": sanitize_gemini_function_name(name),
                    "description": desc,
                    "parameters": cleaned
                }));
            } else if t.get("type").and_then(Value::as_str) == Some("function")
                && let Some(fn_obj) = t.get("function").filter(|v| js_truthy(v))
            {
                let mut cleaned = fn_obj
                    .get("parameters")
                    .filter(|v| js_truthy(v))
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                clean_json_schema_for_antigravity(&mut cleaned);
                let name = fn_obj.get("name").and_then(Value::as_str).unwrap_or("");
                let desc = fn_obj
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                function_declarations.push(json!({
                    "name": sanitize_gemini_function_name(name),
                    "description": desc,
                    "parameters": cleaned
                }));
            }
        }

        if !function_declarations.is_empty() {
            result.insert(
                "tools".to_string(),
                json!([{ "functionDeclarations": function_declarations }]),
            );
        }
    }

    let normalized = normalize_gemini_contents(&contents, Some(model));
    result.insert("contents".to_string(), Value::Array(normalized));
    Value::Object(result)
}

/// Port of `openaiToGeminiRequest` (`open-sse/translator/request/openai-to-gemini.js`).
pub fn openai_to_gemini_request(
    model: &str,
    body: &Value,
    stream: bool,
    credentials: Option<&GeminiCredentials>,
    _entropy: &mut RequestEntropy,
) -> Value {
    let sig = &thinking_signatures().default_thinking_ag_signature;
    openai_to_gemini_base(model, body, stream, sig, credentials)
}

/// Port of `openaiToGeminiCLIRequest` (`open-sse/translator/request/openai-to-gemini.js`).
pub fn openai_to_gemini_cli_request(
    model: &str,
    body: &Value,
    stream: bool,
    credentials: Option<&GeminiCredentials>,
    _entropy: &mut RequestEntropy,
) -> Value {
    let sig = &thinking_signatures().default_thinking_gemini_cli_signature;
    let mut gemini = openai_to_gemini_base(model, body, stream, sig, credentials);

    if let Some(tools) = gemini.get_mut("tools").and_then(Value::as_array_mut)
        && let Some(first_tool) = tools.first_mut()
        && let Some(decls) = first_tool
            .get_mut("functionDeclarations")
            .and_then(Value::as_array_mut)
    {
        for fn_val in decls {
            if let Some(params) = fn_val.get_mut("parameters").filter(|p| js_truthy(p)) {
                clean_json_schema_for_antigravity(params);
            }
        }
    }

    gemini
}

/// Port of `wrapInCloudCodeEnvelope` (`open-sse/translator/request/openai-to-gemini.js`).
pub fn wrap_in_cloud_code_envelope(
    model: &str,
    gemini_cli: &Value,
    credentials: Option<&GeminiCredentials>,
    is_antigravity: bool,
    entropy: &mut RequestEntropy,
) -> Value {
    let project_id = credentials
        .and_then(|c| c.project_id.as_deref())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| generate_project_id(entropy));

    let request_id = if is_antigravity {
        format!("agent-{}", entropy.next_uuid())
    } else {
        generate_request_id(entropy)
    };

    let session_id =
        to_numeric_session_id(credentials.and_then(|c| c.client_session_id.as_deref()))
            .unwrap_or_else(|| {
                if is_antigravity {
                    let conn = credentials.and_then(|c| {
                        c.email
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .or_else(|| c.connection_id.as_deref().filter(|s| !s.is_empty()))
                    });
                    derive_session_id(conn, entropy)
                } else {
                    generate_session_id(entropy)
                }
            });

    let mut req = Map::new();
    req.insert("sessionId".to_string(), Value::String(session_id));
    if let Some(contents) = gemini_cli.get("contents") {
        req.insert("contents".to_string(), contents.clone());
    }
    if let Some(si) = gemini_cli.get("systemInstruction") {
        req.insert("systemInstruction".to_string(), si.clone());
    }
    if let Some(gc) = gemini_cli.get("generationConfig") {
        req.insert("generationConfig".to_string(), gc.clone());
    }
    if let Some(tools) = gemini_cli.get("tools") {
        req.insert("tools".to_string(), tools.clone());
    }

    if !is_antigravity && let Some(ss) = gemini_cli.get("safetySettings") {
        req.insert("safetySettings".to_string(), ss.clone());
    }

    if gemini_cli
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|t| !t.is_empty())
    {
        req.insert(
            "toolConfig".to_string(),
            json!({ "functionCallingConfig": { "mode": "VALIDATED" } }),
        );
    }

    json!({
        "project": project_id,
        "model": model,
        "userAgent": if is_antigravity { "antigravity" } else { "gemini-cli" },
        "requestId": request_id,
        "request": Value::Object(req),
    })
}

/// Port of `wrapInCloudCodeEnvelopeForClaude` (`open-sse/translator/request/openai-to-gemini.js`).
pub fn wrap_in_cloud_code_envelope_for_claude(
    model: &str,
    claude_request: &Value,
    credentials: Option<&GeminiCredentials>,
    signature: &str,
    entropy: &mut RequestEntropy,
) -> Value {
    let project_id = credentials
        .and_then(|c| c.project_id.as_deref())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| generate_project_id(entropy));

    let request_id = format!("agent-{}", entropy.next_uuid());

    let session_id =
        to_numeric_session_id(credentials.and_then(|c| c.client_session_id.as_deref()))
            .unwrap_or_else(|| {
                let conn = credentials.and_then(|c| {
                    c.email
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .or_else(|| c.connection_id.as_deref().filter(|s| !s.is_empty()))
                });
                derive_session_id(conn, entropy)
            });

    let temperature = claude_request
        .get("temperature")
        .filter(|v| js_truthy(v))
        .cloned()
        .unwrap_or_else(|| json!(1));
    let max_output_tokens = claude_request
        .get("max_tokens")
        .filter(|v| js_truthy(v))
        .cloned()
        .unwrap_or_else(|| json!(4096));

    let mut tool_use_id_to_name: HashMap<String, String> = HashMap::new();
    if let Some(messages) = claude_request.get("messages").and_then(Value::as_array) {
        for msg in messages {
            if let Some(content) = msg.get("content").and_then(Value::as_array) {
                for block in content {
                    if block.get("type").and_then(Value::as_str) == Some("tool_use")
                        && let Some(id) = block
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        && let Some(name) = block
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    {
                        tool_use_id_to_name.insert(id.to_string(), name.to_string());
                    }
                }
            }
        }
    }

    let mut contents: Vec<Value> = Vec::new();
    if let Some(messages) = claude_request.get("messages").and_then(Value::as_array) {
        for msg in messages {
            let mut parts: Vec<Value> = Vec::new();
            if let Some(arr) = msg.get("content").and_then(Value::as_array) {
                let mut first_tool_use_seen = false;
                for block in arr {
                    match block.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            parts.push(json!({
                                "text": block.get("text").cloned().unwrap_or(Value::Null)
                            }));
                        }
                        Some("tool_use") => {
                            let id = block.get("id").and_then(Value::as_str);
                            let cached_sig = id.and_then(|bid| {
                                credentials
                                    .and_then(|c| c.thought_signatures.get(bid))
                                    .map(String::as_str)
                                    .filter(|s| !s.is_empty())
                            });
                            let call_sig = cached_sig.or({
                                if !first_tool_use_seen && !signature.is_empty() {
                                    Some(signature)
                                } else {
                                    None
                                }
                            });
                            first_tool_use_seen = true;

                            let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                            let args = block
                                .get("input")
                                .filter(|v| js_truthy(v))
                                .cloned()
                                .unwrap_or_else(|| json!({}));

                            let mut fc = Map::new();
                            fc.insert(
                                "id".to_string(),
                                block.get("id").cloned().unwrap_or(Value::Null),
                            );
                            fc.insert(
                                "name".to_string(),
                                Value::String(sanitize_gemini_function_name(name)),
                            );
                            fc.insert("args".to_string(), args);

                            let mut part = Map::new();
                            part.insert("functionCall".to_string(), Value::Object(fc));
                            if let Some(sig) = call_sig {
                                part.insert(
                                    "thoughtSignature".to_string(),
                                    Value::String(sig.to_string()),
                                );
                            }
                            parts.push(Value::Object(part));
                        }
                        Some("tool_result") => {
                            let content_val = match block.get("content") {
                                Some(Value::Array(items)) => {
                                    let joined = items
                                        .iter()
                                        .map(|c| {
                                            if c.get("type").and_then(Value::as_str) == Some("text")
                                            {
                                                c.get("text")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("")
                                                    .to_string()
                                            } else {
                                                serde_json::to_string(c).unwrap_or_default()
                                            }
                                        })
                                        .collect::<Vec<_>>()
                                        .join("\n");
                                    Value::String(joined)
                                }
                                Some(other) => other.clone(),
                                None => Value::Null,
                            };

                            let tuid = block.get("tool_use_id").and_then(Value::as_str);
                            let resolved_name = tuid
                                .and_then(|id| tool_use_id_to_name.get(id))
                                .map(|n| sanitize_gemini_function_name(n))
                                .unwrap_or_else(|| "tool".to_string());

                            let parsed = try_parse_json(&content_val);
                            let resp_val = if js_truthy(&parsed) {
                                parsed
                            } else {
                                content_val
                            };

                            parts.push(json!({
                                "functionResponse": {
                                    "id": block.get("tool_use_id").cloned().unwrap_or(Value::Null),
                                    "name": resolved_name,
                                    "response": { "result": resp_val }
                                }
                            }));
                        }
                        _ => {}
                    }
                }
            } else if let Some(s) = msg.get("content").and_then(Value::as_str) {
                parts.push(json!({ "text": s }));
            }

            if !parts.is_empty() {
                let role = if msg.get("role").and_then(Value::as_str) == Some("assistant") {
                    "model"
                } else {
                    "user"
                };
                contents.push(json!({ "role": role, "parts": parts }));
            }
        }
    }

    let mut req = Map::new();
    req.insert("sessionId".to_string(), Value::String(session_id));
    req.insert(
        "contents".to_string(),
        Value::Array(normalize_gemini_contents(&contents, Some(model))),
    );
    req.insert(
        "generationConfig".to_string(),
        json!({
            "temperature": temperature,
            "maxOutputTokens": max_output_tokens
        }),
    );

    if let Some(tools) = claude_request.get("tools").and_then(Value::as_array) {
        let mut function_declarations: Vec<Value> = Vec::new();
        for tool in tools {
            if let Some(name) = tool
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                && let Some(input_schema) = tool.get("input_schema").filter(|v| js_truthy(v))
            {
                let mut cleaned = input_schema.clone();
                clean_json_schema_for_antigravity(&mut cleaned);
                let desc = tool
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                function_declarations.push(json!({
                    "name": sanitize_gemini_function_name(name),
                    "description": desc,
                    "parameters": cleaned
                }));
            }
        }
        if !function_declarations.is_empty() {
            req.insert(
                "tools".to_string(),
                json!([{ "functionDeclarations": function_declarations }]),
            );
            req.insert(
                "toolConfig".to_string(),
                json!({ "functionCallingConfig": { "mode": "VALIDATED" } }),
            );
        }
    }

    let mut system_parts: Vec<Value> = Vec::new();
    match claude_request.get("system") {
        Some(Value::Array(arr)) => {
            for block in arr {
                if let Some(t) = block
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    system_parts.push(json!({ "text": t }));
                }
            }
        }
        Some(Value::String(s)) if !s.is_empty() => {
            system_parts.push(json!({ "text": s }));
        }
        _ => {}
    }
    if !system_parts.is_empty() {
        req.insert(
            "systemInstruction".to_string(),
            json!({ "role": "user", "parts": system_parts }),
        );
    }

    json!({
        "project": project_id,
        "model": model,
        "userAgent": "antigravity",
        "requestId": request_id,
        "request": Value::Object(req),
    })
}

/// Port of `openaiToAntigravityRequest` (`open-sse/translator/request/openai-to-gemini.js`).
pub fn openai_to_antigravity_request(
    model: &str,
    body: &Value,
    stream: bool,
    credentials: Option<&GeminiCredentials>,
    entropy: &mut RequestEntropy,
) -> Result<Value, String> {
    if model.to_lowercase().contains("claude") {
        let claude_request = openai_to_claude_for_antigravity(model, body, stream);
        let sig = &thinking_signatures().default_thinking_ag_signature;
        return Ok(wrap_in_cloud_code_envelope_for_claude(
            model,
            &claude_request,
            credentials,
            sig,
            entropy,
        ));
    }

    let gemini_cli = openai_to_gemini_cli_request(model, body, stream, credentials, entropy);
    Ok(wrap_in_cloud_code_envelope(
        model,
        &gemini_cli,
        credentials,
        true,
        entropy,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn openai_to_gemini_uniquifies_duplicate_ids_and_uses_thought_signatures() {
        let mut entropy = RequestEntropy::default();
        let mut creds = GeminiCredentials::default();
        creds
            .thought_signatures
            .insert("call_1".to_string(), "CACHED_SIG".to_string());

        let body = json!({
            "temperature": 0.7,
            "top_p": 0.9,
            "max_tokens": 1024,
            "messages": [
                { "role": "user", "content": "step 1" },
                {
                    "role": "assistant",
                    "tool_calls": [
                        { "id": "call_1", "type": "function", "function": { "name": "edit", "arguments": "{\"a\":1}" } }
                    ]
                },
                { "role": "tool", "tool_call_id": "call_1", "content": "{\"turn\":1}" },
                { "role": "user", "content": "step 2" },
                {
                    "role": "assistant",
                    "tool_calls": [
                        { "id": "call_1", "type": "function", "function": { "name": "bash", "arguments": "{\"b\":2}" } }
                    ]
                },
                { "role": "tool", "tool_call_id": "call_1", "content": "{\"turn\":2}" },
                { "role": "user", "content": "done" }
            ]
        });

        let out =
            openai_to_gemini_request("gemini-2.5-pro", &body, true, Some(&creds), &mut entropy);
        assert_eq!(out["generationConfig"]["temperature"], json!(0.7));
        assert_eq!(out["generationConfig"]["topP"], json!(0.9));
        assert_eq!(out["generationConfig"]["maxOutputTokens"], json!(1024));

        let mut fc_ids = Vec::new();
        let mut fr_ids = Vec::new();
        let mut sigs = Vec::new();
        for turn in out["contents"].as_array().expect("contents") {
            for part in turn["parts"].as_array().expect("parts") {
                if let Some(fc) = part.get("functionCall") {
                    fc_ids.push(fc["id"].as_str().unwrap_or("").to_string());
                    sigs.push(part["thoughtSignature"].as_str().unwrap_or("").to_string());
                }
                if let Some(fr) = part.get("functionResponse") {
                    fr_ids.push(fr["id"].as_str().unwrap_or("").to_string());
                }
            }
        }
        assert_eq!(fc_ids, vec!["call_1", "call_1-2"]);
        assert_eq!(fr_ids, vec!["call_1", "call_1-2"]);
        assert_eq!(sigs, vec!["CACHED_SIG", "CACHED_SIG"]);

        // Gemini 4 strips sampling params and uses default signature when uncached
        let g4 = openai_to_gemini_request("gemini-4-hydrogen", &body, true, None, &mut entropy);
        assert!(g4["generationConfig"].get("temperature").is_none());
        assert!(g4["generationConfig"].get("topP").is_none());
        assert_eq!(g4["generationConfig"]["maxOutputTokens"], json!(1024));
        let first_sig = g4["contents"][1]["parts"][0]["thoughtSignature"]
            .as_str()
            .unwrap_or("");
        assert!(!first_sig.is_empty());
        assert_eq!(
            first_sig,
            thinking_signatures().default_thinking_ag_signature
        );
    }

    #[test]
    fn openai_to_gemini_keeps_all_system_and_developer_messages_and_queued_results() {
        let mut entropy = RequestEntropy::default();
        let body = json!({
            "messages": [
                { "role": "system", "content": "RULE_ONE" },
                { "role": "developer", "content": [{ "type": "text", "text": "RULE_DEV" }] },
                { "role": "system", "content": "RULE_TWO" },
                { "role": "user", "content": "hi" }
            ]
        });
        let out = openai_to_gemini_request("gemini-2.5-pro", &body, true, None, &mut entropy);
        assert_eq!(
            out["systemInstruction"],
            json!({
                "role": "user",
                "parts": [
                    { "text": "RULE_ONE" },
                    { "text": "RULE_DEV" },
                    { "text": "RULE_TWO" }
                ]
            })
        );
    }

    #[test]
    fn openai_to_antigravity_builds_cloudcode_envelope_for_gemini_and_claude() {
        let mut entropy = RequestEntropy::default();
        entropy.uuid_seed = Some(42);
        entropy.now_iso = Some("2026-11-30T10:00:00.000Z".into());
        let creds = GeminiCredentials {
            project_id: Some("proj-1".into()),
            client_session_id: Some("sess-abc".into()),
            ..Default::default()
        };
        let body = json!({
            "messages": [{ "role": "user", "content": "hello" }],
            "tools": [
                {
                    "type": "function",
                    "function": {
                        "name": "my.tool",
                        "description": "desc",
                        "parameters": {}
                    }
                }
            ]
        });

        let ag = openai_to_antigravity_request(
            "gemini-3.8-flash-high",
            &body,
            true,
            Some(&creds),
            &mut entropy,
        )
        .expect("antigravity gemini");

        assert_eq!(ag["project"], json!("proj-1"));
        assert_eq!(ag["model"], json!("gemini-3.8-flash-high"));
        assert_eq!(ag["userAgent"], json!("antigravity"));
        assert!(
            ag["requestId"]
                .as_str()
                .is_some_and(|s| s.starts_with("agent-"))
        );
        assert!(ag.get("requestType").is_none());
        assert!(ag["request"].get("safetySettings").is_none());
        assert_eq!(
            ag["request"]["toolConfig"],
            json!({ "functionCallingConfig": { "mode": "VALIDATED" } })
        );
        assert!(
            ag["request"]["sessionId"]
                .as_str()
                .is_some_and(|s| s.starts_with('-'))
        );

        // Gemini CLI envelope keeps safetySettings and gemini-cli userAgent
        let cli =
            openai_to_gemini_cli_request("gemini-2.5-pro", &body, true, Some(&creds), &mut entropy);
        let cli_env =
            wrap_in_cloud_code_envelope("gemini-2.5-pro", &cli, Some(&creds), false, &mut entropy);
        assert_eq!(cli_env["userAgent"], json!("gemini-cli"));
        assert!(cli_env["request"].get("safetySettings").is_some());

        let claude_body = json!({
            "temperature": 0.5,
            "max_tokens": 2048,
            "messages": [
                { "role": "system", "content": "Custom Claude instruction" },
                { "role": "user", "content": "check file" },
                {
                    "role": "assistant",
                    "tool_calls": [
                        { "id": "tu_1", "type": "function", "function": { "name": "read.file", "arguments": "{\"path\":\"a.rs\"}" } }
                    ]
                },
                { "role": "tool", "tool_call_id": "tu_1", "content": "{\"ok\":true}" },
                { "role": "user", "content": "summarize" }
            ],
            "tools": [
                {
                    "type": "function",
                    "function": {
                        "name": "read.file",
                        "description": "read a file",
                        "parameters": { "type": "object", "properties": { "path": { "type": "string" } }, "additionalProperties": false }
                    }
                }
            ]
        });

        let claude_ag = openai_to_antigravity_request(
            "claude-opus-4-6-thinking",
            &claude_body,
            true,
            Some(&creds),
            &mut entropy,
        )
        .expect("antigravity claude");

        assert_eq!(claude_ag["project"], json!("proj-1"));
        assert_eq!(claude_ag["model"], json!("claude-opus-4-6-thinking"));
        assert_eq!(claude_ag["userAgent"], json!("antigravity"));
        assert!(
            claude_ag["requestId"]
                .as_str()
                .is_some_and(|s| s.starts_with("agent-"))
        );
        assert_eq!(
            claude_ag["request"]["generationConfig"]["temperature"],
            json!(0.5)
        );
        assert_eq!(
            claude_ag["request"]["generationConfig"]["maxOutputTokens"],
            json!(32000)
        );
        assert_eq!(
            claude_ag["request"]["systemInstruction"],
            json!({ "role": "user", "parts": [{ "text": "Custom Claude instruction" }] })
        );
        assert_eq!(
            claude_ag["request"]["toolConfig"],
            json!({ "functionCallingConfig": { "mode": "VALIDATED" } })
        );
        assert!(
            claude_ag["request"]["tools"][0]["functionDeclarations"][0]["parameters"]
                .get("additionalProperties")
                .is_none()
        );
        let c_contents = claude_ag["request"]["contents"]
            .as_array()
            .expect("claude contents");
        assert_eq!(
            c_contents[1]["parts"][0]["functionCall"]["name"],
            json!("read.file")
        );
        assert_eq!(
            c_contents[1]["parts"][0]["thoughtSignature"],
            json!(thinking_signatures().default_thinking_ag_signature)
        );
        assert_eq!(
            c_contents[2]["parts"][0]["functionResponse"]["name"],
            json!("read.file")
        );
        assert_eq!(
            c_contents[2]["parts"][0]["functionResponse"]["response"],
            json!({ "result": { "ok": true } })
        );
    }
}
