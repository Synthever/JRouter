//! Port of `open-sse/translator/response/openai-to-claude.js`.
//!
//! One OpenAI `chat.completion.chunk` becomes zero or more Claude SSE frames:
//! `message_start` on the first chunk, `content_block_start`/`content_block_delta`
//! for thinking, text and tool_use blocks, then `content_block_stop` +
//! `message_delta` + `message_stop` once the upstream reports a `finish_reason`.
//!
//! The JS keeps a handful of fields on its ad-hoc state object that have no
//! shared meaning in Rust (`nextBlockIndex`, `thinkingBlockIndex`,
//! `textBlockIndex`, `textBlockClosed`, `toolArgBuffers`); those live in
//! `state.scratch` under the `openai_to_claude:` prefix. Everything else maps
//! onto `ResponseState` (`messageStartSent` is the scratch flag, `messageId` and
//! `model` are the shared fields, `toolCalls` is `state.tool_calls`).
//!
//! Tool arguments are buffered and only JSON-sanitized when flushed at finish
//! time, so one tool block yields exactly one `input_json_delta`.
//!
//! `msg_${Date.now()}` ids use millisecond precision, hence `state.now_ms()`
//! rather than the second-resolution clock `created` uses.

use super::ResponseState;
use crate::concerns::json::js_truthy;
use serde_json::{Map, Value, json};

/// Flipped to `true` once the port matches the JS translator.
pub const IMPLEMENTED: bool = true;

/// Legacy `proxy_` prefix older request translators emit on tool names. Stripped
/// defensively on the way out, independent of what the request side does.
const CLAUDE_OAUTH_TOOL_PREFIX: &str = "proxy_";
/// `MODEL_FALLBACK` from `open-sse/translator/schema/defaults.js`.
const MODEL_FALLBACK: &str = "unknown";

const SK_MESSAGE_START_SENT: &str = "openai_to_claude:message_start_sent";
const SK_NEXT_BLOCK_INDEX: &str = "openai_to_claude:next_block_index";
const SK_THINKING_BLOCK_INDEX: &str = "openai_to_claude:thinking_block_index";
const SK_TEXT_BLOCK_INDEX: &str = "openai_to_claude:text_block_index";
const SK_TEXT_BLOCK_CLOSED: &str = "openai_to_claude:text_block_closed";
const SK_TOOL_ARG_BUFFERS: &str = "openai_to_claude:tool_arg_buffers";

/// Claude `stop_reason` for an OpenAI `finish_reason` (`fromOpenAIFinish(reason, "claude")`).
fn convert_finish_reason(reason: &str) -> &'static str {
    match reason {
        "stop" => "end_turn",
        "length" => "max_tokens",
        "tool_calls" => "tool_use",
        "content_filter" => "refusal",
        _ => "end_turn",
    }
}

fn scratch_i64(state: &ResponseState, key: &str) -> i64 {
    state.scratch.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn scratch_flag(state: &ResponseState, key: &str) -> bool {
    state.scratch.get(key).is_some_and(js_truthy)
}

fn set_scratch(state: &mut ResponseState, key: &str, value: Value) {
    state.scratch.insert(key.to_string(), value);
}

/// `state.nextBlockIndex++`: hand out the current index, then advance.
fn take_next_block_index(state: &mut ResponseState) -> i64 {
    let index = scratch_i64(state, SK_NEXT_BLOCK_INDEX);
    set_scratch(state, SK_NEXT_BLOCK_INDEX, json!(index + 1));
    index
}

/// `stopThinkingBlock(state, results)`.
fn stop_thinking_block(state: &mut ResponseState, results: &mut Vec<Value>) {
    if !state.thinking_block_started {
        return;
    }
    results.push(json!({
        "type": "content_block_stop",
        "index": scratch_i64(state, SK_THINKING_BLOCK_INDEX),
    }));
    state.thinking_block_started = false;
}

/// `stopTextBlock(state, results)`.
fn stop_text_block(state: &mut ResponseState, results: &mut Vec<Value>) {
    if !state.text_block_started || scratch_flag(state, SK_TEXT_BLOCK_CLOSED) {
        return;
    }
    set_scratch(state, SK_TEXT_BLOCK_CLOSED, json!(true));
    results.push(json!({
        "type": "content_block_stop",
        "index": scratch_i64(state, SK_TEXT_BLOCK_INDEX),
    }));
    state.text_block_started = false;
}

/// `extractReasoningText(delta)`: concatenated reasoning text across vendor
/// shapes (`reasoning_content`, `reasoning`, `reasoning_details[]`), "" if none.
fn extract_reasoning_text(delta: Option<&Value>) -> String {
    let Some(delta) = delta.filter(|delta| delta.is_object()) else {
        return String::new();
    };

    for key in ["reasoning_content", "reasoning"] {
        if let Some(text) = delta
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            return text.to_string();
        }
    }

    let Some(Value::Array(details)) = delta.get("reasoning_details") else {
        return String::new();
    };
    details.iter().map(reasoning_detail_text).collect()
}

fn reasoning_detail_text(detail: &Value) -> String {
    if let Some(text) = detail.as_str() {
        return text.to_string();
    }
    for key in ["text", "content"] {
        if let Some(text) = detail
            .get(key)
            .filter(|value| js_truthy(value))
            .and_then(Value::as_str)
        {
            return text.to_string();
        }
    }
    String::new()
}

/// `state.toolArgBuffers` — raw (unsanitized) argument text per tool-call index.
fn buffer_tool_args(state: &mut ResponseState, index: i64, arguments: &str) {
    let buffers = state
        .scratch
        .entry(SK_TOOL_ARG_BUFFERS.to_string())
        .or_insert_with(|| json!({}));
    if let Some(map) = buffers.as_object_mut() {
        let key = index.to_string();
        let combined = format!(
            "{}{arguments}",
            map.get(&key).and_then(Value::as_str).unwrap_or("")
        );
        map.insert(key, Value::String(combined));
    }
}

fn tool_arg_buffer(state: &ResponseState, index: i64) -> Option<&str> {
    let key = index.to_string();
    state.scratch.get(SK_TOOL_ARG_BUFFERS)?.get(key)?.as_str()
}

/// `sanitizeToolArgs(toolName, argsJson)`: re-serialize the parsed arguments,
/// fixing `Read` params from non-Anthropic models. Invalid JSON is passed through
/// untouched, exactly like the JS `catch`.
fn sanitize_tool_args(tool_name: &str, args_json: &str) -> String {
    let Ok(mut args) = serde_json::from_str::<Value>(args_json) else {
        return args_json.to_string();
    };

    let name = tool_name
        .strip_prefix(CLAUDE_OAUTH_TOOL_PREFIX)
        .unwrap_or(tool_name);
    if name == "Read" {
        // `sanitizeReadArgs` does property access and `"pages" in args`; the JS
        // throws on a non-object payload and the catch returns the raw text.
        let Some(map) = args.as_object_mut() else {
            return args_json.to_string();
        };
        sanitize_read_args(map);
    }

    serde_json::to_string(&args).unwrap_or_else(|_| args_json.to_string())
}

fn sanitize_read_args(args: &mut Map<String, Value>) {
    for key in ["limit", "offset"] {
        let Some(raw) = args.get(key).and_then(Value::as_str).map(str::to_string) else {
            continue;
        };
        let numeric_string = if key == "offset" {
            is_signed_digits(&raw)
        } else {
            is_digits(&raw)
        };
        if numeric_string && let Ok(number) = raw.parse::<f64>() {
            args.insert(key.to_string(), json_number(number));
        }
    }

    if let Some(limit) = args.get("limit").and_then(Value::as_f64) {
        if limit > 2000.0 {
            args.insert("limit".to_string(), json!(2000));
        } else if limit < 1.0 {
            args.remove("limit");
        }
    }
    if let Some(offset) = args.get("offset").and_then(Value::as_f64)
        && offset < 0.0
    {
        args.insert("offset".to_string(), json!(0));
    }

    if args.contains_key("pages") && !is_valid_pdf_pages_arg(args) {
        args.remove("pages");
    }
}

fn is_valid_pdf_pages_arg(args: &Map<String, Value>) -> bool {
    let file_path = args.get("file_path").and_then(Value::as_str);
    let pages = args.get("pages").and_then(Value::as_str);
    match (file_path, pages) {
        (Some(file_path), Some(pages)) => {
            file_path.to_lowercase().ends_with(".pdf") && is_pdf_pages(pages)
        }
        _ => false,
    }
}

/// `/^\d+(?:-\d+)?$/`
fn is_pdf_pages(pages: &str) -> bool {
    let mut parts = pages.split('-');
    let first = parts.next().is_some_and(is_digits);
    let second = parts.next();
    first && second.is_none_or(is_digits) && parts.next().is_none()
}

/// `/^\d+$/`
fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// `/^-?\d+$/`
fn is_signed_digits(text: &str) -> bool {
    is_digits(text.strip_prefix('-').unwrap_or(text))
}

/// `Number(s)` for a digits-only string, kept as an integer while that is exact.
fn json_number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// `if (typeof x === "number") x : 0`
fn number_or_zero(value: Option<&Value>) -> i64 {
    value.and_then(Value::as_i64).unwrap_or(0)
}

/// Track `chunk.usage` (OpenAI shape) into the Claude usage carried by
/// `message_delta`. Cache tokens are carved out of `prompt_tokens`.
fn track_usage(chunk: &Value, state: &mut ResponseState) {
    let Some(usage) = chunk
        .get("usage")
        .filter(|usage| usage.is_object() || usage.is_array())
    else {
        return;
    };

    let prompt_tokens = number_or_zero(usage.get("prompt_tokens"));
    let output_tokens = number_or_zero(usage.get("completion_tokens"));
    let details = usage.get("prompt_tokens_details");
    let cache_read = number_or_zero(details.and_then(|details| details.get("cached_tokens")));
    let cache_creation =
        number_or_zero(details.and_then(|details| details.get("cache_creation_tokens")));

    // OpenAI's prompt_tokens includes every prompt-side token.
    let input_tokens = prompt_tokens
        .saturating_sub(cache_read)
        .saturating_sub(cache_creation);

    let mut tracked = Map::new();
    tracked.insert("input_tokens".to_string(), json!(input_tokens));
    tracked.insert("output_tokens".to_string(), json!(output_tokens));
    if cache_read > 0 {
        tracked.insert("cache_read_input_tokens".to_string(), json!(cache_read));
    }
    if cache_creation > 0 {
        tracked.insert(
            "cache_creation_input_tokens".to_string(),
            json!(cache_creation),
        );
    }
    state.usage = Some(Value::Object(tracked));
}

/// The `message_start` frame, emitted once per stream (first chunk wins).
fn start_message(chunk: &Value, state: &mut ResponseState) -> Value {
    set_scratch(state, SK_MESSAGE_START_SENT, json!(true));

    let mut message_id = chunk
        .get("id")
        .and_then(Value::as_str)
        .map(|id| id.replacen("chatcmpl-", "", 1))
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| format!("msg_{}", state.now_ms()));

    // `"chat"` is what some OpenAI-compatible proxies return verbatim; short ids
    // are not unique enough for Claude clients that dedupe by message id.
    if message_id == "chat" || message_id.encode_utf16().count() < 8 {
        let extension = chunk.get("extend_fields");
        message_id = ["requestId", "traceId"]
            .iter()
            .find_map(|key| {
                extension
                    .and_then(|extension| extension.get(key))
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
            })
            .map(str::to_string)
            .unwrap_or_else(|| format!("msg_{}", state.now_ms()));
    }

    let model = chunk
        .get("model")
        .and_then(Value::as_str)
        .filter(|model| !model.is_empty())
        .unwrap_or(MODEL_FALLBACK);

    state.message_id = Some(message_id.clone());
    state.model = Some(model.to_string());
    set_scratch(state, SK_NEXT_BLOCK_INDEX, json!(0));

    json!({
        "type": "message_start",
        "message": {
            "id": message_id,
            "type": "message",
            "role": "assistant",
            "model": model,
            "content": [],
            "stop_reason": null,
            "stop_sequence": null,
            "usage": { "input_tokens": 0, "output_tokens": 0 }
        }
    })
}

/// One entry of `delta.tool_calls`: open the block once per index, then buffer
/// its arguments (GLM/fireworks repeat `id` on every argument chunk).
fn handle_tool_call(call: &Value, state: &mut ResponseState, results: &mut Vec<Value>) {
    let index = call.get("index").and_then(Value::as_i64).unwrap_or(0);
    let function = call.get("function");
    let name = function
        .and_then(|function| function.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");

    if let Some(id) = call.get("id").filter(|id| js_truthy(id))
        && !state.tool_calls.contains_key(&index)
    {
        stop_thinking_block(state, results);
        stop_text_block(state, results);

        let block_index = take_next_block_index(state);
        state.tool_calls.insert(
            index,
            json!({ "id": id.clone(), "name": name, "blockIndex": block_index }),
        );

        let tool_name = name.strip_prefix(CLAUDE_OAUTH_TOOL_PREFIX).unwrap_or(name);
        results.push(json!({
            "type": "content_block_start",
            "index": block_index,
            "content_block": {
                "type": "tool_use",
                "id": id,
                "name": tool_name,
                "input": {}
            }
        }));
    }

    if let Some(arguments) = function
        .and_then(|function| function.get("arguments"))
        .and_then(Value::as_str)
        .filter(|arguments| !arguments.is_empty())
        && state.tool_calls.contains_key(&index)
    {
        buffer_tool_args(state, index, arguments);
    }
}

/// Flush tool blocks (buffered args + stop), then `message_delta` / `message_stop`.
fn finish(choice: &Value, state: &mut ResponseState, results: &mut Vec<Value>) {
    stop_thinking_block(state, results);
    stop_text_block(state, results);

    // `Map` iteration order in the JS is insertion order; block indexes are
    // handed out monotonically, so sorting by them reproduces it.
    let mut tool_blocks: Vec<(i64, i64)> = state
        .tool_calls
        .iter()
        .filter_map(|(index, info)| {
            info.get("blockIndex")
                .and_then(Value::as_i64)
                .map(|block_index| (*index, block_index))
        })
        .collect();
    tool_blocks.sort_by_key(|(_, block_index)| *block_index);

    for (index, block_index) in tool_blocks {
        let buffered = tool_arg_buffer(state, index).map(str::to_string);
        let name = state
            .tool_calls
            .get(&index)
            .and_then(|info| info.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        if let Some(buffered) = buffered.filter(|buffered| !buffered.is_empty()) {
            results.push(json!({
                "type": "content_block_delta",
                "index": block_index,
                "delta": {
                    "type": "input_json_delta",
                    "partial_json": sanitize_tool_args(&name, &buffered)
                }
            }));
        }
        results.push(json!({
            "type": "content_block_stop",
            "index": block_index
        }));
    }

    // `convertFinishReason` maps anything it does not recognise to `end_turn`,
    // so a non-string truthy `finish_reason` still closes the message.
    let finish_reason = choice
        .get("finish_reason")
        .and_then(Value::as_str)
        .unwrap_or_default();

    // Marked for the stream layer that injects/estimates usage later.
    state.finish_reason = (!finish_reason.is_empty()).then(|| finish_reason.to_string());

    let usage = state
        .usage
        .clone()
        .unwrap_or_else(|| json!({ "input_tokens": 0, "output_tokens": 0 }));
    results.push(json!({
        "type": "message_delta",
        "delta": { "stop_reason": convert_finish_reason(finish_reason) },
        "usage": usage
    }));
    results.push(json!({ "type": "message_stop" }));
}

/// OpenAI `chat.completion.chunk` → Claude SSE frames.
pub fn openai_to_claude_response(chunk: &Value, state: &mut ResponseState) -> Vec<Value> {
    let Some(choice) = chunk
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .filter(|choice| js_truthy(choice))
    else {
        return Vec::new();
    };

    let mut results: Vec<Value> = Vec::new();
    let delta = choice.get("delta");

    track_usage(chunk, state);

    // First chunk - ALWAYS send message_start first.
    if !scratch_flag(state, SK_MESSAGE_START_SENT) {
        results.push(start_message(chunk, state));
    }

    // Reasoning (thinking) across vendor shapes - GLM/DeepSeek/Qwen/MiniMax/etc.
    let reasoning = extract_reasoning_text(delta);
    if !reasoning.is_empty() {
        stop_text_block(state, &mut results);

        if !state.thinking_block_started {
            let index = take_next_block_index(state);
            set_scratch(state, SK_THINKING_BLOCK_INDEX, json!(index));
            state.thinking_block_started = true;
            results.push(json!({
                "type": "content_block_start",
                "index": index,
                "content_block": { "type": "thinking", "thinking": "" }
            }));
        }

        results.push(json!({
            "type": "content_block_delta",
            "index": scratch_i64(state, SK_THINKING_BLOCK_INDEX),
            "delta": { "type": "thinking_delta", "thinking": reasoning }
        }));
    }

    // Regular content.
    if let Some(content) = delta
        .and_then(|delta| delta.get("content"))
        .and_then(Value::as_str)
        .filter(|content| !content.is_empty())
    {
        stop_thinking_block(state, &mut results);

        if !state.text_block_started {
            let index = take_next_block_index(state);
            set_scratch(state, SK_TEXT_BLOCK_INDEX, json!(index));
            set_scratch(state, SK_TEXT_BLOCK_CLOSED, json!(false));
            state.text_block_started = true;
            results.push(json!({
                "type": "content_block_start",
                "index": index,
                "content_block": { "type": "text", "text": "" }
            }));
        }

        results.push(json!({
            "type": "content_block_delta",
            "index": scratch_i64(state, SK_TEXT_BLOCK_INDEX),
            "delta": { "type": "text_delta", "text": content }
        }));
    }

    // Tool calls.
    if let Some(tool_calls) = delta
        .and_then(|delta| delta.get("tool_calls"))
        .and_then(Value::as_array)
    {
        for call in tool_calls {
            handle_tool_call(call, state, &mut results);
        }
    }

    // Finish.
    if choice.get("finish_reason").is_some_and(js_truthy) {
        finish(choice, state, &mut results);
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Same instant the JS parity fixture pins (`1700000000000` ms), so ids built
    /// from `Date.now()` line up with the recording.
    const NOW_MS: i64 = 1_700_000_000_000;
    const NOW: i64 = NOW_MS / 1000;

    fn new_state() -> ResponseState {
        ResponseState {
            now_secs: Some(NOW),
            now_ms: Some(NOW_MS),
            ..Default::default()
        }
    }

    #[test]
    fn message_start_strips_the_chatcmpl_prefix_and_seeds_an_empty_message() {
        let mut state = new_state();
        let out = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "gpt-4o",
                "choices": [{ "delta": {} }]
            }),
            &mut state,
        );

        assert_eq!(
            out,
            vec![json!({
                "type": "message_start",
                "message": {
                    "id": "abcdefgh",
                    "type": "message",
                    "role": "assistant",
                    "model": "gpt-4o",
                    "content": [],
                    "stop_reason": null,
                    "stop_sequence": null,
                    "usage": { "input_tokens": 0, "output_tokens": 0 }
                }
            })]
        );
        assert_eq!(state.message_id.as_deref(), Some("abcdefgh"));
        assert_eq!(state.model.as_deref(), Some("gpt-4o"));
    }

    #[test]
    fn message_start_falls_back_for_short_ids_and_missing_models() {
        // "chat" is what some proxies return verbatim: requestId wins.
        let mut state = new_state();
        let out = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-chat",
                "extend_fields": { "requestId": "req_123456789" },
                "choices": [{ "delta": {} }]
            }),
            &mut state,
        );
        assert_eq!(out[0]["message"]["id"], json!("req_123456789"));
        assert_eq!(out[0]["message"]["model"], json!("unknown"));

        // Too short and no extend_fields: timestamp fallback, once per stream.
        let mut state = new_state();
        let out = openai_to_claude_response(
            &json!({ "id": "chatcmpl-short", "choices": [{ "delta": {} }] }),
            &mut state,
        );
        assert_eq!(out[0]["message"]["id"], json!(format!("msg_{NOW_MS}")));

        let second = openai_to_claude_response(
            &json!({ "id": "chatcmpl-short", "choices": [{ "delta": { "content": "hi" } }] }),
            &mut state,
        );
        assert_eq!(second[0]["type"], json!("content_block_start"));
    }

    #[test]
    fn text_turn_streams_start_delta_stop_and_finish() {
        let mut state = new_state();
        let first = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": { "content": "hello" } }]
            }),
            &mut state,
        );
        assert_eq!(first.len(), 3);
        assert_eq!(
            first[1],
            json!({
                "type": "content_block_start",
                "index": 0,
                "content_block": { "type": "text", "text": "" }
            })
        );
        assert_eq!(
            first[2],
            json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "text_delta", "text": "hello" }
            })
        );

        // The block stays open across chunks: only a delta is emitted.
        let second = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": { "content": " world" } }]
            }),
            &mut state,
        );
        assert_eq!(
            second,
            vec![json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "text_delta", "text": " world" }
            })]
        );

        let finish = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": {}, "finish_reason": "stop" }]
            }),
            &mut state,
        );
        assert_eq!(
            finish,
            vec![
                json!({ "type": "content_block_stop", "index": 0 }),
                json!({
                    "type": "message_delta",
                    "delta": { "stop_reason": "end_turn" },
                    "usage": { "input_tokens": 0, "output_tokens": 0 }
                }),
                json!({ "type": "message_stop" }),
            ]
        );
        assert_eq!(state.finish_reason.as_deref(), Some("stop"));
    }

    #[test]
    fn thinking_deltas_open_a_thinking_block_that_text_then_closes() {
        let mut state = new_state();
        let first = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": { "reasoning_content": "think" } }]
            }),
            &mut state,
        );
        assert_eq!(first.len(), 3);
        assert_eq!(
            first[1],
            json!({
                "type": "content_block_start",
                "index": 0,
                "content_block": { "type": "thinking", "thinking": "" }
            })
        );
        assert_eq!(
            first[2],
            json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "thinking_delta", "thinking": "think" }
            })
        );

        // Another reasoning chunk reuses the open block.
        let more = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": { "reasoning": "ing" } }]
            }),
            &mut state,
        );
        assert_eq!(
            more,
            vec![json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "thinking_delta", "thinking": "ing" }
            })]
        );

        // Text closes thinking and opens block 1.
        let text = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": { "content": "answer" } }]
            }),
            &mut state,
        );
        assert_eq!(
            text,
            vec![
                json!({ "type": "content_block_stop", "index": 0 }),
                json!({
                    "type": "content_block_start",
                    "index": 1,
                    "content_block": { "type": "text", "text": "" }
                }),
                json!({
                    "type": "content_block_delta",
                    "index": 1,
                    "delta": { "type": "text_delta", "text": "answer" }
                }),
            ]
        );
    }

    #[test]
    fn reasoning_details_arrays_are_concatenated_into_one_thinking_delta() {
        let mut state = new_state();
        let out = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{
                    "delta": { "reasoning_details": [{ "text": "a" }, { "content": "b" }, "c"] }
                }]
            }),
            &mut state,
        );
        assert_eq!(
            out[2],
            json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "thinking_delta", "thinking": "abc" }
            })
        );
    }

    #[test]
    fn tool_arguments_are_buffered_and_flushed_as_one_input_json_delta() {
        let mut state = new_state();
        let open = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{
                    "delta": { "tool_calls": [
                        { "index": 0, "id": "toolu_1", "function": { "name": "proxy_Read" } }
                    ] }
                }]
            }),
            &mut state,
        );
        assert_eq!(open.len(), 2);
        assert_eq!(
            open[1],
            json!({
                "type": "content_block_start",
                "index": 0,
                "content_block": { "type": "tool_use", "id": "toolu_1", "name": "Read", "input": {} }
            })
        );

        // GLM/fireworks repeat id + null-name on every argument chunk: the block
        // must not open twice, and argument fragments accumulate.
        let fragments = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{
                    "delta": { "tool_calls": [
                        { "index": 0, "id": "toolu_1", "function": { "name": null, "arguments": "{\"file_path\":" } },
                        { "index": 0, "function": { "arguments": "\"/tmp/a.pdf\",\"pages\":\"1-3\"}" } }
                    ] }
                }]
            }),
            &mut state,
        );
        assert!(fragments.is_empty());

        let finish = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": {}, "finish_reason": "tool_calls" }]
            }),
            &mut state,
        );
        assert_eq!(finish.len(), 4);
        assert_eq!(
            finish[0],
            json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "input_json_delta", "partial_json": "{\"file_path\":\"/tmp/a.pdf\",\"pages\":\"1-3\"}" }
            })
        );
        assert_eq!(
            finish[1],
            json!({ "type": "content_block_stop", "index": 0 })
        );
        assert_eq!(
            finish[2],
            json!({
                "type": "message_delta",
                "delta": { "stop_reason": "tool_use" },
                "usage": { "input_tokens": 0, "output_tokens": 0 }
            })
        );
        assert_eq!(finish[3], json!({ "type": "message_stop" }));
    }

    #[test]
    fn read_tool_arguments_are_sanitized_when_flushed() {
        // Mirrors tests/unit/openai-to-claude-response-tools.test.js (1/2).
        let mut state = new_state();
        openai_to_claude_response(
            &json!({
                "id": "chatcmpl-test-read",
                "model": "test-model",
                "choices": [{
                    "delta": { "tool_calls": [
                        { "index": 0, "id": "toolu_read", "function": { "name": "Read" } }
                    ] }
                }]
            }),
            &mut state,
        );
        let finish = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-test-read",
                "model": "test-model",
                "choices": [{
                    "delta": { "tool_calls": [{
                        "index": 0,
                        "function": { "arguments": "{\"file_path\":\"F:/repo/file.js\",\"offset\":-5,\"limit\":999999999,\"pages\":\"\"}" }
                    }] },
                    "finish_reason": "tool_calls"
                }]
            }),
            &mut state,
        );
        let partial = finish[0]["delta"]["partial_json"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(partial).unwrap(),
            json!({ "file_path": "F:/repo/file.js", "offset": 0, "limit": 2000 })
        );

        // Mirrors tests/unit/openai-to-claude-response-tools.test.js (2/2):
        // valid PDF pages survive, string-typed bounds become numbers.
        let mut state = new_state();
        openai_to_claude_response(
            &json!({
                "id": "chatcmpl-test-pdf",
                "model": "test-model",
                "choices": [{
                    "delta": { "tool_calls": [
                        { "index": 0, "id": "toolu_pdf", "function": { "name": "proxy_Read" } }
                    ] }
                }]
            }),
            &mut state,
        );
        let finish = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-test-pdf",
                "model": "test-model",
                "choices": [{
                    "delta": { "tool_calls": [{
                        "index": 0,
                        "function": { "arguments": "{\"file_path\":\"F:/repo/doc.pdf\",\"pages\":\"1-3\",\"limit\":\"100\",\"offset\":\"0\"}" }
                    }] },
                    "finish_reason": "tool_calls"
                }]
            }),
            &mut state,
        );
        let partial = finish[0]["delta"]["partial_json"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(partial).unwrap(),
            json!({ "file_path": "F:/repo/doc.pdf", "pages": "1-3", "limit": 100, "offset": 0 })
        );

        // Non-JSON arguments pass through byte for byte.
        let mut state = new_state();
        openai_to_claude_response(
            &json!({
                "id": "chatcmpl-test-raw",
                "model": "test-model",
                "choices": [{
                    "delta": { "tool_calls": [
                        { "index": 0, "id": "toolu_raw", "function": { "name": "Read" } }
                    ] }
                }]
            }),
            &mut state,
        );
        let finish = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-test-raw",
                "model": "test-model",
                "choices": [{
                    "delta": { "tool_calls": [{
                        "index": 0,
                        "function": { "arguments": "{not json" }
                    }] },
                    "finish_reason": "tool_calls"
                }]
            }),
            &mut state,
        );
        assert_eq!(finish[0]["delta"]["partial_json"], json!("{not json"));
    }

    #[test]
    fn tool_without_arguments_closes_without_an_input_delta() {
        let mut state = new_state();
        openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{
                    "delta": { "tool_calls": [
                        { "index": 0, "id": "toolu_1", "function": { "name": "Glob" } }
                    ] }
                }]
            }),
            &mut state,
        );
        let finish = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": {}, "finish_reason": "tool_calls" }]
            }),
            &mut state,
        );
        assert_eq!(
            finish,
            vec![
                json!({ "type": "content_block_stop", "index": 0 }),
                json!({
                    "type": "message_delta",
                    "delta": { "stop_reason": "tool_use" },
                    "usage": { "input_tokens": 0, "output_tokens": 0 }
                }),
                json!({ "type": "message_stop" }),
            ]
        );
    }

    #[test]
    fn multiple_tool_blocks_close_in_the_order_they_opened() {
        let mut state = new_state();
        let open = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{
                    "delta": { "tool_calls": [
                        { "index": 0, "id": "toolu_0", "function": { "name": "Read", "arguments": "{}" } },
                        { "index": 1, "id": "toolu_1", "function": { "name": "Glob", "arguments": "{}" } }
                    ] }
                }]
            }),
            &mut state,
        );
        assert_eq!(open.len(), 3);
        assert_eq!(open[1]["index"], json!(0));
        assert_eq!(open[2]["index"], json!(1));

        let finish = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": {}, "finish_reason": "tool_calls" }]
            }),
            &mut state,
        );
        assert_eq!(finish[0]["index"], json!(0));
        assert_eq!(finish[1]["index"], json!(0));
        assert_eq!(finish[2]["index"], json!(1));
        assert_eq!(finish[3]["index"], json!(1));
    }

    #[test]
    fn usage_carves_cached_tokens_out_of_input_tokens() {
        let mut state = new_state();
        let first = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": {} }],
                "usage": {
                    "prompt_tokens": 100,
                    "completion_tokens": 20,
                    "prompt_tokens_details": { "cached_tokens": 30, "cache_creation_tokens": 10 }
                }
            }),
            &mut state,
        );
        assert_eq!(first.len(), 1);
        assert_eq!(
            state.usage,
            Some(json!({
                "input_tokens": 60,
                "output_tokens": 20,
                "cache_read_input_tokens": 30,
                "cache_creation_input_tokens": 10
            }))
        );

        let finish = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": {}, "finish_reason": "length" }]
            }),
            &mut state,
        );
        assert_eq!(
            finish[0],
            json!({
                "type": "message_delta",
                "delta": { "stop_reason": "max_tokens" },
                "usage": {
                    "input_tokens": 60,
                    "output_tokens": 20,
                    "cache_read_input_tokens": 30,
                    "cache_creation_input_tokens": 10
                }
            })
        );
        assert_eq!(finish[1], json!({ "type": "message_stop" }));

        // No cache keys on a later usage chunk: they are dropped, like the JS.
        openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": {} }],
                "usage": { "prompt_tokens": 5, "completion_tokens": 1 }
            }),
            &mut state,
        );
        assert_eq!(
            state.usage,
            Some(json!({ "input_tokens": 5, "output_tokens": 1 }))
        );
    }

    #[test]
    fn chunks_without_a_choice_produce_no_events() {
        let mut state = new_state();
        assert!(openai_to_claude_response(&Value::Null, &mut state).is_empty());
        assert!(openai_to_claude_response(&json!({ "choices": [] }), &mut state).is_empty());
        assert!(openai_to_claude_response(&json!({ "choices": [null] }), &mut state).is_empty());
        assert!(!state.scratch.contains_key(SK_MESSAGE_START_SENT));

        // A choice with nothing in it still gets message_start (JS behaviour).
        let out = openai_to_claude_response(&json!({ "choices": [{}] }), &mut state);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["type"], json!("message_start"));
    }

    #[test]
    fn text_block_is_closed_before_the_first_tool_block_opens() {
        let mut state = new_state();
        openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": { "content": "let me look" } }]
            }),
            &mut state,
        );

        let tool = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{
                    "delta": { "tool_calls": [
                        { "index": 0, "id": "toolu_1", "function": { "name": "Read", "arguments": "{}" } }
                    ] }
                }]
            }),
            &mut state,
        );
        assert_eq!(
            tool,
            vec![
                json!({ "type": "content_block_stop", "index": 0 }),
                json!({
                    "type": "content_block_start",
                    "index": 1,
                    "content_block": { "type": "tool_use", "id": "toolu_1", "name": "Read", "input": {} }
                }),
            ]
        );
    }

    #[test]
    fn repeated_finish_reasons_re_emit_like_the_js() {
        // No `finished` guard in the JS translator: a second chunk carrying a
        // finish_reason emits another message_delta + message_stop.
        let mut state = new_state();
        let finish = json!({
            "id": "chatcmpl-abcdefgh",
            "model": "m",
            "choices": [{ "delta": {}, "finish_reason": "stop" }]
        });

        let first = openai_to_claude_response(&finish, &mut state);
        assert_eq!(first.len(), 3);
        assert_eq!(first[0]["type"], json!("message_start"));

        let second = openai_to_claude_response(&finish, &mut state);
        assert_eq!(
            second,
            vec![
                json!({
                    "type": "message_delta",
                    "delta": { "stop_reason": "end_turn" },
                    "usage": { "input_tokens": 0, "output_tokens": 0 }
                }),
                json!({ "type": "message_stop" }),
            ]
        );
    }

    #[test]
    fn finish_reason_table_matches_the_js_finish_concern() {
        assert_eq!(convert_finish_reason("stop"), "end_turn");
        assert_eq!(convert_finish_reason("length"), "max_tokens");
        assert_eq!(convert_finish_reason("tool_calls"), "tool_use");
        assert_eq!(convert_finish_reason("content_filter"), "refusal");
        assert_eq!(convert_finish_reason("weird"), "end_turn");

        let mut state = new_state();
        let out = openai_to_claude_response(
            &json!({
                "id": "chatcmpl-abcdefgh",
                "model": "m",
                "choices": [{ "delta": {}, "finish_reason": "content_filter" }]
            }),
            &mut state,
        );
        assert_eq!(out[0]["type"], json!("message_start"));
        assert_eq!(out[1]["delta"]["stop_reason"], json!("refusal"));
    }
}
