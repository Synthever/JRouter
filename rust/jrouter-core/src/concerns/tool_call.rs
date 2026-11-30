use crate::concerns::json::js_truthy;
use serde_json::{Map, Value};

fn is_valid_tool_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Generate deterministic tool call ID from position + tool name (`generateToolCallId`).
pub fn generate_tool_call_id(msg_index: usize, tc_index: usize, tool_name: Option<&str>) -> String {
    let name = match tool_name {
        Some(tn) if !tn.is_empty() => {
            let cleaned: String = tn
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            format!("_{cleaned}")
        }
        _ => String::new(),
    };
    format!("call_msg{msg_index}_tc{tc_index}{name}")
}

/// Sanitize ID to match Anthropic pattern (`^[a-zA-Z0-9_-]+$`).
fn sanitize_tool_id(id: Option<&str>) -> Option<String> {
    let id = id?;
    if id.is_empty() {
        return None;
    }
    let sanitized: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if sanitized.is_empty() {
        None
    } else {
        Some(sanitized)
    }
}

/// Port of `ensureToolCallIds` (`open-sse/translator/concerns/toolCall.js`).
pub fn ensure_tool_call_ids(body: &mut Value) {
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };

    for (i, msg) in messages.iter_mut().enumerate() {
        let Some(msg_obj) = msg.as_object_mut() else {
            continue;
        };
        let role = msg_obj
            .get("role")
            .and_then(Value::as_str)
            .map(str::to_string);

        if role.as_deref() == Some("assistant")
            && let Some(tool_calls) = msg_obj.get_mut("tool_calls").and_then(Value::as_array_mut)
        {
            for (j, tc) in tool_calls.iter_mut().enumerate() {
                let Some(tc_obj) = tc.as_object_mut() else {
                    continue;
                };
                let valid_id = tc_obj
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(is_valid_tool_id);
                if !valid_id {
                    let raw_id = tc_obj.get("id").and_then(Value::as_str);
                    let fn_name = tc_obj
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(Value::as_str);
                    let new_id = sanitize_tool_id(raw_id)
                        .unwrap_or_else(|| generate_tool_call_id(i, j, fn_name));
                    tc_obj.insert("id".to_string(), Value::String(new_id));
                }
                if !tc_obj.get("type").is_some_and(js_truthy) {
                    tc_obj.insert("type".to_string(), Value::String("function".to_string()));
                }
                if let Some(func_obj) = tc_obj.get_mut("function").and_then(Value::as_object_mut)
                    && let Some(args) = func_obj.get("arguments")
                    && !args.is_string()
                    && js_truthy(args)
                    && let Ok(serialized) = serde_json::to_string(args)
                {
                    func_obj.insert("arguments".to_string(), Value::String(serialized));
                }
            }
        }

        if role.as_deref() == Some("tool")
            && let Some(tc_id) = msg_obj.get("tool_call_id")
            && js_truthy(tc_id)
            && !tc_id.as_str().is_some_and(is_valid_tool_id)
        {
            let new_id = sanitize_tool_id(tc_id.as_str())
                .unwrap_or_else(|| generate_tool_call_id(i, 0, None));
            msg_obj.insert("tool_call_id".to_string(), Value::String(new_id));
        }

        if let Some(blocks) = msg_obj.get_mut("content").and_then(Value::as_array_mut) {
            for (k, block) in blocks.iter_mut().enumerate() {
                let Some(b_obj) = block.as_object_mut() else {
                    continue;
                };
                let b_type = b_obj
                    .get("type")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if b_type.as_deref() == Some("tool_use")
                    && let Some(bid) = b_obj.get("id")
                    && js_truthy(bid)
                    && !bid.as_str().is_some_and(is_valid_tool_id)
                {
                    let b_name = b_obj.get("name").and_then(Value::as_str);
                    let new_id = sanitize_tool_id(bid.as_str())
                        .unwrap_or_else(|| generate_tool_call_id(i, k, b_name));
                    b_obj.insert("id".to_string(), Value::String(new_id));
                }
                if b_type.as_deref() == Some("tool_result")
                    && let Some(tid) = b_obj.get("tool_use_id")
                    && js_truthy(tid)
                    && !tid.as_str().is_some_and(is_valid_tool_id)
                {
                    let new_id = sanitize_tool_id(tid.as_str())
                        .unwrap_or_else(|| generate_tool_call_id(i, k, None));
                    b_obj.insert("tool_use_id".to_string(), Value::String(new_id));
                }
            }
        }
    }
}

/// Port of `getToolCallIds` (`open-sse/translator/concerns/toolCall.js`).
pub fn get_tool_call_ids(msg: &Value) -> Vec<String> {
    if msg.get("role").and_then(Value::as_str) != Some("assistant") {
        return Vec::new();
    }
    let mut ids = Vec::new();
    if let Some(tool_calls) = msg.get("tool_calls").and_then(Value::as_array) {
        for tc in tool_calls {
            if let Some(id_val) = tc.get("id")
                && js_truthy(id_val)
                && let Some(id) = id_val.as_str()
            {
                ids.push(id.to_string());
            }
        }
    }
    if let Some(blocks) = msg.get("content").and_then(Value::as_array) {
        for block in blocks {
            if block.get("type").and_then(Value::as_str) == Some("tool_use")
                && let Some(id_val) = block.get("id")
                && js_truthy(id_val)
                && let Some(id) = id_val.as_str()
            {
                ids.push(id.to_string());
            }
        }
    }
    ids
}

/// Port of `hasToolResults` (`open-sse/translator/concerns/toolCall.js`).
pub fn has_tool_results(msg: &Value, tool_call_ids: &[String]) -> bool {
    if !js_truthy(msg) || tool_call_ids.is_empty() {
        return false;
    }
    let role = msg.get("role").and_then(Value::as_str);
    if role == Some("tool")
        && let Some(tc_id_val) = msg.get("tool_call_id")
        && js_truthy(tc_id_val)
    {
        return tc_id_val
            .as_str()
            .is_some_and(|id| tool_call_ids.iter().any(|x| x == id));
    }
    if role == Some("user")
        && let Some(blocks) = msg.get("content").and_then(Value::as_array)
    {
        for block in blocks {
            if block.get("type").and_then(Value::as_str) == Some("tool_result")
                && let Some(tuid) = block.get("tool_use_id").and_then(Value::as_str)
                && tool_call_ids.iter().any(|x| x == tuid)
            {
                return true;
            }
        }
    }
    false
}

/// Port of `fixMissingToolResponses` (`open-sse/translator/concerns/toolCall.js`).
pub fn fix_missing_tool_responses(body: &mut Value) {
    let Some(messages) = body.get("messages").and_then(Value::as_array) else {
        return;
    };

    let mut new_messages = Vec::with_capacity(messages.len());
    for i in 0..messages.len() {
        let msg = &messages[i];
        let next_msg = messages.get(i + 1);
        new_messages.push(msg.clone());

        let tool_call_ids = get_tool_call_ids(msg);
        if tool_call_ids.is_empty() {
            continue;
        }

        if let Some(next) = next_msg
            && js_truthy(next)
            && !has_tool_results(next, &tool_call_ids)
        {
            for id in tool_call_ids {
                let mut tool_msg = Map::new();
                tool_msg.insert("role".to_string(), Value::String("tool".to_string()));
                tool_msg.insert("tool_call_id".to_string(), Value::String(id));
                tool_msg.insert("content".to_string(), Value::String(String::new()));
                new_messages.push(Value::Object(tool_msg));
            }
        }
    }

    if let Some(obj) = body.as_object_mut() {
        obj.insert("messages".to_string(), Value::Array(new_messages));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ensure_tool_call_ids_generates_and_sanitizes_ids_and_arguments() {
        let mut body = json!({
            "messages": [
                {
                    "role": "assistant",
                    "tool_calls": [
                        { "function": { "name": "get_weather", "arguments": { "city": "NYC" } } },
                        { "id": "bad@id!1", "type": "function", "function": { "name": "search", "arguments": "{}" } },
                        { "id": "@@@", "function": { "name": "fallback_tool", "arguments": "{}" } }
                    ]
                },
                {
                    "role": "tool",
                    "tool_call_id": "bad@id!1",
                    "content": "ok"
                },
                {
                    "role": "assistant",
                    "content": [
                        { "type": "tool_use", "id": "tu$1", "name": "read_file", "input": {} }
                    ]
                },
                {
                    "role": "user",
                    "content": [
                        { "type": "tool_result", "tool_use_id": "tu$1", "content": "data" }
                    ]
                }
            ]
        });

        ensure_tool_call_ids(&mut body);

        let tcs = body["messages"][0]["tool_calls"]
            .as_array()
            .expect("tool_calls");
        assert_eq!(tcs[0]["id"], json!("call_msg0_tc0_get_weather"));
        assert_eq!(tcs[0]["type"], json!("function"));
        assert_eq!(tcs[0]["function"]["arguments"], json!("{\"city\":\"NYC\"}"));
        assert_eq!(tcs[1]["id"], json!("badid1"));
        assert_eq!(tcs[2]["id"], json!("call_msg0_tc2_fallback_tool"));

        assert_eq!(body["messages"][1]["tool_call_id"], json!("badid1"));
        assert_eq!(body["messages"][2]["content"][0]["id"], json!("tu1"));
        assert_eq!(
            body["messages"][3]["content"][0]["tool_use_id"],
            json!("tu1")
        );
    }

    #[test]
    fn fix_missing_tool_responses_inserts_synthetic_tool_messages_for_orphans() {
        let mut body = json!({
            "messages": [
                {
                    "role": "assistant",
                    "tool_calls": [
                        { "id": "call_1", "type": "function", "function": { "name": "a", "arguments": "{}" } },
                        { "id": "call_2", "type": "function", "function": { "name": "b", "arguments": "{}" } }
                    ]
                },
                { "role": "user", "content": "actually never mind" },
                {
                    "role": "assistant",
                    "tool_calls": [
                        { "id": "call_3", "type": "function", "function": { "name": "c", "arguments": "{}" } }
                    ]
                },
                { "role": "tool", "tool_call_id": "call_3", "content": "done" }
            ]
        });

        fix_missing_tool_responses(&mut body);

        let msgs = body["messages"].as_array().expect("messages");
        assert_eq!(msgs.len(), 6);
        assert_eq!(
            msgs[1],
            json!({ "role": "tool", "tool_call_id": "call_1", "content": "" })
        );
        assert_eq!(
            msgs[2],
            json!({ "role": "tool", "tool_call_id": "call_2", "content": "" })
        );
        assert_eq!(
            msgs[3],
            json!({ "role": "user", "content": "actually never mind" })
        );
        assert_eq!(
            msgs[5],
            json!({ "role": "tool", "tool_call_id": "call_3", "content": "done" })
        );
    }

    #[test]
    fn fix_missing_tool_responses_handles_claude_tool_use_and_trailing_assistant() {
        let mut body = json!({
            "messages": [
                {
                    "role": "assistant",
                    "content": [{ "type": "tool_use", "id": "tu_1", "name": "f", "input": {} }]
                },
                {
                    "role": "user",
                    "content": [{ "type": "tool_result", "tool_use_id": "tu_1", "content": "ok" }]
                },
                {
                    "role": "assistant",
                    "tool_calls": [{ "id": "call_tail", "type": "function", "function": { "name": "g", "arguments": "{}" } }]
                }
            ]
        });

        fix_missing_tool_responses(&mut body);
        let msgs = body["messages"].as_array().expect("messages");
        // Both matched tool_result and trailing assistant without nextMsg remain untouched
        assert_eq!(msgs.len(), 3);
    }
}
