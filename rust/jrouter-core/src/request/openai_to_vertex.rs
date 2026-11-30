use crate::entropy::RequestEntropy;
use crate::formats::gemini::thinking_signatures;
use crate::request::openai_to_gemini::{GeminiCredentials, openai_to_gemini_request};
use serde_json::Value;

fn remove_key_preserving_order(map: &mut serde_json::Map<String, Value>, key: &str) {
    if map.contains_key(key) {
        let entries: Vec<(String, Value)> = map
            .iter()
            .filter(|(k, _)| k.as_str() != key)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        map.clear();
        for (k, v) in entries {
            map.insert(k, v);
        }
    }
}

fn post_process_for_vertex(mut body: Value) -> Value {
    let vertex_sig = &thinking_signatures().default_thinking_vertex_signature;

    if let Some(contents) = body.get_mut("contents").and_then(Value::as_array_mut) {
        for turn in contents {
            let Some(parts) = turn.get_mut("parts").and_then(Value::as_array_mut) else {
                continue;
            };
            for part in parts {
                let Some(obj) = part.as_object_mut() else {
                    continue;
                };
                if obj.contains_key("thoughtSignature") {
                    obj.insert(
                        "thoughtSignature".to_string(),
                        Value::String(vertex_sig.clone()),
                    );
                }
                if let Some(fc) = obj.get_mut("functionCall").and_then(Value::as_object_mut) {
                    remove_key_preserving_order(fc, "id");
                }
                if let Some(fr) = obj
                    .get_mut("functionResponse")
                    .and_then(Value::as_object_mut)
                {
                    remove_key_preserving_order(fr, "id");
                }
            }
        }
    }

    body
}

/// Port of `openaiToVertexRequest` (`open-sse/translator/request/openai-to-vertex.js`).
pub fn openai_to_vertex_request(
    model: &str,
    body: &Value,
    stream: bool,
    credentials: Option<&GeminiCredentials>,
    entropy: &mut RequestEntropy,
) -> Value {
    let gemini = openai_to_gemini_request(model, body, stream, credentials, entropy);
    post_process_for_vertex(gemini)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn openai_to_vertex_replaces_signature_and_strips_function_ids() {
        let mut entropy = RequestEntropy::default();
        let body = json!({
            "messages": [
                { "role": "user", "content": "hi" },
                {
                    "role": "assistant",
                    "reasoning_content": "thinking",
                    "tool_calls": [
                        { "id": "call_1", "type": "function", "function": { "name": "ls", "arguments": "{}" } }
                    ]
                },
                { "role": "tool", "tool_call_id": "call_1", "content": "a.txt" },
                { "role": "user", "content": "next" }
            ]
        });

        let out = openai_to_vertex_request("gemini-2.5-pro", &body, true, None, &mut entropy);
        let contents = out["contents"].as_array().expect("contents");
        let model_parts = contents[1]["parts"].as_array().expect("model parts");
        let sig_part = model_parts
            .iter()
            .find(|p| p.get("thoughtSignature").is_some())
            .expect("signature part");
        assert_eq!(
            sig_part["thoughtSignature"],
            json!(thinking_signatures().default_thinking_vertex_signature)
        );
        let fc_part = model_parts
            .iter()
            .find(|p| p.get("functionCall").is_some())
            .expect("functionCall part");
        assert!(fc_part["functionCall"].get("id").is_none());
        assert_eq!(
            fc_part["thoughtSignature"],
            json!(thinking_signatures().default_thinking_vertex_signature)
        );

        let tool_parts = contents[2]["parts"].as_array().expect("tool parts");
        assert!(tool_parts[0]["functionResponse"].get("id").is_none());
    }
}
