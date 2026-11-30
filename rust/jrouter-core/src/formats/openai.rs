use crate::concerns::json::js_truthy;
use serde_json::{Map, Value};

pub const VALID_OPENAI_CONTENT_TYPES: [&str; 6] = [
    "text",
    "image_url",
    "image",
    "input_audio",
    "audio_url",
    "file",
];

pub const VALID_OPENAI_MESSAGE_TYPES: [&str; 5] =
    ["text", "image_url", "image", "tool_calls", "tool_result"];

fn strip_block(block: &Map<String, Value>, keep_cache: bool) -> Value {
    let mut out = Map::with_capacity(block.len());
    let mut kept_cache: Option<Value> = None;
    for (k, v) in block {
        if k == "signature" {
            continue;
        }
        if k == "cache_control" {
            if keep_cache && js_truthy(v) {
                kept_cache = Some(v.clone());
            }
            continue;
        }
        out.insert(k.clone(), v.clone());
    }
    if let Some(cc) = kept_cache {
        out.insert("cache_control".to_string(), cc);
    }
    Value::Object(out)
}

fn value_to_js_string(v: Option<&Value>) -> String {
    match v {
        None => String::new(),
        Some(v) if !js_truthy(v) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|x| value_to_js_string(Some(x)))
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_string(),
        Some(Value::Null) => String::new(),
    }
}

/// Port of `filterToOpenAIFormat` (`open-sse/translator/formats/openai.js`).
pub fn filter_to_openai_format(body: &mut Value, preserve_cache_control: bool) {
    let Some(body_obj) = body.as_object_mut() else {
        return;
    };
    let Some(messages) = body_obj.get("messages").and_then(Value::as_array) else {
        return;
    };

    let mut mapped_messages = Vec::with_capacity(messages.len());
    for msg in messages {
        let Some(msg_obj) = msg.as_object() else {
            mapped_messages.push(msg.clone());
            continue;
        };

        let mut normalized = msg_obj.clone();
        if normalized.get("role").and_then(Value::as_str) == Some("developer") {
            normalized.insert("role".to_string(), Value::String("system".to_string()));
        }

        let role = normalized.get("role").and_then(Value::as_str);
        if role == Some("tool") {
            mapped_messages.push(Value::Object(normalized));
            continue;
        }
        if role == Some("assistant") && normalized.get("tool_calls").is_some_and(js_truthy) {
            mapped_messages.push(Value::Object(normalized));
            continue;
        }
        if normalized.get("content").is_some_and(Value::is_string) {
            mapped_messages.push(Value::Object(normalized));
            continue;
        }

        if let Some(content_arr) = normalized.get("content").and_then(Value::as_array) {
            let mut filtered_content = Vec::with_capacity(content_arr.len());
            for block in content_arr {
                let Some(block_obj) = block.as_object() else {
                    continue;
                };
                let b_type = block_obj.get("type").and_then(Value::as_str);
                if matches!(b_type, Some("thinking" | "redacted_thinking")) {
                    continue;
                }
                if b_type.is_some_and(|t| VALID_OPENAI_CONTENT_TYPES.contains(&t)) {
                    filtered_content.push(strip_block(block_obj, preserve_cache_control));
                } else if b_type == Some("tool_use") {
                    continue;
                } else if b_type == Some("tool_result") {
                    filtered_content.push(strip_block(block_obj, preserve_cache_control));
                }
            }
            if filtered_content.is_empty() {
                let mut empty_text = Map::new();
                empty_text.insert("type".to_string(), Value::String("text".to_string()));
                empty_text.insert("text".to_string(), Value::String(String::new()));
                filtered_content.push(Value::Object(empty_text));
            }
            normalized.insert("content".to_string(), Value::Array(filtered_content));
        }

        mapped_messages.push(Value::Object(normalized));
    }

    let filtered_messages: Vec<Value> = mapped_messages
        .into_iter()
        .filter(|msg| {
            let Some(msg_obj) = msg.as_object() else {
                return true;
            };
            let role = msg_obj.get("role").and_then(Value::as_str);
            if role == Some("tool") {
                return true;
            }
            if role == Some("assistant") && msg_obj.get("tool_calls").is_some_and(js_truthy) {
                return true;
            }
            if let Some(s) = msg_obj.get("content").and_then(Value::as_str) {
                return !s.trim().is_empty();
            }
            if let Some(arr) = msg_obj.get("content").and_then(Value::as_array) {
                return arr.iter().any(|b| {
                    let b_type = b.get("type").and_then(Value::as_str);
                    if b_type == Some("text") {
                        b.get("text")
                            .and_then(Value::as_str)
                            .is_some_and(|t| !t.trim().is_empty())
                    } else {
                        b_type != Some("text")
                    }
                });
            }
            true
        })
        .collect();

    body_obj.insert("messages".to_string(), Value::Array(filtered_messages));

    if let Some(tools) = body_obj.get("tools").and_then(Value::as_array) {
        if tools.is_empty() {
            body_obj.remove("tools");
        } else {
            let mut normalized_tools = Vec::with_capacity(tools.len());
            for tool in tools {
                let Some(t_obj) = tool.as_object() else {
                    normalized_tools.push(tool.clone());
                    continue;
                };
                if t_obj.get("type").and_then(Value::as_str) == Some("function")
                    && t_obj.get("function").is_some_and(js_truthy)
                {
                    normalized_tools.push(tool.clone());
                    continue;
                }
                if t_obj.get("name").is_some_and(js_truthy)
                    && (t_obj.get("input_schema").is_some_and(js_truthy)
                        || t_obj.get("description").is_some_and(js_truthy))
                {
                    let parameters = t_obj
                        .get("input_schema")
                        .filter(|v| js_truthy(v))
                        .cloned()
                        .unwrap_or_else(default_parameters_schema);
                    normalized_tools.push(build_function_tool(
                        t_obj.get("name").cloned().unwrap_or(Value::Null),
                        value_to_js_string(t_obj.get("description")),
                        parameters,
                    ));
                    continue;
                }
                if let Some(decls) = t_obj.get("functionDeclarations").and_then(Value::as_array) {
                    for fn_val in decls {
                        let parameters = fn_val
                            .get("parameters")
                            .filter(|v| js_truthy(v))
                            .cloned()
                            .unwrap_or_else(default_parameters_schema);
                        normalized_tools.push(build_function_tool(
                            fn_val.get("name").cloned().unwrap_or(Value::Null),
                            value_to_js_string(fn_val.get("description")),
                            parameters,
                        ));
                    }
                    continue;
                }
                normalized_tools.push(tool.clone());
            }
            body_obj.insert("tools".to_string(), Value::Array(normalized_tools));
        }
    }

    if let Some(choice_obj) = body_obj.get("tool_choice").and_then(Value::as_object) {
        let c_type = choice_obj.get("type").and_then(Value::as_str);
        if c_type == Some("auto") {
            body_obj.insert("tool_choice".to_string(), Value::String("auto".to_string()));
        } else if c_type == Some("any") {
            body_obj.insert(
                "tool_choice".to_string(),
                Value::String("required".to_string()),
            );
        } else if c_type == Some("tool")
            && let Some(name) = choice_obj.get("name")
            && js_truthy(name)
        {
            let mut fn_obj = Map::new();
            fn_obj.insert("name".to_string(), name.clone());
            let mut tc = Map::new();
            tc.insert("type".to_string(), Value::String("function".to_string()));
            tc.insert("function".to_string(), Value::Object(fn_obj));
            body_obj.insert("tool_choice".to_string(), Value::Object(tc));
        }
    }
}

fn default_parameters_schema() -> Value {
    let mut m = Map::new();
    m.insert("type".to_string(), Value::String("object".to_string()));
    m.insert("properties".to_string(), Value::Object(Map::new()));
    Value::Object(m)
}

fn build_function_tool(name: Value, description: String, parameters: Value) -> Value {
    let mut fn_obj = Map::new();
    fn_obj.insert("name".to_string(), name);
    fn_obj.insert("description".to_string(), Value::String(description));
    fn_obj.insert("parameters".to_string(), parameters);
    let mut wrapper = Map::new();
    wrapper.insert("type".to_string(), Value::String("function".to_string()));
    wrapper.insert("function".to_string(), Value::Object(fn_obj));
    Value::Object(wrapper)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filter_to_openai_format_normalizes_messages_tools_and_tool_choice() {
        let mut body = json!({
            "messages": [
                { "role": "developer", "content": "system rule" },
                {
                    "role": "assistant",
                    "content": [
                        { "type": "thinking", "thinking": "secret", "signature": "sig1" },
                        { "type": "redacted_thinking", "data": "abc" },
                        { "type": "text", "text": "answer", "signature": "sig2", "cache_control": { "type": "ephemeral" } },
                        { "type": "tool_use", "id": "tu_1", "name": "f", "input": {} }
                    ]
                },
                {
                    "role": "user",
                    "content": [
                        { "type": "thinking", "thinking": "only thinking" }
                    ]
                },
                { "role": "tool", "tool_call_id": "call_1", "content": "" }
            ],
            "tools": [
                {
                    "name": "claude_tool",
                    "description": "A Claude tool",
                    "input_schema": { "type": "object", "properties": { "q": { "type": "string" } } }
                },
                {
                    "functionDeclarations": [
                        { "name": "gemini_tool", "description": "A Gemini tool" }
                    ]
                }
            ],
            "tool_choice": { "type": "any" }
        });

        filter_to_openai_format(&mut body, false);

        let msgs = body["messages"].as_array().expect("messages");
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0]["role"], json!("system"));
        assert_eq!(
            msgs[1]["content"],
            json!([{ "type": "text", "text": "answer" }])
        );
        assert_eq!(msgs[2]["role"], json!("tool"));

        assert_eq!(
            body["tools"],
            json!([
                {
                    "type": "function",
                    "function": {
                        "name": "claude_tool",
                        "description": "A Claude tool",
                        "parameters": { "type": "object", "properties": { "q": { "type": "string" } } }
                    }
                },
                {
                    "type": "function",
                    "function": {
                        "name": "gemini_tool",
                        "description": "A Gemini tool",
                        "parameters": { "type": "object", "properties": {} }
                    }
                }
            ])
        );
        assert_eq!(body["tool_choice"], json!("required"));
    }

    #[test]
    fn filter_to_openai_format_respects_preserve_cache_control_and_tool_choice_variants() {
        let mut body = json!({
            "messages": [
                {
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "cached", "signature": "sig", "cache_control": { "type": "ephemeral" } },
                        { "type": "text", "text": "plain" }
                    ]
                }
            ],
            "tools": [],
            "tool_choice": { "type": "tool", "name": "lookup" }
        });

        filter_to_openai_format(&mut body, true);

        assert_eq!(
            body["messages"][0]["content"][0],
            json!({ "type": "text", "text": "cached", "cache_control": { "type": "ephemeral" } })
        );
        assert!(
            body["messages"][0]["content"][1]
                .get("cache_control")
                .is_none()
        );
        assert!(body.get("tools").is_none());
        assert_eq!(
            body["tool_choice"],
            json!({ "type": "function", "function": { "name": "lookup" } })
        );
    }

    #[test]
    fn filter_to_openai_format_preserves_assistant_tool_calls_and_auto_choice() {
        let mut body = json!({
            "messages": [
                {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{ "id": "c1", "type": "function", "function": { "name": "x", "arguments": "{}" } }]
                },
                { "role": "user", "content": "   " }
            ],
            "tool_choice": { "type": "auto" }
        });
        filter_to_openai_format(&mut body, false);
        let msgs = body["messages"].as_array().expect("messages");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["tool_calls"][0]["id"], json!("c1"));
        assert_eq!(body["tool_choice"], json!("auto"));
    }
}
