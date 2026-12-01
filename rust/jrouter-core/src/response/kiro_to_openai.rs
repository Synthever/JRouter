//! Port of `open-sse/translator/response/kiro-to-openai.js`.
//!
//! Kiro streams raw AWS-EventStream events (`assistantResponseEvent`,
//! `reasoningContentEvent`, `toolUseEvent`, `usageEvent`, `messageStopEvent`) or
//! SSE text frames wrapping them. `KiroExecutor.transformEventStreamToSSE` has
//! already turned most turns into OpenAI `chat.completion.chunk` objects, so the
//! first branch is a pass-through that only restores the client's tool names.

use super::{ROLE_ASSISTANT, ResponseState, build_chunk_raw, to_openai_finish, to_openai_usage};
use serde_json::{Map, Value, json};

/// Flipped to `true` once the port matches the JS translator.
pub const IMPLEMENTED: bool = true;

const CREATED_KEY: &str = "kiro_to_openai:created";
const CHUNK_INDEX_KEY: &str = "kiro_to_openai:chunk_index";
const HAD_TOOL_USE_KEY: &str = "kiro_to_openai:had_tool_use";

/// JS truthiness (`if (x)`), which gates nearly every optional field in the
/// original: `null`/`undefined`, `false`, `0`, `NaN` and `""` are all falsy.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        // Arrays and objects are always truthy in JS, even when empty.
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `typeof value === "object"` (arrays included, `null` excluded by truthiness).
fn object_like(value: &Value) -> bool {
    value.is_object() || value.is_array()
}

fn chunk_index(state: &ResponseState) -> i64 {
    state
        .scratch
        .get(CHUNK_INDEX_KEY)
        .and_then(Value::as_i64)
        .unwrap_or(0)
}

fn set_chunk_index(state: &mut ResponseState, index: i64) {
    state
        .scratch
        .insert(CHUNK_INDEX_KEY.to_string(), json!(index));
}

/// `chunkMeta(state)`: id comes from `state.responseId`, model falls back to
/// `"kiro"`. `created` is captured once at stream init, like the JS state field.
fn chunk_meta(state: &ResponseState) -> (String, i64, String) {
    let created = state
        .scratch
        .get(CREATED_KEY)
        .and_then(Value::as_i64)
        .unwrap_or_else(|| state.now());
    let model = state
        .model
        .as_deref()
        .filter(|model| !model.is_empty())
        .unwrap_or("kiro");
    (
        format!("chatcmpl-{}", state.message_id.clone().unwrap_or_default()),
        created,
        model.to_string(),
    )
}

/// `if (!state.responseId) { ... }` — id from `Date.now()`, `created` from
/// `Math.floor(Date.now() / 1000)`, and the delta counter reset to zero.
fn ensure_initialized(state: &mut ResponseState) {
    if state.message_id.as_deref().is_some_and(|id| !id.is_empty()) {
        return;
    }
    state.message_id = Some(state.now_ms().to_string());
    state
        .scratch
        .insert(CREATED_KEY.to_string(), json!(state.now()));
    state.scratch.insert(CHUNK_INDEX_KEY.to_string(), json!(0));
}

/// Parse the `event:` / `:event-type:` / `data:` line format Kiro's SSE proxy
/// emits. Falls back to `{ text, _eventType }` for non-JSON payloads, exactly
/// like the `catch` in the JS parser.
fn parse_sse_text(text: &str) -> Option<Value> {
    let mut event_type = String::new();
    let mut event_data = String::new();

    for line in text.split('\n') {
        if let Some(rest) = line.strip_prefix("event:") {
            event_type = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix(":event-type:") {
            event_type = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("data:") {
            event_data = rest.trim().to_string();
        } else if line.starts_with(":content-type:") {
            // Skip content-type header.
        } else if !line.trim().is_empty() && !line.starts_with(':') {
            // Raw JSON data line.
            event_data = line.trim().to_string();
        }
    }

    if event_data.is_empty() {
        return None;
    }

    match serde_json::from_str::<Value>(&event_data) {
        Ok(Value::Object(mut object)) => {
            object.insert("_eventType".to_string(), Value::String(event_type));
            Some(Value::Object(object))
        }
        // Parsed primitives cannot carry `_eventType` (JS throws on primitives
        // in strict mode) and parsed arrays expose no event field, so both fall
        // through to the unknown-event branch.
        Ok(_) => Some(Value::Null),
        Err(_) => Some(json!({ "text": event_data, "_eventType": event_type })),
    }
}

/// Return a copy of an already-OpenAI chunk with cloaked tool names restored.
fn restore_tool_names(chunk: &Value, state: &ResponseState) -> Value {
    let has_names = state
        .tool_name_map
        .as_ref()
        .is_some_and(|map| !map.is_empty());
    if !has_names {
        return chunk.clone();
    }
    let Some(choices) = chunk.get("choices").and_then(Value::as_array) else {
        return chunk.clone();
    };

    let mapped: Vec<Value> = choices
        .iter()
        .map(|choice| {
            let Some(calls) = choice
                .get("delta")
                .and_then(|delta| delta.get("tool_calls"))
                .and_then(Value::as_array)
            else {
                return choice.clone();
            };
            let restored: Vec<Value> = calls
                .iter()
                .map(|call| {
                    let Some(name) = call
                        .get("function")
                        .and_then(|function| function.get("name"))
                        .and_then(Value::as_str)
                        .filter(|name| !name.is_empty())
                    else {
                        return call.clone();
                    };
                    let mut call = call.clone();
                    if let Some(function) = call.get_mut("function").and_then(Value::as_object_mut)
                    {
                        function.insert(
                            "name".to_string(),
                            Value::String(state.original_tool_name(name)),
                        );
                    }
                    call
                })
                .collect();
            let mut choice = choice.clone();
            if let Some(delta) = choice.get_mut("delta").and_then(Value::as_object_mut) {
                delta.insert("tool_calls".to_string(), Value::Array(restored));
            }
            choice
        })
        .collect();

    let mut out = chunk.clone();
    out["choices"] = Value::Array(mapped);
    out
}

/// Kiro chunk (event object, OpenAI chunk or raw SSE text) → OpenAI chunks.
pub fn kiro_to_openai_response(chunk: &Value, state: &mut ResponseState) -> Vec<Value> {
    if chunk.is_null() {
        return Vec::new();
    }

    // Already OpenAI-shaped (from the executor transform): pass it through with
    // the client's tool names restored.
    if chunk.get("object").and_then(Value::as_str) == Some("chat.completion.chunk")
        && chunk.get("choices").is_some_and(truthy)
    {
        return vec![restore_tool_names(chunk, state)];
    }

    let parsed;
    let data = if let Some(text) = chunk.as_str() {
        match parse_sse_text(text) {
            Some(value) => {
                parsed = value;
                &parsed
            }
            None => return Vec::new(),
        }
    } else {
        chunk
    };

    ensure_initialized(state);

    let event_type = data
        .get("_eventType")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            data.get("event")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_default();

    // assistantResponseEvent → plain content delta.
    let assistant_event = data.get("assistantResponseEvent");
    if event_type == "assistantResponseEvent" || assistant_event.is_some_and(truthy) {
        let content = assistant_event
            .and_then(|event| event.get("content"))
            .filter(|value| truthy(value))
            .or_else(|| data.get("content").filter(|value| truthy(value)))
            .cloned()
            .unwrap_or_else(|| json!(""));
        if !truthy(&content) {
            return Vec::new();
        }

        let index = chunk_index(state);
        let delta = if index == 0 {
            json!({ "role": ROLE_ASSISTANT, "content": content })
        } else {
            json!({ "content": content })
        };
        let (id, created, model) = chunk_meta(state);
        let openai_chunk = build_chunk_raw(&id, created, &model, delta, None);
        set_chunk_index(state, index + 1);
        return vec![openai_chunk];
    }

    // reasoningContentEvent → delta.reasoning_content (Claude thinking blocks /
    // Anthropic reasoning are mapped by downstream translators).
    let reasoning_event = data.get("reasoningContentEvent");
    if event_type == "reasoningContentEvent" || reasoning_event.is_some_and(truthy) {
        let reasoning = reasoning_event
            .filter(|value| truthy(value))
            .unwrap_or(data);
        let content = match reasoning.as_str() {
            Some(text) => Value::String(text.to_string()),
            None => reasoning
                .get("text")
                .filter(|value| truthy(value))
                .or_else(|| reasoning.get("content").filter(|value| truthy(value)))
                .or_else(|| data.get("content").filter(|value| truthy(value)))
                .cloned()
                .unwrap_or_else(|| json!("")),
        };
        if !truthy(&content) {
            return Vec::new();
        }

        let index = chunk_index(state);
        let delta = if index == 0 {
            json!({ "role": ROLE_ASSISTANT, "reasoning_content": content })
        } else {
            json!({ "reasoning_content": content })
        };
        let (id, created, model) = chunk_meta(state);
        let openai_chunk = build_chunk_raw(&id, created, &model, delta, None);
        set_chunk_index(state, index + 1);
        return vec![openai_chunk];
    }

    // toolUseEvent → a single OpenAI tool_call whose arguments are the whole
    // input object (Kiro sends it complete, not as argument fragments).
    let tool_event = data.get("toolUseEvent");
    if event_type == "toolUseEvent" || tool_event.is_some_and(truthy) {
        state
            .scratch
            .insert(HAD_TOOL_USE_KEY.to_string(), Value::Bool(true));

        let tool_use = tool_event.filter(|value| truthy(value)).unwrap_or(data);
        let tool_call_id = tool_use
            .get("toolUseId")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("call_{}", state.now_ms()));
        let raw_name = tool_use
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let tool_name = state.original_tool_name(raw_name);
        let tool_input = tool_use
            .get("input")
            .filter(|value| truthy(value))
            .cloned()
            .unwrap_or_else(|| json!({}));

        let index = chunk_index(state);
        let mut delta = Map::new();
        if index == 0 {
            delta.insert("role".to_string(), json!(ROLE_ASSISTANT));
        }
        delta.insert(
            "tool_calls".to_string(),
            json!([{
                "index": 0,
                "id": tool_call_id,
                "type": "function",
                "function": {
                    "name": tool_name,
                    "arguments": tool_input.to_string(),
                }
            }]),
        );

        let (id, created, model) = chunk_meta(state);
        let openai_chunk = build_chunk_raw(&id, created, &model, Value::Object(delta), None);
        set_chunk_index(state, index + 1);
        return vec![openai_chunk];
    }

    // messageStopEvent / done → finish chunk carrying any usage seen so far.
    if event_type == "messageStopEvent"
        || event_type == "done"
        || data.get("messageStopEvent").is_some_and(truthy)
    {
        // Kiro upstream has no explicit stop reason: tool_calls when a tool was
        // used this turn, else stop.
        let had_tool_use = state
            .scratch
            .get(HAD_TOOL_USE_KEY)
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let finish_reason =
            to_openai_finish(if had_tool_use { "tool_use" } else { "stop" }, "kiro");
        // Marked for usage injection in stream.js.
        state.finish_reason = Some(finish_reason.clone());

        let (id, created, model) = chunk_meta(state);
        let mut openai_chunk =
            build_chunk_raw(&id, created, &model, json!({}), Some(&finish_reason));
        if let Some(usage) = state.usage.as_ref().filter(|value| object_like(value)) {
            openai_chunk["usage"] = usage.clone();
        }
        return vec![openai_chunk];
    }

    // usageEvent → state only; the stop chunk ships it.
    let usage_event = data.get("usageEvent");
    if event_type == "usageEvent" || usage_event.is_some_and(truthy) {
        let raw = usage_event.filter(|value| truthy(value)).unwrap_or(data);
        if let Some(usage) = to_openai_usage(Some(raw), "kiro") {
            state.usage = Some(usage);
        }
        return Vec::new();
    }

    // Unknown event type — skip.
    Vec::new()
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

    #[test]
    fn assistant_response_events_emit_the_role_once_then_content() {
        let mut s = state();
        let first = kiro_to_openai_response(
            &json!({ "assistantResponseEvent": { "content": "Hel" } }),
            &mut s,
        );
        assert_eq!(first.len(), 1);
        assert_eq!(first[0]["object"], json!("chat.completion.chunk"));
        assert_eq!(first[0]["id"], json!("chatcmpl-1700000000000"));
        assert_eq!(first[0]["created"], json!(1_700_000_000));
        assert_eq!(first[0]["model"], json!("kiro"));
        assert_eq!(first[0]["choices"][0]["index"], json!(0));
        assert_eq!(
            first[0]["choices"][0]["delta"],
            json!({ "role": "assistant", "content": "Hel" })
        );
        assert_eq!(first[0]["choices"][0]["finish_reason"], Value::Null);

        let second = kiro_to_openai_response(&json!({ "content": "lo" }), &mut s);
        // A bare content field is only read when the event type says so.
        assert!(second.is_empty());

        let second = kiro_to_openai_response(
            &json!({ "assistantResponseEvent": { "content": "lo" } }),
            &mut s,
        );
        assert_eq!(second.len(), 1);
        assert_eq!(second[0]["choices"][0]["delta"], json!({ "content": "lo" }));
        assert_eq!(second[0]["created"], json!(1_700_000_000));
    }

    #[test]
    fn reasoning_events_emit_reasoning_content_with_the_role_on_the_first_chunk() {
        let mut s = state();
        let first = kiro_to_openai_response(
            &json!({ "event": "reasoningContentEvent", "text": "think" }),
            &mut s,
        );
        assert_eq!(
            first[0]["choices"][0]["delta"],
            json!({ "role": "assistant", "reasoning_content": "think" })
        );

        let second = kiro_to_openai_response(
            &json!({ "reasoningContentEvent": { "content": "ing" } }),
            &mut s,
        );
        assert_eq!(
            second[0]["choices"][0]["delta"],
            json!({ "reasoning_content": "ing" })
        );

        // A string event payload is used verbatim, like `typeof reasoning === "string"`.
        let third = kiro_to_openai_response(&json!({ "reasoningContentEvent": "more" }), &mut s);
        assert_eq!(
            third[0]["choices"][0]["delta"]["reasoning_content"],
            json!("more")
        );

        // Empty reasoning is skipped, not emitted as an empty delta.
        assert!(
            kiro_to_openai_response(&json!({ "reasoningContentEvent": { "text": "" } }), &mut s)
                .is_empty()
        );
    }

    #[test]
    fn tool_use_events_emit_one_call_with_stringified_input_and_restored_name() {
        let mut s = state();
        s.tool_name_map = Some(HashMap::from([(
            "my_tool_search".to_string(),
            "my.tool/search".to_string(),
        )]));
        let out = kiro_to_openai_response(
            &json!({
                "toolUseEvent": {
                    "toolUseId": "call_123",
                    "name": "my_tool_search",
                    "input": { "q": "test" }
                }
            }),
            &mut s,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0]["choices"][0]["delta"]["tool_calls"],
            json!([{
                "index": 0,
                "id": "call_123",
                "type": "function",
                "function": { "name": "my.tool/search", "arguments": "{\"q\":\"test\"}" }
            }])
        );
        assert_eq!(out[0]["choices"][0]["delta"]["role"], json!("assistant"));
        assert_eq!(out[0]["choices"][0]["finish_reason"], Value::Null);
    }

    #[test]
    fn tool_use_without_an_id_or_input_uses_the_js_defaults() {
        let mut s = state();
        let out =
            kiro_to_openai_response(&json!({ "toolUseEvent": { "name": "plain_tool" } }), &mut s);
        let call = &out[0]["choices"][0]["delta"]["tool_calls"][0];
        assert_eq!(call["id"], json!("call_1700000000000"));
        assert_eq!(call["function"]["arguments"], json!("{}"));
        assert_eq!(call["function"]["name"], json!("plain_tool"));
    }

    #[test]
    fn usage_events_only_update_state_until_the_stop_chunk_ships_them() {
        let mut s = state();
        let out = kiro_to_openai_response(
            &json!({
                "usageEvent": {
                    "inputTokens": 10,
                    "outputTokens": 4,
                    "cachedTokens": 3
                }
            }),
            &mut s,
        );
        assert!(out.is_empty());
        let usage = s.usage.clone().expect("usage stored");
        assert_eq!(usage["prompt_tokens"], json!(10));
        assert_eq!(usage["completion_tokens"], json!(4));
        assert_eq!(usage["total_tokens"], json!(14));
        assert_eq!(usage["prompt_tokens_details"]["cached_tokens"], json!(3));
    }

    #[test]
    fn stop_events_finish_with_stop_and_carry_the_stored_usage() {
        let mut s = state();
        kiro_to_openai_response(
            &json!({ "assistantResponseEvent": { "content": "hi" } }),
            &mut s,
        );
        kiro_to_openai_response(
            &json!({
                "usageEvent": { "inputTokens": 2, "outputTokens": 1 }
            }),
            &mut s,
        );
        let stop = kiro_to_openai_response(&json!({ "messageStopEvent": {} }), &mut s);
        assert_eq!(stop.len(), 1);
        assert_eq!(stop[0]["choices"][0]["delta"], json!({}));
        assert_eq!(stop[0]["choices"][0]["finish_reason"], json!("stop"));
        assert_eq!(stop[0]["usage"]["total_tokens"], json!(3));
        assert_eq!(s.finish_reason.as_deref(), Some("stop"));

        // `done` is the other spelling of the same terminal event.
        let done = kiro_to_openai_response(&json!({ "event": "done" }), &mut s);
        assert_eq!(done[0]["choices"][0]["finish_reason"], json!("stop"));
        assert_eq!(done[0]["usage"]["prompt_tokens"], json!(2));
    }

    #[test]
    fn stop_events_finish_with_tool_calls_after_a_tool_use() {
        let mut s = state();
        kiro_to_openai_response(
            &json!({ "toolUseEvent": { "toolUseId": "c1", "name": "t", "input": {} } }),
            &mut s,
        );
        let stop = kiro_to_openai_response(&json!({ "event": "messageStopEvent" }), &mut s);
        assert_eq!(stop[0]["choices"][0]["finish_reason"], json!("tool_calls"));
        // No usage event was seen: the stop chunk must not invent a usage field.
        assert!(stop[0].get("usage").is_none());
    }

    #[test]
    fn openai_chunks_pass_through_and_restore_cloaked_tool_names() {
        let chunk = json!({
            "id": "c1",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "claude-sonnet-4.5",
            "choices": [{
                "index": 0,
                "delta": {
                    "tool_calls": [{
                        "index": 0,
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": "mcp_tool", "arguments": "{}" }
                    }]
                },
                "finish_reason": null
            }]
        });

        // No map: the chunk is returned untouched.
        let mut plain = state();
        assert_eq!(
            kiro_to_openai_response(&chunk, &mut plain),
            vec![chunk.clone()]
        );

        let mut s = state();
        s.tool_name_map = Some(HashMap::from([(
            "mcp_tool".to_string(),
            "mcp.tool".to_string(),
        )]));
        let out = kiro_to_openai_response(&chunk, &mut s);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0]["choices"][0]["delta"]["tool_calls"][0]["function"]["name"],
            json!("mcp.tool")
        );
        // Everything else survives the rewrite.
        assert_eq!(out[0]["id"], json!("c1"));
        assert_eq!(out[0]["created"], json!(1));
        assert_eq!(
            out[0]["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
            json!("{}")
        );

        // Choices without tool_calls are copied verbatim.
        let text_chunk = json!({
            "id": "c2",
            "object": "chat.completion.chunk",
            "choices": [{ "index": 0, "delta": { "content": "hi" }, "finish_reason": null }]
        });
        let out = kiro_to_openai_response(&text_chunk, &mut s);
        assert_eq!(out[0], text_chunk);
    }

    #[test]
    fn sse_text_chunks_are_parsed_for_the_event_type_and_data() {
        let mut s = state();
        let out = kiro_to_openai_response(
            &json!("event: assistantResponseEvent\ndata: {\"content\":\"hi\"}"),
            &mut s,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["choices"][0]["delta"]["content"], json!("hi"));

        let out = kiro_to_openai_response(
            &json!(":event-type: assistantResponseEvent\ndata: {\"content\":\"hey\"}"),
            &mut s,
        );
        assert_eq!(out[0]["choices"][0]["delta"]["content"], json!("hey"));
        assert!(out[0]["choices"][0]["delta"].get("role").is_none());

        // A bare JSON data line is accepted too.
        let out = kiro_to_openai_response(
            &json!("{\"event\":\"usageEvent\",\"inputTokens\":3,\"outputTokens\":1}"),
            &mut s,
        );
        assert!(out.is_empty());
        assert_eq!(s.usage.as_ref().expect("usage")["total_tokens"], json!(4));

        // Non-JSON payloads become `{ text }` and match no event branch.
        assert!(kiro_to_openai_response(&json!("data: not-json"), &mut s).is_empty());
        assert!(kiro_to_openai_response(&json!(""), &mut s).is_empty());
    }

    #[test]
    fn non_object_tool_input_is_json_stringified_and_reasoning_falls_back_to_content() {
        let mut s = state();
        let out = kiro_to_openai_response(
            &json!({ "toolUseEvent": { "toolUseId": "c9", "name": "t", "input": "raw" } }),
            &mut s,
        );
        assert_eq!(
            out[0]["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
            json!("\"raw\"")
        );

        // An empty nested content field falls through to the outer `content`.
        let reasoning = kiro_to_openai_response(
            &json!({ "reasoningContentEvent": { "content": "" }, "content": "outer" }),
            &mut s,
        );
        assert_eq!(
            reasoning[0]["choices"][0]["delta"]["reasoning_content"],
            json!("outer")
        );
    }

    #[test]
    fn unknown_and_null_events_emit_nothing() {
        let mut s = state();
        assert!(kiro_to_openai_response(&Value::Null, &mut s).is_empty());
        assert!(
            kiro_to_openai_response(&json!({ "supplementaryWebLinksEvent": {} }), &mut s)
                .is_empty()
        );
        assert!(
            kiro_to_openai_response(&json!({ "codeEvent": { "content": "x" } }), &mut s).is_empty()
        );
        // Init still happened on the first chunk, matching the JS state setup.
        assert_eq!(s.message_id.as_deref(), Some("1700000000000"));
    }
}
