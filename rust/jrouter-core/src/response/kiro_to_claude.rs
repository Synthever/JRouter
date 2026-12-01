//! Port of `open-sse/translator/response/kiro-to-claude.js`.
//!
//! This translator never sees raw AWS-EventStream frames:
//! `KiroExecutor.transformEventStreamToSSE()` already emits OpenAI-shaped
//! `chat.completion.chunk` objects (or `data: {...}` SSE strings wrapping them),
//! so the job is OpenAI chunk → Claude SSE events — the same transformation
//! `openai-to-claude.js` performs, re-implemented here so the direct
//! `kiro:claude` route is self-contained.

use super::{CLAUDE_STOP_END_TURN, CLAUDE_STOP_MAX_TOKENS, CLAUDE_STOP_TOOL_USE, ResponseState};
use serde_json::{Map, Value, json};

/// Flipped to `true` once the port matches the JS translator.
pub const IMPLEMENTED: bool = true;

// Block bookkeeping is per-translator: the JS state fields are recreated in
// `state.scratch` so the shared Claude fields stay owned by `openai_to_claude`.
const MESSAGE_START_SENT: &str = "kiro_to_claude:message_start_sent";
const NEXT_BLOCK_INDEX: &str = "kiro_to_claude:next_block_index";
const THINKING_BLOCK_STARTED: &str = "kiro_to_claude:thinking_block_started";
const THINKING_BLOCK_INDEX: &str = "kiro_to_claude:thinking_block_index";
const TEXT_BLOCK_STARTED: &str = "kiro_to_claude:text_block_started";
const TEXT_BLOCK_CLOSED: &str = "kiro_to_claude:text_block_closed";
const TEXT_BLOCK_INDEX: &str = "kiro_to_claude:text_block_index";
const TOOL_ARG_BUFFERS: &str = "kiro_to_claude:tool_arg_buffers";
const TOOL_ORDER: &str = "kiro_to_claude:tool_order";

/// JS truthiness (`if (x)`): `null`/`undefined`, `false`, `0`, `NaN` and `""`
/// are falsy; empty arrays and objects are not.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn flag(state: &ResponseState, key: &str) -> bool {
    state
        .scratch
        .get(key)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn set_flag(state: &mut ResponseState, key: &str, value: bool) {
    state.scratch.insert(key.to_string(), Value::Bool(value));
}

fn index(state: &ResponseState, key: &str) -> i64 {
    state.scratch.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn set_index(state: &mut ResponseState, key: &str, value: i64) {
    state.scratch.insert(key.to_string(), json!(value));
}

/// `state.nextBlockIndex++`.
fn next_block_index(state: &mut ResponseState) -> i64 {
    let block = index(state, NEXT_BLOCK_INDEX);
    set_index(state, NEXT_BLOCK_INDEX, block + 1);
    block
}

fn stop_thinking_block(state: &mut ResponseState, results: &mut Vec<Value>) {
    if !flag(state, THINKING_BLOCK_STARTED) {
        return;
    }
    results.push(json!({
        "type": "content_block_stop",
        "index": index(state, THINKING_BLOCK_INDEX),
    }));
    set_flag(state, THINKING_BLOCK_STARTED, false);
}

fn stop_text_block(state: &mut ResponseState, results: &mut Vec<Value>) {
    if !flag(state, TEXT_BLOCK_STARTED) || flag(state, TEXT_BLOCK_CLOSED) {
        return;
    }
    set_flag(state, TEXT_BLOCK_CLOSED, true);
    results.push(json!({
        "type": "content_block_stop",
        "index": index(state, TEXT_BLOCK_INDEX),
    }));
    set_flag(state, TEXT_BLOCK_STARTED, false);
}

/// `convertFinishReason`: OpenAI finish reason → Claude stop reason.
fn convert_finish_reason(reason: &Value) -> &'static str {
    match reason.as_str() {
        Some("stop") => CLAUDE_STOP_END_TURN,
        Some("length") => CLAUDE_STOP_MAX_TOKENS,
        Some("tool_calls") => CLAUDE_STOP_TOOL_USE,
        _ => CLAUDE_STOP_END_TURN,
    }
}

/// Remember a tool-call index in first-seen order, mirroring JS `Map` iteration
/// (which the finish event relies on to close blocks in emission order).
fn remember_tool_index(state: &mut ResponseState, tool_index: i64) {
    let mut order: Vec<i64> = state
        .scratch
        .get(TOOL_ORDER)
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    order.push(tool_index);
    state.scratch.insert(TOOL_ORDER.to_string(), json!(order));
}

fn tool_order(state: &ResponseState) -> Vec<i64> {
    state
        .scratch
        .get(TOOL_ORDER)
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

fn append_tool_arguments(state: &mut ResponseState, tool_index: i64, fragment: &str) {
    let key = tool_index.to_string();
    let mut buffers = match state.scratch.remove(TOOL_ARG_BUFFERS) {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let existing = buffers.get(&key).and_then(Value::as_str).unwrap_or("");
    buffers.insert(key, Value::String(format!("{existing}{fragment}")));
    state
        .scratch
        .insert(TOOL_ARG_BUFFERS.to_string(), Value::Object(buffers));
}

/// One OpenAI-format chunk (from `KiroExecutor`) → Claude SSE events.
pub fn kiro_to_claude_response(chunk: &Value, state: &mut ResponseState) -> Vec<Value> {
    // The direct path always hands us objects; tolerate strings defensively the
    // way the JS does (`data: {...}` payloads and the `[DONE]` sentinel).
    let parsed;
    let data = if let Some(text) = chunk.as_str() {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return Vec::new();
        }
        let payload = trimmed.strip_prefix("data:").map_or(trimmed, str::trim);
        match serde_json::from_str::<Value>(payload) {
            Ok(value) => {
                parsed = value;
                &parsed
            }
            Err(_) => return Vec::new(),
        }
    } else {
        chunk
    };

    let Some(choice) = data
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
    else {
        return Vec::new();
    };
    if !truthy(choice) {
        return Vec::new();
    }

    let mut results: Vec<Value> = Vec::new();
    let empty_delta = Value::Object(Map::new());
    let delta = choice
        .get("delta")
        .filter(|value| truthy(value))
        .unwrap_or(&empty_delta);

    // Track usage when present on the chunk.
    if let Some(usage) = data
        .get("usage")
        .filter(|value| value.is_object() || value.is_array())
    {
        let prompt_tokens = usage
            .get("prompt_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let output_tokens = usage
            .get("completion_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let mut claude_usage = json!({
            "input_tokens": prompt_tokens,
            "output_tokens": output_tokens,
        });
        // Both spellings are accepted: the Kiro executor emits the Chat shape,
        // passthrough responses use `prompt_tokens_details`.
        let cache_read = usage
            .get("cache_read_input_tokens")
            .filter(|value| !value.is_null())
            .or_else(|| {
                usage
                    .get("prompt_tokens_details")
                    .and_then(|details| details.get("cached_tokens"))
            });
        let cache_creation = usage
            .get("cache_creation_input_tokens")
            .filter(|value| !value.is_null())
            .or_else(|| {
                usage
                    .get("prompt_tokens_details")
                    .and_then(|details| details.get("cache_creation_tokens"))
            });
        if let Some(cache_read) = cache_read.and_then(Value::as_i64) {
            claude_usage["cache_read_input_tokens"] = json!(cache_read);
        }
        if let Some(cache_creation) = cache_creation.and_then(Value::as_i64) {
            claude_usage["cache_creation_input_tokens"] = json!(cache_creation);
        }
        state.usage = Some(claude_usage);
    }

    // First chunk → emit message_start.
    if !flag(state, MESSAGE_START_SENT) {
        set_flag(state, MESSAGE_START_SENT, true);
        let message_id = data
            .get("id")
            .and_then(Value::as_str)
            .map(|id| id.replacen("chatcmpl-", "", 1))
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| format!("msg_{}", state.now_ms()));
        state.message_id = Some(message_id.clone());
        state.model = Some(
            data.get("model")
                .and_then(Value::as_str)
                .filter(|model| !model.is_empty())
                .unwrap_or("kiro")
                .to_string(),
        );
        set_index(state, NEXT_BLOCK_INDEX, 0);

        results.push(json!({
            "type": "message_start",
            "message": {
                "id": message_id,
                "type": "message",
                "role": "assistant",
                "model": state.model.clone().unwrap_or_else(|| "kiro".to_string()),
                "content": [],
                "stop_reason": null,
                "stop_sequence": null,
                "usage": { "input_tokens": 0, "output_tokens": 0 },
            },
        }));
    }

    // Reasoning / thinking content (`reasoning_content`, or `reasoning` from
    // compatibility layers).
    let reasoning_content = delta
        .get("reasoning_content")
        .filter(|value| truthy(value))
        .or_else(|| delta.get("reasoning").filter(|value| truthy(value)));
    if let Some(reasoning_content) = reasoning_content {
        stop_text_block(state, &mut results);
        if !flag(state, THINKING_BLOCK_STARTED) {
            let block = next_block_index(state);
            set_index(state, THINKING_BLOCK_INDEX, block);
            set_flag(state, THINKING_BLOCK_STARTED, true);
            results.push(json!({
                "type": "content_block_start",
                "index": block,
                "content_block": { "type": "thinking", "thinking": "" },
            }));
        }
        results.push(json!({
            "type": "content_block_delta",
            "index": index(state, THINKING_BLOCK_INDEX),
            "delta": { "type": "thinking_delta", "thinking": reasoning_content },
        }));
    }

    // Regular text content.
    if let Some(content) = delta.get("content").filter(|value| truthy(value)) {
        stop_thinking_block(state, &mut results);
        if !flag(state, TEXT_BLOCK_STARTED) {
            let block = next_block_index(state);
            set_index(state, TEXT_BLOCK_INDEX, block);
            set_flag(state, TEXT_BLOCK_STARTED, true);
            set_flag(state, TEXT_BLOCK_CLOSED, false);
            results.push(json!({
                "type": "content_block_start",
                "index": block,
                "content_block": { "type": "text", "text": "" },
            }));
        }
        results.push(json!({
            "type": "content_block_delta",
            "index": index(state, TEXT_BLOCK_INDEX),
            "delta": { "type": "text_delta", "text": content },
        }));
    }

    // Tool calls.
    if let Some(tool_calls) = delta.get("tool_calls").filter(|value| truthy(value)) {
        // A non-iterable truthy value is a JS TypeError; there is no safe Rust
        // equivalent, so anything that is not an array is ignored.
        if let Some(tool_calls) = tool_calls.as_array() {
            for tool_call in tool_calls {
                let tool_index = tool_call.get("index").and_then(Value::as_i64).unwrap_or(0);

                if let Some(id) = tool_call.get("id").filter(|value| truthy(value)) {
                    stop_thinking_block(state, &mut results);
                    stop_text_block(state, &mut results);
                    let block_index = next_block_index(state);
                    let raw_name = tool_call
                        .get("function")
                        .and_then(|function| function.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let name = state.original_tool_name(raw_name);

                    if !state.tool_calls.contains_key(&tool_index) {
                        remember_tool_index(state, tool_index);
                    }
                    state.tool_calls.insert(
                        tool_index,
                        json!({
                            "id": id,
                            "name": name,
                            "block_index": block_index,
                        }),
                    );
                    results.push(json!({
                        "type": "content_block_start",
                        "index": block_index,
                        "content_block": {
                            "type": "tool_use",
                            "id": id,
                            "name": name,
                            "input": {},
                        },
                    }));
                }

                if let Some(arguments) = tool_call
                    .get("function")
                    .and_then(|function| function.get("arguments"))
                    .and_then(Value::as_str)
                    .filter(|arguments| !arguments.is_empty())
                {
                    // Only arguments for a call whose `id` already arrived are
                    // buffered (the JS requires the `toolCalls` entry to exist).
                    if state.tool_calls.contains_key(&tool_index) {
                        append_tool_arguments(state, tool_index, arguments);
                    }
                }
            }
        }
    }

    // Finish.
    if let Some(finish_reason) = choice.get("finish_reason").filter(|value| truthy(value)) {
        stop_thinking_block(state, &mut results);
        stop_text_block(state, &mut results);

        let buffers = state
            .scratch
            .get(TOOL_ARG_BUFFERS)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for tool_index in tool_order(state) {
            let Some(tool_info) = state.tool_calls.get(&tool_index) else {
                continue;
            };
            let block_index = tool_info.get("block_index").cloned().unwrap_or(Value::Null);
            if let Some(buffered) = buffers
                .get(&tool_index.to_string())
                .and_then(Value::as_str)
                .filter(|buffered| !buffered.is_empty())
            {
                results.push(json!({
                    "type": "content_block_delta",
                    "index": block_index.clone(),
                    "delta": { "type": "input_json_delta", "partial_json": buffered },
                }));
            }
            results.push(json!({
                "type": "content_block_stop",
                "index": block_index,
            }));
        }

        state.finish_reason = Some(
            finish_reason
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| finish_reason.to_string()),
        );
        let final_usage = state
            .usage
            .clone()
            .unwrap_or_else(|| json!({ "input_tokens": 0, "output_tokens": 0 }));
        results.push(json!({
            "type": "message_delta",
            "delta": { "stop_reason": convert_finish_reason(finish_reason) },
            "usage": final_usage,
        }));
        results.push(json!({ "type": "message_stop" }));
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
            now_ms: Some(1_700_000_000_000),
            ..Default::default()
        }
    }

    fn chunk(delta: Value, finish_reason: Value) -> Value {
        json!({
            "id": "chatcmpl-1700000000000",
            "object": "chat.completion.chunk",
            "created": 1_700_000_000,
            "model": "claude-sonnet-4.5",
            "choices": [{ "index": 0, "delta": delta, "finish_reason": finish_reason }],
        })
    }

    #[test]
    fn text_chunks_open_message_start_then_a_single_text_block() {
        let mut s = state();
        let out = kiro_to_claude_response(
            &chunk(json!({ "role": "assistant", "content": "Hi" }), Value::Null),
            &mut s,
        );
        assert_eq!(out.len(), 3);
        assert_eq!(out[0]["type"], json!("message_start"));
        assert_eq!(out[0]["message"]["id"], json!("1700000000000"));
        assert_eq!(out[0]["message"]["type"], json!("message"));
        assert_eq!(out[0]["message"]["role"], json!("assistant"));
        assert_eq!(out[0]["message"]["model"], json!("claude-sonnet-4.5"));
        assert_eq!(out[0]["message"]["content"], json!([]));
        assert_eq!(out[0]["message"]["stop_reason"], Value::Null);
        assert_eq!(
            out[0]["message"]["usage"],
            json!({ "input_tokens": 0, "output_tokens": 0 })
        );
        assert_eq!(out[1]["type"], json!("content_block_start"));
        assert_eq!(out[1]["index"], json!(0));
        assert_eq!(
            out[1]["content_block"],
            json!({ "type": "text", "text": "" })
        );
        assert_eq!(
            out[2],
            json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "text_delta", "text": "Hi" },
            })
        );

        let more =
            kiro_to_claude_response(&chunk(json!({ "content": " there" }), Value::Null), &mut s);
        assert_eq!(more.len(), 1);
        assert_eq!(more[0]["index"], json!(0));
        assert_eq!(more[0]["delta"]["text"], json!(" there"));
    }

    #[test]
    fn reasoning_then_text_closes_the_thinking_block_before_the_text_block() {
        let mut s = state();
        let thinking = kiro_to_claude_response(
            &chunk(json!({ "reasoning_content": "hmm" }), Value::Null),
            &mut s,
        );
        assert_eq!(thinking.len(), 3, "message_start + thinking start + delta");
        assert_eq!(thinking[1]["type"], json!("content_block_start"));
        assert_eq!(thinking[1]["index"], json!(0));
        assert_eq!(
            thinking[1]["content_block"],
            json!({ "type": "thinking", "thinking": "" })
        );
        assert_eq!(
            thinking[2],
            json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "thinking_delta", "thinking": "hmm" },
            })
        );

        let text =
            kiro_to_claude_response(&chunk(json!({ "content": "answer" }), Value::Null), &mut s);
        assert_eq!(text.len(), 3);
        assert_eq!(text[0], json!({ "type": "content_block_stop", "index": 0 }));
        assert_eq!(text[1]["type"], json!("content_block_start"));
        assert_eq!(text[1]["index"], json!(1));
        assert_eq!(text[2]["index"], json!(1));

        let finish = kiro_to_claude_response(&chunk(json!({}), json!("stop")), &mut s);
        assert_eq!(finish.len(), 3);
        assert_eq!(
            finish[0],
            json!({ "type": "content_block_stop", "index": 1 })
        );
        assert_eq!(
            finish[1],
            json!({
                "type": "message_delta",
                "delta": { "stop_reason": "end_turn" },
                "usage": { "input_tokens": 0, "output_tokens": 0 },
            })
        );
        assert_eq!(finish[2], json!({ "type": "message_stop" }));

        // A second finish chunk repeats the terminal pair, like the JS does.
        let again = kiro_to_claude_response(&chunk(json!({}), json!("stop")), &mut s);
        assert_eq!(again.len(), 2);
        assert_eq!(again[1], json!({ "type": "message_stop" }));
    }

    #[test]
    fn reasoning_and_text_in_one_chunk_switch_blocks_in_order() {
        let mut s = state();
        let out = kiro_to_claude_response(
            &chunk(
                json!({ "reasoning_content": "think", "content": "say" }),
                Value::Null,
            ),
            &mut s,
        );
        let kinds: Vec<&str> = out
            .iter()
            .map(|event| event["type"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            kinds,
            vec![
                "message_start",
                "content_block_start",
                "content_block_delta",
                "content_block_stop",
                "content_block_start",
                "content_block_delta",
            ]
        );
        assert_eq!(out[2]["delta"]["type"], json!("thinking_delta"));
        assert_eq!(out[3]["index"], json!(0));
        assert_eq!(out[4]["index"], json!(1));
        assert_eq!(out[5]["delta"]["type"], json!("text_delta"));
    }

    #[test]
    fn tool_use_blocks_accumulate_arguments_and_close_on_finish() {
        let mut s = state();
        s.tool_name_map = Some(HashMap::from([(
            "mcp_tool".to_string(),
            "mcp.tool".to_string(),
        )]));

        let start = kiro_to_claude_response(
            &chunk(
                json!({
                    "role": "assistant",
                    "tool_calls": [{
                        "index": 0,
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": "mcp_tool", "arguments": "" }
                    }]
                }),
                Value::Null,
            ),
            &mut s,
        );
        assert_eq!(start.len(), 2);
        assert_eq!(start[0]["type"], json!("message_start"));
        assert_eq!(start[1]["type"], json!("content_block_start"));
        assert_eq!(start[1]["index"], json!(0));
        assert_eq!(
            start[1]["content_block"],
            json!({
                "type": "tool_use",
                "id": "call_1",
                "name": "mcp.tool",
                "input": {},
            })
        );

        for fragment in ["{\"q\"", ":1}"] {
            let out = kiro_to_claude_response(
                &chunk(
                    json!({
                        "tool_calls": [{
                            "index": 0,
                            "function": { "arguments": fragment }
                        }]
                    }),
                    Value::Null,
                ),
                &mut s,
            );
            assert!(out.is_empty());
        }

        let finish = kiro_to_claude_response(&chunk(json!({}), json!("tool_calls")), &mut s);
        assert_eq!(finish.len(), 4);
        assert_eq!(
            finish[0],
            json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "input_json_delta", "partial_json": "{\"q\":1}" },
            })
        );
        assert_eq!(
            finish[1],
            json!({ "type": "content_block_stop", "index": 0 })
        );
        assert_eq!(finish[2]["delta"]["stop_reason"], json!("tool_use"));
        assert_eq!(finish[3], json!({ "type": "message_stop" }));
        assert_eq!(s.finish_reason.as_deref(), Some("tool_calls"));
    }

    #[test]
    fn two_tool_calls_close_in_emission_order_even_when_indexes_arrive_unordered() {
        let mut s = state();
        kiro_to_claude_response(
            &chunk(
                json!({
                    "tool_calls": [{
                        "index": 1,
                        "id": "call_b",
                        "function": { "name": "b", "arguments": "{}" }
                    }]
                }),
                Value::Null,
            ),
            &mut s,
        );
        kiro_to_claude_response(
            &chunk(
                json!({
                    "tool_calls": [{
                        "index": 0,
                        "id": "call_a",
                        "function": { "name": "a", "arguments": "{}" }
                    }]
                }),
                Value::Null,
            ),
            &mut s,
        );

        let finish = kiro_to_claude_response(&chunk(json!({}), json!("tool_calls")), &mut s);
        let stops: Vec<i64> = finish
            .iter()
            .filter(|event| event["type"] == json!("content_block_stop"))
            .map(|event| event["index"].as_i64().unwrap_or(-1))
            .collect();
        // Block 0 belongs to tool index 1 (seen first), block 1 to tool index 0.
        assert_eq!(stops, vec![0, 1]);

        let deltas: Vec<String> = finish
            .iter()
            .filter(|event| event["type"] == json!("content_block_delta"))
            .map(|event| {
                event["delta"]["partial_json"]
                    .as_str()
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        assert_eq!(deltas, vec!["{}".to_string(), "{}".to_string()]);
    }

    #[test]
    fn usage_chunks_replace_state_and_ride_on_the_message_delta() {
        let mut s = state();
        kiro_to_claude_response(&chunk(json!({ "content": "hi" }), Value::Null), &mut s);
        let finish = kiro_to_claude_response(
            &json!({
                "id": "chatcmpl-1700000000000",
                "model": "claude-sonnet-4.5",
                "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
                "usage": {
                    "prompt_tokens": 10,
                    "completion_tokens": 5,
                    "cache_read_input_tokens": 3,
                    "prompt_tokens_details": {
                        "cached_tokens": 99,
                        "cache_creation_tokens": 2
                    }
                }
            }),
            &mut s,
        );
        // Text block closes first, then message_delta + message_stop.
        assert_eq!(finish.len(), 3);
        assert_eq!(
            finish[0],
            json!({ "type": "content_block_stop", "index": 0 })
        );
        assert_eq!(
            finish[1]["usage"],
            json!({
                "input_tokens": 10,
                "output_tokens": 5,
                "cache_read_input_tokens": 3,
                "cache_creation_input_tokens": 2,
            })
        );
        assert_eq!(finish[2], json!({ "type": "message_stop" }));
        assert_eq!(
            s.usage.as_ref().expect("usage")["cache_read_input_tokens"],
            json!(3)
        );
    }

    #[test]
    fn nested_usage_details_are_used_when_the_top_level_cache_fields_are_absent() {
        let mut s = state();
        let out = kiro_to_claude_response(
            &json!({
                "choices": [{ "index": 0, "delta": {}, "finish_reason": "length" }],
                "usage": {
                    "prompt_tokens": 7,
                    "completion_tokens": 1,
                    "prompt_tokens_details": {
                        "cached_tokens": 4,
                        "cache_creation_tokens": 2
                    }
                }
            }),
            &mut s,
        );
        assert_eq!(out[1]["delta"]["stop_reason"], json!("max_tokens"));
        assert_eq!(
            out[1]["usage"],
            json!({
                "input_tokens": 7,
                "output_tokens": 1,
                "cache_read_input_tokens": 4,
                "cache_creation_input_tokens": 2,
            })
        );
    }

    #[test]
    fn string_chunks_accept_data_prefixes_and_ignore_done_or_garbage() {
        let mut s = state();
        assert!(kiro_to_claude_response(&json!("[DONE]"), &mut s).is_empty());
        assert!(kiro_to_claude_response(&json!("   "), &mut s).is_empty());
        assert!(kiro_to_claude_response(&json!("data: not-json"), &mut s).is_empty());
        // Nothing above touched the state, so the first real chunk still starts.
        assert!(s.message_id.is_none());

        let out = kiro_to_claude_response(
            &json!(
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"x\"},\"finish_reason\":null}]}"
            ),
            &mut s,
        );
        assert_eq!(out.len(), 3);
        // No id in the payload: `msg_${Date.now()}` with the pinned millis clock.
        assert_eq!(out[0]["message"]["id"], json!("msg_1700000000000"));
        assert_eq!(out[0]["message"]["model"], json!("kiro"));
        assert_eq!(out[2]["delta"]["text"], json!("x"));
    }

    #[test]
    fn finish_reasons_map_like_convert_finish_reason() {
        for (reason, expected) in [
            ("stop", "end_turn"),
            ("length", "max_tokens"),
            ("tool_calls", "tool_use"),
            ("weird", "end_turn"),
        ] {
            let mut s = state();
            let out = kiro_to_claude_response(&chunk(json!({}), json!(reason)), &mut s);
            let delta = out
                .iter()
                .find(|event| event["type"] == json!("message_delta"))
                .expect("message_delta");
            assert_eq!(
                delta["delta"]["stop_reason"],
                json!(expected),
                "reason {reason}"
            );
        }
    }

    #[test]
    fn repeated_tool_index_keeps_map_order_and_closes_the_latest_block() {
        let mut s = state();
        for (index, id, name) in [(0, "c1", "a"), (1, "c2", "b"), (0, "c3", "c")] {
            kiro_to_claude_response(
                &chunk(
                    json!({
                        "tool_calls": [{
                            "index": index,
                            "id": id,
                            "function": { "name": name, "arguments": "" }
                        }]
                    }),
                    Value::Null,
                ),
                &mut s,
            );
        }
        // Index 0 was re-opened as block 2, but its Map position stays first.
        let finish = kiro_to_claude_response(&chunk(json!({}), json!("tool_calls")), &mut s);
        let stops: Vec<i64> = finish
            .iter()
            .filter(|event| event["type"] == json!("content_block_stop"))
            .map(|event| event["index"].as_i64().unwrap_or(-1))
            .collect();
        assert_eq!(stops, vec![2, 1]);
    }

    #[test]
    fn null_top_level_cache_fields_fall_back_to_the_nested_details() {
        let mut s = state();
        let out = kiro_to_claude_response(
            &json!({
                "choices": [{ "index": 0, "delta": { "content": "x" }, "finish_reason": null }],
                "usage": {
                    "prompt_tokens": 9,
                    "completion_tokens": 1,
                    "cache_read_input_tokens": null,
                    "prompt_tokens_details": { "cached_tokens": 5 }
                }
            }),
            &mut s,
        );
        assert_eq!(out.len(), 3);
        let finish = kiro_to_claude_response(&chunk(json!({}), json!("stop")), &mut s);
        assert_eq!(
            finish[1]["usage"],
            json!({
                "input_tokens": 9,
                "output_tokens": 1,
                "cache_read_input_tokens": 5,
            })
        );
    }

    #[test]
    fn chunks_without_a_first_choice_emit_nothing() {
        let mut s = state();
        assert!(kiro_to_claude_response(&Value::Null, &mut s).is_empty());
        assert!(kiro_to_claude_response(&json!({}), &mut s).is_empty());
        assert!(kiro_to_claude_response(&json!({ "choices": [] }), &mut s).is_empty());
        assert!(kiro_to_claude_response(&json!({ "choices": [null] }), &mut s).is_empty());
        assert!(s.message_id.is_none());

        // A choice with no delta/finish still opens the message, like the JS.
        let bare = kiro_to_claude_response(&json!({ "choices": [{ "delta": {} }] }), &mut s);
        assert_eq!(bare.len(), 1);
        assert_eq!(bare[0]["type"], json!("message_start"));
    }
}
