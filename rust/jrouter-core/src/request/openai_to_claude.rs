use crate::capabilities::{RuntimeCapOverrides, resolve_capabilities_with_overrides};
use crate::concerns::image::parse_data_uri;
use crate::concerns::json::{js_finite_number, js_truthy, safe_parse_json};
use crate::formats::claude::claude_system_prompt;
use crate::formats::gemini::extract_text_content;
use crate::formats::max_tokens::adjust_max_tokens;
use serde_json::{Map, Value, json};

const CLAUDE_OAUTH_TOOL_PREFIX: &str = "";

/// Port of `convertOpenAIToolChoice` (`open-sse/translator/request/openai-to-claude.js`).
pub fn convert_openai_tool_choice(choice: &Value) -> Value {
    if choice.is_null() || !js_truthy(choice) {
        return json!({ "type": "auto" });
    }

    if let Some(s) = choice.as_str() {
        if s == "required" {
            return json!({ "type": "any" });
        }
        return json!({ "type": "auto" });
    }

    if let Some(obj) = choice.as_object() {
        if let Some(name) = obj
            .get("function")
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return json!({ "type": "tool", "name": name });
        }
        if let Some(t) = obj.get("type").and_then(Value::as_str)
            && matches!(t, "auto" | "any" | "tool" | "none")
        {
            return choice.clone();
        }
    }

    json!({ "type": "auto" })
}

fn get_content_blocks_from_message(msg: &Value) -> Vec<Value> {
    let mut blocks = Vec::new();
    let role = msg.get("role").and_then(Value::as_str);

    match role {
        Some("tool") => {
            blocks.push(json!({
                "type": "tool_result",
                "tool_use_id": msg.get("tool_call_id").cloned().unwrap_or(Value::Null),
                "content": msg.get("content").cloned().unwrap_or(Value::Null)
            }));
        }
        Some("user") => match msg.get("content") {
            Some(Value::String(s)) if !s.is_empty() => {
                blocks.push(json!({ "type": "text", "text": s }));
            }
            Some(Value::Array(arr)) => {
                for part in arr {
                    let b_type = part.get("type").and_then(Value::as_str);
                    match b_type {
                        Some("text") => {
                            if let Some(t) = part.get("text").and_then(Value::as_str)
                                && !t.is_empty()
                            {
                                blocks.push(json!({ "type": "text", "text": t }));
                            }
                        }
                        Some("tool_result") => {
                            let mut tr = Map::new();
                            tr.insert("type".to_string(), Value::String("tool_result".to_string()));
                            tr.insert(
                                "tool_use_id".to_string(),
                                part.get("tool_use_id").cloned().unwrap_or(Value::Null),
                            );
                            tr.insert(
                                "content".to_string(),
                                part.get("content").cloned().unwrap_or(Value::Null),
                            );
                            if let Some(is_err) = part.get("is_error").filter(|v| js_truthy(v)) {
                                tr.insert("is_error".to_string(), is_err.clone());
                            }
                            blocks.push(Value::Object(tr));
                        }
                        Some("image_url") => {
                            if let Some(url) = part
                                .get("image_url")
                                .and_then(|iu| iu.get("url"))
                                .and_then(Value::as_str)
                            {
                                if let Some(parsed) = parse_data_uri(url) {
                                    blocks.push(json!({
                                        "type": "image",
                                        "source": {
                                            "type": "base64",
                                            "media_type": parsed.mime_type,
                                            "data": parsed.base64
                                        }
                                    }));
                                } else if url.starts_with("http://") || url.starts_with("https://")
                                {
                                    blocks.push(json!({
                                        "type": "image",
                                        "source": { "type": "url", "url": url }
                                    }));
                                }
                            }
                        }
                        Some("image") => {
                            if let Some(source) = part.get("source").filter(|v| js_truthy(v)) {
                                blocks.push(json!({ "type": "image", "source": source }));
                            }
                        }
                        Some("file") => {
                            if let Some(file_data) = part
                                .get("file")
                                .and_then(|f| f.get("file_data"))
                                .and_then(Value::as_str)
                                && let Some(parsed) = parse_data_uri(file_data)
                                && parsed.mime_type == "application/pdf"
                            {
                                blocks.push(json!({
                                    "type": "document",
                                    "source": {
                                        "type": "base64",
                                        "media_type": parsed.mime_type,
                                        "data": parsed.base64
                                    }
                                }));
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        },
        Some("assistant") => {
            if let Some(arr) = msg.get("content").and_then(Value::as_array) {
                for part in arr {
                    match part.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(t) = part.get("text").and_then(Value::as_str)
                                && !t.is_empty()
                            {
                                blocks.push(json!({ "type": "text", "text": t }));
                            }
                        }
                        Some("tool_use") => {
                            blocks.push(json!({
                                "type": "tool_use",
                                "id": part.get("id").cloned().unwrap_or(Value::Null),
                                "name": part.get("name").cloned().unwrap_or(Value::Null),
                                "input": part.get("input").cloned().unwrap_or(Value::Null)
                            }));
                        }
                        Some("thinking") => {
                            if let Some(obj) = part.as_object() {
                                let mut cloned = obj.clone();
                                cloned.remove("cache_control");
                                blocks.push(Value::Object(cloned));
                            }
                        }
                        _ => {}
                    }
                }
            } else if let Some(content) = msg.get("content").filter(|v| js_truthy(v)) {
                let text = match content.as_str() {
                    Some(s) => s.to_string(),
                    None => extract_text_content(content, "\n"),
                };
                if !text.is_empty() {
                    blocks.push(json!({ "type": "text", "text": text }));
                }
            }

            if let Some(tool_calls) = msg.get("tool_calls").and_then(Value::as_array) {
                for tc in tool_calls {
                    if tc.get("type").and_then(Value::as_str) == Some("function") {
                        let func = tc.get("function");
                        let raw_name = func
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let args_val = func
                            .and_then(|f| f.get("arguments"))
                            .cloned()
                            .unwrap_or(Value::Null);
                        let input = safe_parse_json(&args_val, args_val.clone());
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": tc.get("id").cloned().unwrap_or(Value::Null),
                            "name": format!("{CLAUDE_OAUTH_TOOL_PREFIX}{raw_name}"),
                            "input": input
                        }));
                    }
                }
            }
        }
        _ => {}
    }

    blocks
}

fn flush_current_message(
    out_messages: &mut Vec<Value>,
    current_role: Option<&str>,
    current_parts: &mut Vec<Value>,
) {
    if let Some(role) = current_role
        && !current_parts.is_empty()
    {
        let drained = std::mem::take(current_parts);
        out_messages.push(json!({ "role": role, "content": drained }));
    }
}

/// Port of `openaiToClaudeRequest` (`open-sse/translator/request/openai-to-claude.js`).
pub fn openai_to_claude_request(model: &str, body: &Value, stream: bool) -> Value {
    openai_to_claude_request_with_overrides(model, body, stream, None).0
}

/// Same as `openai_to_claude_request`, applying optional runtime capability/limit overrides
/// and returning `toolNameMap` entries (`(tool_name, original_name)`).
pub fn openai_to_claude_request_with_overrides(
    model: &str,
    body: &Value,
    stream: bool,
    overrides: Option<&RuntimeCapOverrides>,
) -> (Value, Vec<(String, String)>) {
    let caps = resolve_capabilities_with_overrides(None, model, overrides);
    let model_ceiling = caps
        .get("maxOutput")
        .and_then(js_finite_number)
        .map(|n| n as i64)
        .filter(|&n| n > 0);
    let max_tokens = adjust_max_tokens(body, model_ceiling);
    let mut tool_name_entries: Vec<(String, String)> = Vec::new();

    let mut result = Map::new();
    result.insert("model".to_string(), Value::String(model.to_string()));
    result.insert("max_tokens".to_string(), Value::from(max_tokens));
    result.insert("stream".to_string(), Value::Bool(stream));

    if let Some(temp) = body.get("temperature") {
        result.insert("temperature".to_string(), temp.clone());
    }

    let mut out_messages: Vec<Value> = Vec::new();
    let mut system_parts: Vec<String> = Vec::new();

    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        let mut non_system_messages: Vec<&Value> = Vec::with_capacity(messages.len());
        for msg in messages {
            let role = msg.get("role").and_then(Value::as_str);
            if matches!(role, Some("system" | "developer")) {
                let content = msg.get("content").unwrap_or(&Value::Null);
                let text = match content.as_str() {
                    Some(s) => s.to_string(),
                    None => extract_text_content(content, "\n"),
                };
                system_parts.push(text);
            } else {
                non_system_messages.push(msg);
            }
        }

        let mut current_role: Option<&'static str> = None;
        let mut current_parts: Vec<Value> = Vec::new();

        for msg in non_system_messages {
            let role_str = msg.get("role").and_then(Value::as_str);
            let new_role = if matches!(role_str, Some("user" | "tool")) {
                "user"
            } else {
                "assistant"
            };
            let blocks = get_content_blocks_from_message(msg);
            let has_tool_use = blocks
                .iter()
                .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"));
            let has_tool_result = blocks
                .iter()
                .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"));

            if has_tool_result {
                let mut tool_result_blocks = Vec::new();
                let mut other_blocks = Vec::new();
                for b in blocks {
                    if b.get("type").and_then(Value::as_str) == Some("tool_result") {
                        tool_result_blocks.push(b);
                    } else {
                        other_blocks.push(b);
                    }
                }
                flush_current_message(&mut out_messages, current_role, &mut current_parts);
                if !tool_result_blocks.is_empty() {
                    out_messages.push(json!({ "role": "user", "content": tool_result_blocks }));
                }
                if !other_blocks.is_empty() {
                    current_role = Some(new_role);
                    current_parts.extend(other_blocks);
                }
                continue;
            }

            if current_role != Some(new_role) {
                flush_current_message(&mut out_messages, current_role, &mut current_parts);
                current_role = Some(new_role);
            }

            current_parts.extend(blocks);

            if has_tool_use {
                flush_current_message(&mut out_messages, current_role, &mut current_parts);
            }
        }

        flush_current_message(&mut out_messages, current_role, &mut current_parts);

        // Add cache_control to last assistant message
        for msg in out_messages.iter_mut().rev() {
            if msg.get("role").and_then(Value::as_str) == Some("assistant")
                && let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut)
                && !content.is_empty()
            {
                for block in content.iter_mut().rev() {
                    let b_type = block.get("type").and_then(Value::as_str);
                    if matches!(b_type, Some("text" | "tool_use" | "tool_result" | "image"))
                        && let Some(b_obj) = block.as_object_mut()
                    {
                        b_obj.insert("cache_control".to_string(), json!({ "type": "ephemeral" }));
                        break;
                    }
                }
                break;
            }
        }
    }
    result.insert("messages".to_string(), Value::Array(out_messages));

    // Handle response_format for JSON mode
    if let Some(rf) = body.get("response_format").filter(|v| js_truthy(v)) {
        let rf_type = rf.get("type").and_then(Value::as_str);
        if rf_type == Some("json_schema")
            && let Some(schema) = rf
                .get("json_schema")
                .and_then(|js| js.get("schema"))
                .filter(|v| js_truthy(v))
        {
            let schema_json = serde_json::to_string_pretty(schema).unwrap_or_default();
            system_parts.push(format!(
                "You must respond with valid JSON that strictly follows this JSON schema:\n```json\n{schema_json}\n```\nRespond ONLY with the JSON object, no other text."
            ));
        } else if rf_type == Some("json_object") {
            system_parts.push(
                "You must respond with valid JSON. Respond ONLY with a JSON object, no other text."
                    .to_string(),
            );
        }
    }

    let claude_code_prompt = json!({ "type": "text", "text": claude_system_prompt() });
    if !system_parts.is_empty() {
        let system_text = system_parts.join("\n");
        result.insert(
            "system".to_string(),
            json!([
                claude_code_prompt,
                {
                    "type": "text",
                    "text": system_text,
                    "cache_control": { "type": "ephemeral", "ttl": "1h" }
                }
            ]),
        );
    } else {
        result.insert("system".to_string(), json!([claude_code_prompt]));
    }

    // Tools
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let mut out_tools: Vec<Value> = Vec::with_capacity(tools.len());
        for tool in tools {
            let tool_type = tool.get("type").and_then(Value::as_str);
            if tool_type.is_some_and(|t| !t.is_empty() && t != "function") {
                out_tools.push(tool.clone());
                continue;
            }

            let tool_data = tool
                .get("function")
                .filter(|v| js_truthy(v))
                .unwrap_or(tool);
            let original_name = tool_data.get("name").and_then(Value::as_str).unwrap_or("");
            let tool_name = format!("{CLAUDE_OAUTH_TOOL_PREFIX}{original_name}");
            tool_name_entries.push((tool_name.clone(), original_name.to_string()));
            let description = tool_data
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let input_schema = tool_data
                .get("parameters")
                .filter(|v| js_truthy(v))
                .or_else(|| tool_data.get("input_schema").filter(|v| js_truthy(v)))
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {}, "required": [] }));

            out_tools.push(json!({
                "name": tool_name,
                "description": description,
                "input_schema": input_schema
            }));
        }

        if let Some(last_tool) = out_tools.last_mut().and_then(Value::as_object_mut) {
            last_tool.insert(
                "cache_control".to_string(),
                json!({ "type": "ephemeral", "ttl": "1h" }),
            );
        }
        result.insert("tools".to_string(), Value::Array(out_tools));
    }

    // Tool choice
    if let Some(tc) = body.get("tool_choice").filter(|v| js_truthy(v)) {
        result.insert("tool_choice".to_string(), convert_openai_tool_choice(tc));
    }

    (Value::Object(result), tool_name_entries)
}

/// Port of `openaiToClaudeRequestForAntigravity` (`open-sse/translator/request/openai-to-claude.js`).
pub fn openai_to_claude_for_antigravity(model: &str, body: &Value, stream: bool) -> Value {
    let mut result = openai_to_claude_request(model, body, stream);

    if let Some(obj) = result.as_object_mut()
        && let Some(sys) = obj.get("system").and_then(Value::as_array)
    {
        let filtered: Vec<Value> = sys
            .iter()
            .filter(|block| {
                block
                    .get("text")
                    .and_then(Value::as_str)
                    .is_none_or(|t| !t.contains("You are Claude Code"))
            })
            .cloned()
            .collect();
        if filtered.is_empty() {
            obj.remove("system");
        } else {
            obj.insert("system".to_string(), Value::Array(filtered));
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn openai_to_claude_uses_model_ceiling_and_extracts_system_and_response_format() {
        let body = json!({
            "max_tokens": 100000,
            "temperature": 0.2,
            "messages": [
                { "role": "system", "content": "Be terse." },
                { "role": "developer", "content": [{ "type": "text", "text": "Use Rust." }] },
                { "role": "user", "content": "Solve" }
            ],
            "response_format": {
                "type": "json_schema",
                "json_schema": {
                    "schema": {
                        "type": "object",
                        "properties": { "ans": { "type": "number" } }
                    }
                }
            }
        });

        // claude-fable-5 has maxOutput 128000 -> 100000 preserved
        let out_128 = openai_to_claude_request("claude-fable-5", &body, true);
        assert_eq!(out_128["max_tokens"], json!(100000));
        assert_eq!(out_128["temperature"], json!(0.2));
        assert_eq!(out_128["stream"], json!(true));
        let sys = out_128["system"].as_array().expect("system");
        assert_eq!(sys.len(), 2);
        assert!(
            sys[0]["text"]
                .as_str()
                .is_some_and(|s| s.contains("You are Claude Code"))
        );
        let sys_user = sys[1]["text"].as_str().unwrap_or("");
        assert!(sys_user.contains("Be terse."));
        assert!(sys_user.contains("Use Rust."));
        assert!(sys_user.contains("You must respond with valid JSON"));
        assert_eq!(
            sys[1]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "1h" })
        );

        // Default ceiling 64000 clamps 100000 -> 64000
        let out_64 = openai_to_claude_request("claude-opus-4-20250514", &body, false);
        assert_eq!(out_64["max_tokens"], json!(64000));
    }

    #[test]
    fn openai_to_claude_separates_tool_results_and_maps_tool_choice() {
        let body = json!({
            "messages": [
                { "role": "user", "content": "go" },
                {
                    "role": "assistant",
                    "content": "thinking...",
                    "tool_calls": [
                        {
                            "id": "call_1",
                            "type": "function",
                            "function": { "name": "lookup", "arguments": "{\"q\":\"rust\"}" }
                        }
                    ]
                },
                { "role": "tool", "tool_call_id": "call_1", "content": "found" },
                { "role": "user", "content": "thanks" }
            ],
            "tools": [
                {
                    "type": "function",
                    "function": {
                        "name": "lookup",
                        "description": "search",
                        "parameters": { "type": "object", "properties": { "q": { "type": "string" } } }
                    }
                }
            ],
            "tool_choice": { "type": "function", "function": { "name": "lookup" } }
        });

        let out = openai_to_claude_request("claude-sonnet-4.5", &body, false);
        let msgs = out["messages"].as_array().expect("messages");
        // user ("go"), assistant (text + tool_use), user (standalone tool_result), user ("thanks")
        assert_eq!(msgs.len(), 4);
        assert_eq!(msgs[1]["role"], json!("assistant"));
        assert_eq!(msgs[1]["content"][1]["type"], json!("tool_use"));
        assert_eq!(msgs[1]["content"][1]["input"], json!({ "q": "rust" }));
        assert_eq!(msgs[2]["role"], json!("user"));
        assert_eq!(msgs[2]["content"].as_array().map(Vec::len), Some(1));
        assert_eq!(msgs[2]["content"][0]["type"], json!("tool_result"));
        assert_eq!(msgs[3]["content"][0]["text"], json!("thanks"));

        assert_eq!(
            out["tool_choice"],
            json!({ "type": "tool", "name": "lookup" })
        );

        let req_choice = openai_to_claude_request(
            "claude-sonnet-4.5",
            &json!({ "messages": [{ "role": "user", "content": "hi" }], "tool_choice": "required" }),
            false,
        );
        assert_eq!(req_choice["tool_choice"], json!({ "type": "any" }));
    }

    #[test]
    fn openai_to_claude_for_antigravity_strips_claude_code_system_prompt() {
        let body = json!({
            "messages": [{ "role": "user", "content": "hi" }]
        });
        let out = openai_to_claude_for_antigravity("claude-opus-4-6", &body, true);
        assert!(out.get("system").is_none());

        let with_sys = json!({
            "messages": [
                { "role": "system", "content": "Custom prompt" },
                { "role": "user", "content": "hi" }
            ]
        });
        let out_sys = openai_to_claude_for_antigravity("claude-opus-4-6", &with_sys, true);
        let sys = out_sys["system"].as_array().expect("system");
        assert_eq!(sys.len(), 1);
        assert_eq!(sys[0]["text"], json!("Custom prompt"));
    }

    #[test]
    fn openai_to_claude_handles_images_pdfs_json_object_and_loose_tools() {
        let body = json!({
            "messages": [
                {
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "inspect" },
                        { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAA" } },
                        { "type": "image_url", "image_url": { "url": "https://example.com/a.png" } },
                        { "type": "file", "file": { "file_data": "data:application/pdf;base64,PDFDATA" } }
                    ]
                }
            ],
            "response_format": { "type": "json_object" },
            "tools": [
                { "function": { "name": "echo", "parameters": { "type": "object" } } },
                { "type": "web_search_20250305", "name": "web_search" }
            ]
        });

        let out = openai_to_claude_request("claude-sonnet-4.5", &body, false);
        let content = out["messages"][0]["content"].as_array().expect("content");
        assert_eq!(content.len(), 4);
        assert_eq!(content[1]["source"]["type"], json!("base64"));
        assert_eq!(content[2]["source"]["type"], json!("url"));
        assert_eq!(content[3]["type"], json!("document"));
        assert_eq!(content[3]["source"]["media_type"], json!("application/pdf"));

        assert!(
            out["system"][1]["text"]
                .as_str()
                .is_some_and(|s| s.contains("Respond ONLY with a JSON object"))
        );
        assert_eq!(out["tools"][0]["name"], json!("echo"));
        assert_eq!(out["tools"][1]["type"], json!("web_search_20250305"));
    }
}
