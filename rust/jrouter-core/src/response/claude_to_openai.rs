//! Port of `open-sse/translator/response/claude-to-openai.js`.
//!
//! Claude streams a typed event per SSE frame (`message_start`,
//! `content_block_*`, `message_delta`, `message_stop`); each becomes zero or more
//! OpenAI `chat.completion.chunk` frames.

use super::{
    OPENAI_FINISH_STOP, OPENAI_FINISH_TOOL_CALLS, ResponseState, build_chunk, reasoning_delta,
    to_openai_finish, to_openai_usage,
};
use serde_json::{Map, Value, json};

fn number_or(value: Option<&Value>, fallback: i64) -> i64 {
    value.and_then(Value::as_i64).unwrap_or(fallback)
}

/// Claude `message_start`/`message_delta` usage is carried in Claude's own field
/// names, so the merged state uses them too and only the final chunk is
/// converted to the OpenAI shape.
fn merged_usage(
    input_tokens: i64,
    output_tokens: i64,
    cache_read: i64,
    cache_creation: i64,
) -> Value {
    let prompt = input_tokens + cache_read + cache_creation;
    let mut usage = Map::new();
    usage.insert("prompt_tokens".into(), json!(prompt));
    usage.insert("completion_tokens".into(), json!(output_tokens));
    usage.insert("total_tokens".into(), json!(prompt + output_tokens));
    usage.insert("input_tokens".into(), json!(input_tokens));
    usage.insert("output_tokens".into(), json!(output_tokens));
    if cache_read > 0 {
        usage.insert("cache_read_input_tokens".into(), json!(cache_read));
    }
    if cache_creation > 0 {
        usage.insert("cache_creation_input_tokens".into(), json!(cache_creation));
    }
    Value::Object(usage)
}

/// Claude SSE event → OpenAI chunks.
pub fn claude_to_openai_response(chunk: &Value, state: &mut ResponseState) -> Vec<Value> {
    if chunk.is_null() {
        return Vec::new();
    }
    let mut results: Vec<Value> = Vec::new();
    let Some(event) = chunk.get("type").and_then(Value::as_str) else {
        return Vec::new();
    };

    match event {
        "message_start" => {
            let message = chunk.get("message");
            state.message_id = Some(
                message
                    .and_then(|m| m.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("msg_{}", state.now())),
            );
            state.model = message
                .and_then(|m| m.get("model"))
                .and_then(Value::as_str)
                .map(str::to_string);
            state.tool_call_index = 0;

            // Cache tokens only appear here; `message_delta` carries the final
            // output count alone, so they are captured before it arrives.
            if let Some(start_usage) = message
                .and_then(|m| m.get("usage"))
                .filter(|u| u.is_object())
            {
                state.usage = Some(merged_usage(
                    number_or(start_usage.get("input_tokens"), 0),
                    0,
                    number_or(start_usage.get("cache_read_input_tokens"), 0),
                    number_or(start_usage.get("cache_creation_input_tokens"), 0),
                ));
            }

            results.push(build_chunk(state, json!({ "role": "assistant" }), None));
        }

        "content_block_start" => {
            let block = chunk.get("content_block");
            let block_type = block
                .and_then(|b| b.get("type"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if block_type == "server_tool_use" {
                // Built-in tool (web search): Claude answers it internally.
                state.server_tool_block_index = number_or(chunk.get("index"), -1);
            } else if block_type == "text" {
                state.text_block_started = true;
            } else if block_type == "tool_use" {
                let tool_call_index = state.tool_call_index;
                state.tool_call_index += 1;
                let raw_name = block
                    .and_then(|b| b.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let name = state.original_tool_name(raw_name);
                let tool_call = json!({
                    "index": tool_call_index,
                    "id": block.and_then(|b| b.get("id")).cloned().unwrap_or(Value::Null),
                    "type": "function",
                    "function": { "name": name, "arguments": "" },
                });
                let block_index = number_or(chunk.get("index"), 0);
                state.tool_calls.insert(block_index, tool_call.clone());
                results.push(build_chunk(state, json!({ "tool_calls": [tool_call] }), None));
            }
        }

        "content_block_delta" => {
            let block_index = number_or(chunk.get("index"), 0);
            if block_index == state.server_tool_block_index {
                return results;
            }
            let Some(delta) = chunk.get("delta") else {
                return results;
            };
            match delta.get("type").and_then(Value::as_str).unwrap_or_default() {
                "text_delta" => {
                    if let Some(text) = delta.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        results.push(build_chunk(state, json!({ "content": text }), None));
                    }
                }
                "thinking_delta" => {
                    if let Some(thinking) = delta.get("thinking").and_then(Value::as_str)
                        && !thinking.is_empty()
                    {
                        // Thinking travels only in reasoning_content; OpenAI clients
                        // would render literal think markers as text.
                        results.push(build_chunk(state, reasoning_delta(thinking), None));
                    }
                }
                "input_json_delta" => {
                    if let Some(partial) = delta.get("partial_json").and_then(Value::as_str)
                        && !partial.is_empty()
                    {
                        // Copy the bookkeeping out before borrowing the state again.
                        let updated = state.tool_calls.get_mut(&block_index).map(|tool_call| {
                            if let Some(args) = tool_call
                                .get_mut("function")
                                .and_then(|f| f.get_mut("arguments"))
                                && let Some(existing) = args.as_str()
                            {
                                *args = Value::String(format!("{existing}{partial}"));
                            }
                            (
                                tool_call.get("index").cloned().unwrap_or(Value::Null),
                                tool_call.get("id").cloned().unwrap_or(Value::Null),
                            )
                        });
                        if let Some((index, id)) = updated {
                            results.push(build_chunk(
                                state,
                                json!({
                                    "tool_calls": [{
                                        "index": index,
                                        "id": id,
                                        "function": { "arguments": partial },
                                    }]
                                }),
                                None,
                            ));
                        }
                    }
                }
                _ => {}
            }
        }

        "content_block_stop" => {
            if number_or(chunk.get("index"), 0) == state.server_tool_block_index {
                state.server_tool_block_index = -1;
            } else {
                state.text_block_started = false;
                state.thinking_block_started = false;
            }
        }

        "message_delta" => {
            if let Some(usage) = chunk.get("usage").filter(|u| u.is_object()) {
                let prev_input = state
                    .usage
                    .as_ref()
                    .and_then(|u| u.get("input_tokens"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let prev_cache_read = state
                    .usage
                    .as_ref()
                    .and_then(|u| u.get("cache_read_input_tokens"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let prev_cache_creation = state
                    .usage
                    .as_ref()
                    .and_then(|u| u.get("cache_creation_input_tokens"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);

                state.usage = Some(merged_usage(
                    number_or(usage.get("input_tokens"), prev_input),
                    number_or(usage.get("output_tokens"), 0),
                    number_or(usage.get("cache_read_input_tokens"), prev_cache_read),
                    number_or(
                        usage.get("cache_creation_input_tokens"),
                        prev_cache_creation,
                    ),
                ));
            }

            if let Some(stop_reason) = chunk
                .get("delta")
                .and_then(|d| d.get("stop_reason"))
                .and_then(Value::as_str)
            {
                let finish = to_openai_finish(stop_reason, "claude");
                // A refusal has no content blocks: surface Anthropic's own
                // explanation so the client sees why the turn is empty.
                if stop_reason == "refusal"
                    && let Some(explanation) = chunk
                        .get("delta")
                        .and_then(|d| d.get("stop_details"))
                        .and_then(|d| d.get("explanation"))
                        .and_then(Value::as_str)
                {
                    results.push(build_chunk(
                        state,
                        json!({ "content": explanation }),
                        None,
                    ));
                }
                let mut final_chunk = build_chunk(state, json!({}), Some(&finish));
                if let Some(usage) = state.usage.as_ref() {
                    final_chunk["usage"] = to_openai_usage(Some(usage), "claude")
                        .unwrap_or(Value::Null);
                }
                results.push(final_chunk);
                state.finish_reason = Some(finish);
                state.finish_reason_sent = true;
            }
        }

        "message_stop" if !state.finish_reason_sent => {
            let finish = state.finish_reason.clone().unwrap_or_else(|| {
                if state.tool_calls.is_empty() {
                    OPENAI_FINISH_STOP.to_string()
                } else {
                    OPENAI_FINISH_TOOL_CALLS.to_string()
                }
            });
            let mut final_chunk = build_chunk(state, json!({}), Some(&finish));
            if let Some(usage) = state.usage.as_ref() {
                let input = usage
                    .get("input_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let output = usage
                    .get("output_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                final_chunk["usage"] = json!({
                    "prompt_tokens": input,
                    "completion_tokens": output,
                    "total_tokens": input + output,
                });
            }
            results.push(final_chunk);
            state.finish_reason_sent = true;
        }

        _ => {}
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> ResponseState {
        ResponseState {
            now_secs: Some(1_700_000_000),
            server_tool_block_index: -1,
            ..Default::default()
        }
    }

    #[test]
    fn text_turn_produces_role_text_and_finish_with_usage() {
        let mut s = state();
        let start = claude_to_openai_response(
            &json!({
                "type": "message_start",
                "message": {
                    "id": "msg_1", "model": "claude-sonnet-4.5",
                    "usage": { "input_tokens": 10, "cache_read_input_tokens": 5 }
                }
            }),
            &mut s,
        );
        assert_eq!(start.len(), 1);
        assert_eq!(start[0]["choices"][0]["delta"]["role"], json!("assistant"));
        assert_eq!(start[0]["id"], json!("chatcmpl-msg_1"));

        let text = claude_to_openai_response(
            &json!({
                "type": "content_block_delta", "index": 0,
                "delta": { "type": "text_delta", "text": "hello" }
            }),
            &mut s,
        );
        assert_eq!(text[0]["choices"][0]["delta"]["content"], json!("hello"));

        let delta = claude_to_openai_response(
            &json!({
                "type": "message_delta",
                "delta": { "stop_reason": "end_turn" },
                "usage": { "output_tokens": 4 }
            }),
            &mut s,
        );
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[0]["choices"][0]["finish_reason"], json!("stop"));
        // prompt = 10 + 5 cache read; cache survives the output-only delta
        assert_eq!(delta[0]["usage"]["total_tokens"], json!(19));
        assert_eq!(delta[0]["usage"]["prompt_tokens"], json!(15));
        assert_eq!(delta[0]["usage"]["completion_tokens"], json!(4));
    }

    #[test]
    fn thinking_delta_goes_to_reasoning_content_only() {
        let mut s = state();
        let out = claude_to_openai_response(
            &json!({
                "type": "content_block_delta", "index": 1,
                "delta": { "type": "thinking_delta", "thinking": "hmm" }
            }),
            &mut s,
        );
        assert_eq!(out[0]["choices"][0]["delta"]["reasoning_content"], json!("hmm"));
        assert!(out[0]["choices"][0]["delta"].get("content").is_none());
    }

    #[test]
    fn tool_use_blocks_accumulate_arguments_across_deltas() {
        let mut s = state();
        let open = claude_to_openai_response(
            &json!({
                "type": "content_block_start", "index": 2,
                "content_block": { "type": "tool_use", "id": "toolu_1", "name": "read_file" }
            }),
            &mut s,
        );
        assert_eq!(open[0]["choices"][0]["delta"]["tool_calls"][0]["function"]["name"], json!("read_file"));
        assert_eq!(open[0]["choices"][0]["delta"]["tool_calls"][0]["index"], json!(0));

        for part in ["{\"path\"", ":\"a.js\"}"] {
            claude_to_openai_response(
                &json!({
                    "type": "content_block_delta", "index": 2,
                    "delta": { "type": "input_json_delta", "partial_json": part }
                }),
                &mut s,
            );
        }
        assert_eq!(
            s.tool_calls.get(&2).expect("stored")["function"]["arguments"],
            json!("{\"path\":\"a.js\"}")
        );

        let stop = claude_to_openai_response(
            &json!({ "type": "message_delta", "delta": { "stop_reason": "tool_use" } }),
            &mut s,
        );
        assert_eq!(stop.last().expect("finish")["choices"][0]["finish_reason"], json!("tool_calls"));
    }

    #[test]
    fn server_tool_blocks_are_skipped_entirely() {
        let mut s = state();
        let out = claude_to_openai_response(
            &json!({
                "type": "content_block_start", "index": 3,
                "content_block": { "type": "server_tool_use", "name": "web_search" }
            }),
            &mut s,
        );
        assert!(out.is_empty());
        let delta = claude_to_openai_response(
            &json!({
                "type": "content_block_delta", "index": 3,
                "delta": { "type": "text_delta", "text": "searching" }
            }),
            &mut s,
        );
        assert!(delta.is_empty());
        // Any other block still streams.
        let other = claude_to_openai_response(
            &json!({
                "type": "content_block_delta", "index": 4,
                "delta": { "type": "text_delta", "text": "ok" }
            }),
            &mut s,
        );
        assert_eq!(other[0]["choices"][0]["delta"]["content"], json!("ok"));
    }

    #[test]
    fn refusal_surfaces_the_explanation_and_content_filter() {
        let mut s = state();
        let out = claude_to_openai_response(
            &json!({
                "type": "message_delta",
                "delta": {
                    "stop_reason": "refusal",
                    "stop_details": { "explanation": "policy" }
                }
            }),
            &mut s,
        );
        assert_eq!(out[0]["choices"][0]["delta"]["content"], json!("policy"));
        assert_eq!(out[1]["choices"][0]["finish_reason"], json!("content_filter"));
    }

    #[test]
    fn message_stop_without_a_delta_still_finishes_once() {
        let mut s = state();
        claude_to_openai_response(
            &json!({ "type": "message_start", "message": { "id": "m", "model": "c" } }),
            &mut s,
        );
        let stop = claude_to_openai_response(&json!({ "type": "message_stop" }), &mut s);
        assert_eq!(stop.len(), 1);
        assert_eq!(stop[0]["choices"][0]["finish_reason"], json!("stop"));
        // A second stop is inert.
        assert!(claude_to_openai_response(&json!({ "type": "message_stop" }), &mut s).is_empty());
    }
}
