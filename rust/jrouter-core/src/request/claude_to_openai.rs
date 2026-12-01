use crate::concerns::image::encode_data_uri;
use crate::concerns::json::js_truthy;
use crate::formats::max_tokens::adjust_max_tokens;
use serde_json::{Map, Value, json};
use std::collections::HashSet;

fn strip_anthropic_billing_header(text: &str) -> String {
    const PREFIX: &[u8] = b"x-anthropic-billing-header:";
    if text
        .as_bytes()
        .get(..PREFIX.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(PREFIX))
    {
        match text.find('\n') {
            Some(nl) => text[nl + 1..].to_string(),
            None => String::new(),
        }
    } else {
        text.to_string()
    }
}

fn collapse_text_parts(parts: Vec<Value>) -> Value {
    if parts.len() == 1 && parts[0].get("type").and_then(Value::as_str) == Some("text") {
        parts[0]
            .get("text")
            .cloned()
            .unwrap_or(Value::String(String::new()))
    } else {
        Value::Array(parts)
    }
}

fn system_reminder_text(content: &Value) -> String {
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|c| c.get("text").and_then(Value::as_str))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    if text.trim().is_empty() {
        String::new()
    } else {
        format!("<instructions>\n{text}\n</instructions>")
    }
}

fn convert_claude_message(orig_msg: &Value) -> Vec<Value> {
    let mut msg = orig_msg.clone();
    if let Some(obj) = msg.as_object_mut()
        && obj.get("content").is_some_and(Value::is_object)
        && let Some(c) = obj.remove("content")
    {
        obj.insert("content".to_string(), Value::Array(vec![c]));
    }

    if msg.get("role").and_then(Value::as_str) == Some("system") {
        let text = system_reminder_text(msg.get("content").unwrap_or(&Value::Null));
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![json!({ "role": "user", "content": text })]
        };
    }

    let role = if matches!(
        msg.get("role").and_then(Value::as_str),
        Some("user" | "tool")
    ) {
        "user"
    } else {
        "assistant"
    };

    if let Some(s) = msg.get("content").and_then(Value::as_str) {
        return vec![json!({ "role": role, "content": s })];
    }

    let Some(arr) = msg.get("content").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut parts: Vec<Value> = Vec::new();
    let mut tool_calls: Vec<Value> = Vec::new();
    let mut tool_results: Vec<Value> = Vec::new();

    for block in arr {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                parts.push(json!({
                    "type": "text",
                    "text": block.get("text").cloned().unwrap_or(Value::Null)
                }));
            }
            Some("image") => {
                if let Some(src) = block.get("source")
                    && src.get("type").and_then(Value::as_str) == Some("base64")
                {
                    let mt = src.get("media_type").and_then(Value::as_str).unwrap_or("");
                    let data = src.get("data").and_then(Value::as_str).unwrap_or("");
                    parts.push(json!({
                        "type": "image_url",
                        "image_url": { "url": encode_data_uri(mt, data) }
                    }));
                }
            }
            Some("tool_use") => {
                let input = block
                    .get("input")
                    .filter(|v| js_truthy(v))
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let args = serde_json::to_string(&input).unwrap_or_else(|_| "{}".to_string());
                tool_calls.push(json!({
                    "id": block.get("id").cloned().unwrap_or(Value::Null),
                    "type": "function",
                    "function": {
                        "name": block.get("name").cloned().unwrap_or(Value::Null),
                        "arguments": args
                    }
                }));
            }
            Some("tool_result") => {
                let mut result_content = String::new();
                let mut result_images: Vec<Value> = Vec::new();

                match block.get("content") {
                    Some(Value::String(s)) => {
                        result_content = s.clone();
                    }
                    Some(Value::Array(items)) => {
                        for c in items {
                            if c.get("type").and_then(Value::as_str) == Some("image")
                                && let Some(src) = c.get("source")
                                && src.get("type").and_then(Value::as_str) == Some("base64")
                            {
                                let mt =
                                    src.get("media_type").and_then(Value::as_str).unwrap_or("");
                                let data = src.get("data").and_then(Value::as_str).unwrap_or("");
                                result_images.push(json!({
                                    "type": "image_url",
                                    "image_url": { "url": encode_data_uri(mt, data) }
                                }));
                            }
                        }
                        let text_joined: String = items
                            .iter()
                            .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
                            .filter_map(|c| c.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join("\n");
                        if !text_joined.is_empty() {
                            result_content = text_joined;
                        } else if result_images.is_empty() {
                            result_content =
                                serde_json::to_string(items).unwrap_or_else(|_| "[]".to_string());
                        }
                    }
                    Some(other) if js_truthy(other) => {
                        result_content = serde_json::to_string(other).unwrap_or_default();
                    }
                    _ => {}
                }

                tool_results.push(json!({
                    "role": "tool",
                    "tool_call_id": block.get("tool_use_id").cloned().unwrap_or(Value::Null),
                    "content": result_content
                }));

                if !result_images.is_empty() {
                    let tuid = block
                        .get("tool_use_id")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    parts.push(json!({
                        "type": "text",
                        "text": format!("[Image from tool result {tuid}]")
                    }));
                    parts.extend(result_images);
                }
            }
            _ => {}
        }
    }

    if !tool_results.is_empty() {
        if !parts.is_empty() {
            tool_results.push(json!({
                "role": "user",
                "content": collapse_text_parts(parts)
            }));
        }
        return tool_results;
    }

    if !tool_calls.is_empty() {
        let mut msg_obj = Map::new();
        msg_obj.insert("role".to_string(), Value::String("assistant".to_string()));
        if !parts.is_empty() {
            msg_obj.insert("content".to_string(), collapse_text_parts(parts));
        }
        msg_obj.insert("tool_calls".to_string(), Value::Array(tool_calls));
        return vec![Value::Object(msg_obj)];
    }

    if !parts.is_empty() {
        return vec![json!({
            "role": role,
            "content": collapse_text_parts(parts)
        })];
    }

    if arr.is_empty() {
        return vec![json!({ "role": role, "content": "" })];
    }

    Vec::new()
}

fn fix_missing_tool_responses_openai(messages: &mut Vec<Value>) {
    let mut i = 0usize;
    while i < messages.len() {
        let is_assistant_with_calls = messages[i].get("role").and_then(Value::as_str)
            == Some("assistant")
            && messages[i]
                .get("tool_calls")
                .and_then(Value::as_array)
                .is_some_and(|tcs| !tcs.is_empty());

        if is_assistant_with_calls {
            let tool_call_ids: Vec<Value> = messages[i]
                .get("tool_calls")
                .and_then(Value::as_array)
                .map(|tcs| {
                    tcs.iter()
                        .map(|tc| tc.get("id").cloned().unwrap_or(Value::Null))
                        .collect()
                })
                .unwrap_or_default();

            let mut responded_ids: HashSet<String> = HashSet::new();
            let mut insert_pos = i + 1;
            for next_msg in messages.iter().skip(i + 1) {
                if next_msg.get("role").and_then(Value::as_str) == Some("tool")
                    && let Some(tc_id) = next_msg
                        .get("tool_call_id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                {
                    responded_ids.insert(tc_id.to_string());
                    insert_pos += 1;
                } else {
                    break;
                }
            }

            let missing: Vec<Value> = tool_call_ids
                .into_iter()
                .filter(|id| id.as_str().is_none_or(|s| !responded_ids.contains(s)))
                .map(|id| {
                    json!({
                        "role": "tool",
                        "tool_call_id": id,
                        "content": "[No response received]"
                    })
                })
                .collect();

            if !missing.is_empty() {
                let added = missing.len();
                messages.splice(insert_pos..insert_pos, missing);
                i = insert_pos + added;
                continue;
            }
        }
        i += 1;
    }
}

fn convert_tool_choice(choice: &Value) -> Value {
    if !js_truthy(choice) {
        return Value::String("auto".to_string());
    }
    if choice.is_string() {
        return choice.clone();
    }
    match choice.get("type").and_then(Value::as_str) {
        Some("auto") => Value::String("auto".to_string()),
        Some("any") => Value::String("required".to_string()),
        Some("tool") => json!({
            "type": "function",
            "function": { "name": choice.get("name").cloned().unwrap_or(Value::Null) }
        }),
        _ => Value::String("auto".to_string()),
    }
}

/// Port of `claudeToOpenAIRequest` (`open-sse/translator/request/claude-to-openai.js`).
pub fn claude_to_openai_request(model: &str, body: &Value, stream: bool) -> Value {
    let mut result = Map::new();
    result.insert("model".to_string(), Value::String(model.to_string()));
    result.insert("messages".to_string(), Value::Array(Vec::new()));
    result.insert("stream".to_string(), Value::Bool(stream));

    if body.get("max_tokens").is_some_and(js_truthy) {
        result.insert(
            "max_tokens".to_string(),
            Value::from(adjust_max_tokens(body, None)),
        );
    }

    if let Some(temp) = body.get("temperature") {
        result.insert("temperature".to_string(), temp.clone());
    }

    let mut out_messages: Vec<Value> = Vec::new();

    if let Some(sys) = body.get("system").filter(|v| js_truthy(v)) {
        let system_content = match sys {
            Value::Array(arr) => arr
                .iter()
                .map(|s| {
                    let t = s.get("text").and_then(Value::as_str).unwrap_or("");
                    strip_anthropic_billing_header(t)
                })
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n"),
            Value::String(s) => strip_anthropic_billing_header(s),
            _ => String::new(),
        };
        if !system_content.is_empty() {
            out_messages.push(json!({
                "role": "system",
                "content": system_content
            }));
        }
    }

    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for msg in messages {
            out_messages.extend(convert_claude_message(msg));
        }
    }

    fix_missing_tool_responses_openai(&mut out_messages);
    if let Some(msgs) = result.get_mut("messages") {
        *msgs = Value::Array(out_messages);
    }

    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let mapped_tools: Vec<Value> = tools
            .iter()
            .map(|tool| {
                let desc = tool
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let params = tool
                    .get("input_schema")
                    .filter(|v| js_truthy(v))
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.get("name").cloned().unwrap_or(Value::Null),
                        "description": desc,
                        "parameters": params
                    }
                })
            })
            .collect();
        result.insert("tools".to_string(), Value::Array(mapped_tools));
    }

    if let Some(tc) = body.get("tool_choice").filter(|v| js_truthy(v)) {
        result.insert("tool_choice".to_string(), convert_tool_choice(tc));
    }

    if let Some(re) = body.get("reasoning_effort") {
        result.insert("reasoning_effort".to_string(), re.clone());
    } else if let Some(effort) = body.get("reasoning").and_then(|r| r.get("effort")) {
        result.insert("reasoning_effort".to_string(), effort.clone());
    }

    if let Some(reasoning) = body.get("reasoning") {
        result.insert("reasoning".to_string(), reasoning.clone());
    }

    Value::Object(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_to_openai_flattens_system_strips_billing_and_converts_blocks() {
        let body = json!({
            "max_tokens": 2048,
            "temperature": 0.4,
            "system": [
                { "type": "text", "text": "x-anthropic-billing-header: cc_version=2.1; cch=abc;\nLine1" },
                { "type": "text", "text": "Line2" }
            ],
            "messages": [
                {
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "look" },
                        { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "AAA" } }
                    ]
                },
                {
                    "role": "assistant",
                    "content": [
                        { "type": "thinking", "thinking": "hidden" },
                        { "type": "text", "text": "calling" },
                        { "type": "tool_use", "id": "tu_1", "name": "read", "input": { "path": "a.rs" } }
                    ]
                },
                {
                    "role": "user",
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "tu_1",
                            "content": [
                                { "type": "text", "text": "ok" },
                                { "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": "IMG" } }
                            ]
                        }
                    ]
                },
                {
                    "role": "system",
                    "content": "reminder"
                }
            ],
            "tools": [
                { "name": "read", "description": "read file", "input_schema": { "type": "object", "properties": {} } }
            ],
            "tool_choice": { "type": "any" },
            "reasoning": { "effort": "high" }
        });

        let out = claude_to_openai_request("gpt-4o", &body, true);
        assert_eq!(out["model"], json!("gpt-4o"));
        assert_eq!(out["stream"], json!(true));
        assert_eq!(out["temperature"], json!(0.4));
        assert_eq!(out["reasoning_effort"], json!("high"));

        let msgs = out["messages"].as_array().expect("messages");
        assert_eq!(
            msgs[0],
            json!({ "role": "system", "content": "Line1\nLine2" })
        );
        assert_eq!(
            msgs[1]["content"],
            json!([
                { "type": "text", "text": "look" },
                { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAA" } }
            ])
        );
        assert_eq!(msgs[2]["role"], json!("assistant"));
        assert_eq!(msgs[2]["content"], json!("calling"));
        assert_eq!(msgs[2]["tool_calls"][0]["function"]["name"], json!("read"));
        assert_eq!(
            msgs[2]["tool_calls"][0]["function"]["arguments"],
            json!("{\"path\":\"a.rs\"}")
        );
        assert_eq!(
            msgs[3],
            json!({ "role": "tool", "tool_call_id": "tu_1", "content": "ok" })
        );
        // Hoisted image from tool_result
        assert_eq!(msgs[4]["role"], json!("user"));
        assert_eq!(
            msgs[4]["content"][0]["text"],
            json!("[Image from tool result tu_1]")
        );
        assert_eq!(
            msgs[4]["content"][1]["image_url"]["url"],
            json!("data:image/jpeg;base64,IMG")
        );
        // Mid-conversation system wrapped in <instructions>
        assert_eq!(
            msgs[5],
            json!({ "role": "user", "content": "<instructions>\nreminder\n</instructions>" })
        );

        assert_eq!(out["tool_choice"], json!("required"));
        assert_eq!(out["tools"][0]["type"], json!("function"));
        assert_eq!(out["tools"][0]["function"]["name"], json!("read"));
    }

    #[test]
    fn claude_to_openai_inserts_missing_tool_responses_and_maps_tool_choice() {
        let body = json!({
            "messages": [
                {
                    "role": "assistant",
                    "content": [{ "type": "tool_use", "id": "tu_orphan", "name": "f", "input": {} }]
                },
                { "role": "user", "content": [{ "type": "text", "text": "next" }] }
            ],
            "tool_choice": { "type": "tool", "name": "f" }
        });

        let out = claude_to_openai_request("gpt-4o", &body, false);
        let msgs = out["messages"].as_array().expect("messages");
        assert_eq!(msgs.len(), 3);
        assert_eq!(
            msgs[1],
            json!({ "role": "tool", "tool_call_id": "tu_orphan", "content": "[No response received]" })
        );
        assert_eq!(msgs[2], json!({ "role": "user", "content": "next" }));
        assert_eq!(
            out["tool_choice"],
            json!({ "type": "function", "function": { "name": "f" } })
        );
    }
}
