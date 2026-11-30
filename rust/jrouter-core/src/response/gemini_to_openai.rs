//! Port of `open-sse/translator/response/gemini-to-openai.js`.
//!
//! Registered for `gemini`, `gemini-cli`, `antigravity` and `vertex` upstreams:
//! all four stream the same `candidates[0].content.parts` shape, with
//! Antigravity wrapping it in `{ response: ... }`.

use super::{
    DEFAULT_IMAGE_MIME, OPENAI_FINISH_STOP, OPENAI_FINISH_TOOL_CALLS, ROLE_ASSISTANT,
    ResponseState, build_chunk, build_chunk_raw, encode_data_uri, reasoning_delta,
    to_openai_finish, to_openai_usage,
};
use serde_json::{Value, json};

fn chunk_meta(state: &ResponseState) -> (String, i64, String) {
    (
        format!(
            "chatcmpl-{}",
            state.message_id.clone().unwrap_or_default()
        ),
        state.now(),
        state.model.clone().unwrap_or_default(),
    )
}

/// Build a `tool_calls` chunk from a Gemini `functionCall` part.
fn emit_function_call(
    function_call: &Value,
    state: &mut ResponseState,
    signature: Option<&str>,
) -> Value {
    let raw_name = function_call
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // Restore the original tool name when the request was cloaked.
    let name = state.original_tool_name(raw_name);
    let args = function_call
        .get("args")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let tool_call_index = state.function_index;
    state.function_index += 1;
    let call_id = function_call
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{name}-{}-{tool_call_index}", state.now_ms()));

    if let Some(sig) = signature {
        state
            .thought_signatures
            .push((call_id.clone(), sig.to_string()));
    }

    // Gemini's own counter stays separate from `state.tool_calls`, which the
    // OpenAI → Claude translator uses for its block bookkeeping.
    state.gemini_tool_call_count += 1;

    let (id, created, model) = chunk_meta(state);
    build_chunk_raw(
        &id,
        created,
        &model,
        json!({
            "tool_calls": [{
                "id": call_id,
                "index": tool_call_index,
                "type": "function",
                "function": {
                    "name": name,
                    "arguments": args.to_string(),
                },
            }]
        }),
        None,
    )
}

/// Gemini (or Antigravity-wrapped Gemini) chunk → OpenAI chunks.
pub fn gemini_to_openai_response(chunk: &Value, state: &mut ResponseState) -> Vec<Value> {
    if chunk.is_null() {
        return Vec::new();
    }
    let response = chunk.get("response").unwrap_or(chunk);
    let Some(candidate) = response
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
    else {
        return Vec::new();
    };

    let mut results: Vec<Value> = Vec::new();

    if state.message_id.is_none() {
        state.message_id = Some(
            response
                .get("responseId")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("msg_{}", state.now_ms())),
        );
        if state.model.is_none() || state.model.as_deref() == Some("") {
            state.model = Some(
                response
                    .get("modelVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("gemini")
                    .to_string(),
            );
        }
        state.function_index = 0;
        state.gemini_tool_call_count = 0;
        results.push(build_chunk(
            state,
            json!({ "role": ROLE_ASSISTANT }),
            None,
        ));
    }

    if let Some(parts) = candidate
        .get("content")
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
    {
        for part in parts {
            let signature = part
                .get("thoughtSignature")
                .or_else(|| part.get("thought_signature"))
                .and_then(Value::as_str);
            if let Some(sig) = signature {
                state.pending_thought_signature = Some(sig.to_string());
            }
            let is_thought = part.get("thought").and_then(Value::as_bool) == Some(true);

            if signature.is_some() {
                let text = part.get("text").and_then(Value::as_str).unwrap_or("");
                let has_text = !text.is_empty();
                let function_call = part.get("functionCall");

                // A standalone signature part carries no content: keep it pending
                // for the function call that follows.
                if !has_text && function_call.is_none() {
                    continue;
                }
                if has_text {
                    let delta = if is_thought {
                        reasoning_delta(text)
                    } else {
                        json!({ "content": text })
                    };
                    results.push(build_chunk(state, delta, None));
                }
                if let Some(call) = function_call {
                    let sig = signature.map(str::to_string);
                    results.push(emit_function_call(call, state, sig.as_deref()));
                    state.pending_thought_signature = None;
                }
                continue;
            }

            let text = part.get("text").and_then(Value::as_str).unwrap_or("");
            if !text.is_empty() {
                let delta = if is_thought {
                    reasoning_delta(text)
                } else {
                    json!({ "content": text })
                };
                results.push(build_chunk(state, delta, None));
            }

            if let Some(call) = part.get("functionCall") {
                let sig = state.pending_thought_signature.clone();
                results.push(emit_function_call(call, state, sig.as_deref()));
                state.pending_thought_signature = None;
            }

            let inline = part
                .get("inlineData")
                .or_else(|| part.get("inline_data"));
            if let Some(data) = inline.and_then(|d| d.get("data")).and_then(Value::as_str) {
                let mime = inline
                    .and_then(|d| {
                        d.get("mimeType")
                            .or_else(|| d.get("mime_type"))
                            .and_then(Value::as_str)
                    })
                    .unwrap_or(DEFAULT_IMAGE_MIME);
                results.push(build_chunk(
                    state,
                    json!({
                        "images": [{
                            "type": "image_url",
                            "image_url": { "url": encode_data_uri(mime, data) }
                        }]
                    }),
                    None,
                ));
            }
        }
    }

    let usage_meta = response.get("usageMetadata").or_else(|| chunk.get("usageMetadata"));
    if let Some(usage) = to_openai_usage(usage_meta, "gemini") {
        state.usage = Some(usage);
    }

    if let Some(raw_finish) = candidate.get("finishReason").and_then(Value::as_str) {
        let mut finish = to_openai_finish(raw_finish, "gemini");
        if finish == OPENAI_FINISH_STOP && state.gemini_tool_call_count > 0 {
            finish = OPENAI_FINISH_TOOL_CALLS.to_string();
        }
        let mut final_chunk = build_chunk(state, json!({}), Some(&finish));
        if let Some(usage) = &state.usage {
            final_chunk["usage"] = usage.clone();
        }
        results.push(final_chunk);
        state.finish_reason = Some(finish);
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn state() -> ResponseState {
        ResponseState {
            now_secs: Some(1_700_000_000),
            ..Default::default()
        }
    }

    #[test]
    fn text_stream_emits_role_then_content_then_finish_with_usage() {
        let mut s = state();
        let first = gemini_to_openai_response(
            &json!({
                "candidates": [{
                    "content": { "parts": [{ "text": "Hel" }] },
                    "index": 0
                }],
                "responseId": "r-1",
                "modelVersion": "gemini-3-pro"
            }),
            &mut s,
        );
        assert_eq!(first.len(), 2, "role chunk + content chunk");
        assert_eq!(first[0]["choices"][0]["delta"]["role"], json!("assistant"));
        assert_eq!(first[1]["choices"][0]["delta"]["content"], json!("Hel"));
        assert_eq!(first[1]["id"], json!("chatcmpl-r-1"));
        assert_eq!(first[1]["model"], json!("gemini-3-pro"));

        let last = gemini_to_openai_response(
            &json!({
                "candidates": [{
                    "content": { "parts": [{ "text": "lo" }] },
                    "finishReason": "STOP"
                }],
                "usageMetadata": {
                    "promptTokenCount": 10,
                    "candidatesTokenCount": 4,
                    "totalTokenCount": 14
                }
            }),
            &mut s,
        );
        assert_eq!(last.len(), 2);
        assert_eq!(last[1]["choices"][0]["finish_reason"], json!("stop"));
        assert_eq!(last[1]["usage"]["total_tokens"], json!(14));
    }

    #[test]
    fn thought_parts_become_reasoning_content() {
        let mut s = state();
        let out = gemini_to_openai_response(
            &json!({
                "candidates": [{
                    "content": { "parts": [
                        { "text": "thinking...", "thought": true },
                        { "text": "answer" }
                    ]}
                }]
            }),
            &mut s,
        );
        let deltas: Vec<&Value> = out.iter().map(|c| &c["choices"][0]["delta"]).collect();
        assert_eq!(deltas[1]["reasoning_content"], json!("thinking..."));
        assert_eq!(deltas[2]["content"], json!("answer"));
    }

    #[test]
    fn function_call_with_signature_records_it_and_switches_finish_to_tool_calls() {
        let mut s = state();
        let out = gemini_to_openai_response(
            &json!({
                "candidates": [{
                    "content": { "parts": [{
                        "thoughtSignature": "sig-1",
                        "functionCall": { "name": "get_weather", "args": { "city": "Paris" } }
                    }]},
                    "finishReason": "STOP"
                }]
            }),
            &mut s,
        );
        let tool_chunk = out
            .iter()
            .find(|c| c["choices"][0]["delta"].get("tool_calls").is_some())
            .expect("tool call chunk");
        assert_eq!(
            tool_chunk["choices"][0]["delta"]["tool_calls"][0]["function"]["name"],
            json!("get_weather")
        );
        assert_eq!(
            tool_chunk["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
            json!("{\"city\":\"Paris\"}")
        );
        assert_eq!(s.thought_signatures.len(), 1);
        assert_eq!(s.thought_signatures[0].1, "sig-1");

        let finish = out.last().expect("finish chunk");
        assert_eq!(finish["choices"][0]["finish_reason"], json!("tool_calls"));
    }

    #[test]
    fn cloaked_tool_names_are_restored() {
        let mut s = state();
        s.tool_name_map = Some(HashMap::from([(
            "get_weather_ide".to_string(),
            "get_weather".to_string(),
        )]));
        let out = gemini_to_openai_response(
            &json!({
                "candidates": [{
                    "content": { "parts": [{ "functionCall": { "name": "get_weather_ide", "args": {} } }] }
                }]
            }),
            &mut s,
        );
        let tool_chunk = out
            .iter()
            .find(|c| c["choices"][0]["delta"].get("tool_calls").is_some())
            .expect("tool call chunk");
        assert_eq!(
            tool_chunk["choices"][0]["delta"]["tool_calls"][0]["function"]["name"],
            json!("get_weather")
        );
    }

    #[test]
    fn antigravity_envelope_and_inline_images_are_handled() {
        let mut s = state();
        let out = gemini_to_openai_response(
            &json!({
                "response": {
                    "candidates": [{
                        "content": { "parts": [{
                            "inlineData": { "mimeType": "image/webp", "data": "AAA" }
                        }] }
                    }],
                    "responseId": "ag-1"
                }
            }),
            &mut s,
        );
        let image_chunk = out
            .iter()
            .find(|c| c["choices"][0]["delta"].get("images").is_some())
            .expect("image chunk");
        assert_eq!(
            image_chunk["choices"][0]["delta"]["images"][0]["image_url"]["url"],
            json!("data:image/webp;base64,AAA")
        );
    }

    #[test]
    fn chunks_without_candidates_are_ignored() {
        let mut s = state();
        assert!(gemini_to_openai_response(&json!({ "usageMetadata": {} }), &mut s).is_empty());
        assert!(gemini_to_openai_response(&Value::Null, &mut s).is_empty());
    }
}
