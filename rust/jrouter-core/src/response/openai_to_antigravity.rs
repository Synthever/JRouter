//! Port of `open-sse/translator/response/openai-to-antigravity.js`.
//!
//! Turns OpenAI `chat.completion.chunk` frames into Antigravity's
//! `{ response: { candidates, usageMetadata, modelVersion, responseId } }`.
//! Tool calls arrive as incremental arguments across chunks, so they are
//! accumulated silently and emitted as complete `functionCall` parts only when
//! `finish_reason` arrives (an Antigravity functionCall cannot be streamed).
//!
//! State that has no meaning outside this translator lives in
//! [`ResponseState::scratch`] under the `antigravity:` prefix.

use super::ResponseState;
use serde_json::{Map, Value, json};

/// Flipped to `true` once the port matches the JS translator.
pub const IMPLEMENTED: bool = true;

const STATE_KEY: &str = "antigravity:state";

/// JavaScript truthiness for the values this translator inspects.
fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|f| f != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `Number.isInteger`-ish: JSON integers, plus floats with no fraction.
fn as_integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| {
            let float = number.as_f64()?;
            if float.fract() == 0.0 && float >= i64::MIN as f64 && float <= i64::MAX as f64 {
                Some(float as i64)
            } else {
                None
            }
        }),
        _ => None,
    }
}

/// Template-literal coercion (`${value}`) for the ids this translator builds.
fn js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[derive(Debug, Clone)]
struct ToolCallAccumulator {
    index: i64,
    id: Value,
    name: String,
    arguments: String,
}

impl ToolCallAccumulator {
    fn new(index: i64) -> Self {
        Self {
            index,
            id: Value::String(String::new()),
            name: String::new(),
            arguments: String::new(),
        }
    }
}

/// The JS translator's `_toolCallAccum`, `_usage`, `_responseId` and
/// `_modelVersion`, serialized into one scratch entry.
#[derive(Debug, Clone, Default)]
struct AgState {
    tool_calls: Vec<ToolCallAccumulator>,
    usage: Option<Value>,
    response_id: Option<String>,
    model_version: Option<String>,
}

impl AgState {
    fn load(state: &ResponseState) -> Self {
        let Some(obj) = state.scratch.get(STATE_KEY).and_then(Value::as_object) else {
            return Self::default();
        };
        let tool_calls = obj
            .get("tool_calls")
            .and_then(Value::as_array)
            .map(|calls| {
                calls
                    .iter()
                    .filter_map(|call| {
                        let call = call.as_object()?;
                        Some(ToolCallAccumulator {
                            index: call.get("index").and_then(as_integer).unwrap_or(0),
                            id: call
                                .get("id")
                                .cloned()
                                .unwrap_or_else(|| Value::String(String::new())),
                            name: call
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            arguments: call
                                .get("arguments")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            tool_calls,
            usage: obj.get("usage").filter(|v| !v.is_null()).cloned(),
            response_id: obj
                .get("response_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            model_version: obj
                .get("model_version")
                .and_then(Value::as_str)
                .map(str::to_string),
        }
    }

    fn save(&self, state: &mut ResponseState) {
        let mut obj = Map::new();
        obj.insert(
            "tool_calls".into(),
            Value::Array(
                self.tool_calls
                    .iter()
                    .map(|call| {
                        json!({
                            "index": call.index,
                            "id": call.id,
                            "name": call.name,
                            "arguments": call.arguments,
                        })
                    })
                    .collect(),
            ),
        );
        if let Some(usage) = &self.usage {
            obj.insert("usage".into(), usage.clone());
        }
        if let Some(response_id) = &self.response_id {
            obj.insert("response_id".into(), json!(response_id));
        }
        if let Some(model_version) = &self.model_version {
            obj.insert("model_version".into(), json!(model_version));
        }
        state.scratch.insert(STATE_KEY.into(), Value::Object(obj));
    }
}

/// OpenAI chunk → Antigravity chunk (zero or one element).
pub fn openai_to_antigravity_response(chunk: &Value, state: &mut ResponseState) -> Vec<Value> {
    let mut ag = AgState::load(state);
    let out = translate(chunk, &mut ag, state);
    ag.save(state);
    out
}

fn translate(chunk: &Value, ag: &mut AgState, state: &ResponseState) -> Vec<Value> {
    if chunk.is_null() {
        return Vec::new();
    }

    let choice = chunk
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .filter(|choice| !choice.is_null());

    let Some(choice) = choice else {
        // Usage trailers carry no choice; keep them for the finish chunk.
        if let Some(usage) = chunk.get("usage").filter(|usage| js_truthy(usage)) {
            ag.usage = Some(usage.clone());
        }
        return Vec::new();
    };

    let empty = Value::Null;
    let delta = choice
        .get("delta")
        .filter(|delta| delta.is_object())
        .unwrap_or(&empty);
    let finish_reason: Option<Value> = choice
        .get("finish_reason")
        .filter(|reason| js_truthy(reason))
        .cloned();

    // Init state — all three are set once, then reused for later chunks.
    if ag.response_id.as_ref().is_none_or(String::is_empty) {
        let id = chunk
            .get("id")
            .filter(|id| js_truthy(id))
            .map(js_string)
            .unwrap_or_else(|| format!("resp_{}", state.now_ms()));
        ag.response_id = Some(id);
    }
    if ag.model_version.as_ref().is_none_or(String::is_empty) {
        let model = chunk
            .get("model")
            .filter(|model| js_truthy(model))
            .map(js_string)
            .unwrap_or_default();
        ag.model_version = Some(model);
    }

    let mut parts: Vec<Value> = Vec::new();

    if let Some(reasoning) = delta
        .get("reasoning_content")
        .filter(|reasoning| js_truthy(reasoning))
    {
        parts.push(json!({ "thought": true, "text": reasoning }));
    }

    if let Some(content) = delta.get("content").filter(|content| js_truthy(content)) {
        parts.push(json!({ "text": content }));
    }

    if let Some(calls) = delta.get("tool_calls").filter(|calls| js_truthy(calls)) {
        if let Some(calls) = calls.as_array() {
            for call in calls {
                let index = call.get("index").and_then(as_integer).unwrap_or(0);
                let position = match ag.tool_calls.iter().position(|entry| entry.index == index) {
                    Some(position) => position,
                    None => {
                        ag.tool_calls.push(ToolCallAccumulator::new(index));
                        ag.tool_calls.len() - 1
                    }
                };
                let accumulator = &mut ag.tool_calls[position];
                if let Some(id) = call.get("id").filter(|id| js_truthy(id)) {
                    accumulator.id = id.clone();
                }
                if let Some(name) = call
                    .get("function")
                    .and_then(|function| function.get("name"))
                    .filter(|name| js_truthy(name))
                {
                    accumulator.name.push_str(&js_string(name));
                }
                if let Some(arguments) = call
                    .get("function")
                    .and_then(|function| function.get("arguments"))
                    .filter(|arguments| js_truthy(arguments))
                {
                    accumulator.arguments.push_str(&js_string(arguments));
                }
            }
        }
        // Tool calls are never emitted before finish_reason.
        if parts.is_empty() && finish_reason.is_none() {
            return Vec::new();
        }
    }

    // On finish, emit every accumulated call as a complete functionCall part.
    if finish_reason.is_some() {
        let mut calls = ag.tool_calls.clone();
        calls.sort_by_key(|call| call.index);
        for call in calls {
            let args = serde_json::from_str::<Value>(&call.arguments)
                .unwrap_or_else(|_| Value::Object(Map::new()));
            let original_name = state
                .tool_name_map
                .as_ref()
                .and_then(|map| map.get(&call.name))
                .filter(|name| !name.is_empty())
                .cloned()
                .unwrap_or_else(|| call.name.clone());
            parts.push(json!({
                "functionCall": {
                    "name": original_name,
                    "args": args,
                }
            }));
        }
    }

    if parts.is_empty() && finish_reason.is_none() {
        return Vec::new();
    }
    if parts.is_empty() && finish_reason.is_some() {
        parts.push(json!({ "text": "" }));
    }

    let mut candidate = Map::new();
    candidate.insert("content".into(), json!({ "role": "model", "parts": parts }));
    if let Some(reason) = &finish_reason {
        let mapped = match reason.as_str().unwrap_or_default() {
            "stop" => "STOP",
            "length" => "MAX_TOKENS",
            "tool_calls" => "STOP",
            "content_filter" => "SAFETY",
            _ => "STOP",
        };
        candidate.insert("finishReason".into(), json!(mapped));
    }

    let mut response = Map::new();
    response.insert(
        "candidates".into(),
        Value::Array(vec![Value::Object(candidate)]),
    );
    response.insert(
        "modelVersion".into(),
        json!(ag.model_version.clone().unwrap_or_default()),
    );
    response.insert(
        "responseId".into(),
        json!(ag.response_id.clone().unwrap_or_default()),
    );

    // `chunk.usage || state._usage`; a usage object with all-zero counts is
    // still truthy and wins over the stored one.
    let usage = chunk
        .get("usage")
        .filter(|usage| js_truthy(usage))
        .cloned()
        .or_else(|| ag.usage.clone());
    if let Some(usage) = usage {
        let mut metadata = Map::new();
        metadata.insert(
            "promptTokenCount".into(),
            truthy_or_zero(usage.get("prompt_tokens")),
        );
        metadata.insert(
            "candidatesTokenCount".into(),
            truthy_or_zero(usage.get("completion_tokens")),
        );
        metadata.insert(
            "totalTokenCount".into(),
            truthy_or_zero(usage.get("total_tokens")),
        );
        if let Some(thoughts) = usage
            .get("completion_tokens_details")
            .and_then(|details| details.get("reasoning_tokens"))
            .filter(|tokens| js_truthy(tokens))
        {
            metadata.insert("thoughtsTokenCount".into(), thoughts.clone());
        }
        if let Some(cached) = usage
            .get("prompt_tokens_details")
            .and_then(|details| details.get("cached_tokens"))
            .filter(|tokens| js_truthy(tokens))
        {
            metadata.insert("cachedContentTokenCount".into(), cached.clone());
        }
        response.insert("usageMetadata".into(), Value::Object(metadata));
    }

    vec![json!({ "response": Value::Object(response) })]
}

/// `usage.prompt_tokens || 0` for the metadata counts.
fn truthy_or_zero(value: Option<&Value>) -> Value {
    value
        .filter(|value| js_truthy(value))
        .cloned()
        .unwrap_or_else(|| json!(0))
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
    fn text_chunk_becomes_model_candidate() {
        let mut s = state();
        let out = openai_to_antigravity_response(
            &json!({
                "id": "chatcmpl-1",
                "model": "gemini-3-pro",
                "choices": [{ "index": 0, "delta": { "role": "assistant", "content": "Hello" } }]
            }),
            &mut s,
        );
        assert_eq!(out.len(), 1);
        let response = &out[0]["response"];
        assert_eq!(response["candidates"][0]["content"]["role"], json!("model"));
        assert_eq!(
            response["candidates"][0]["content"]["parts"][0]["text"],
            json!("Hello")
        );
        assert_eq!(response["responseId"], json!("chatcmpl-1"));
        assert_eq!(response["modelVersion"], json!("gemini-3-pro"));
        assert!(response["candidates"][0].get("finishReason").is_none());
    }

    #[test]
    fn reasoning_and_content_are_separate_parts() {
        let mut s = state();
        let out = openai_to_antigravity_response(
            &json!({
                "choices": [{
                    "index": 0,
                    "delta": { "reasoning_content": "think", "content": "answer" }
                }]
            }),
            &mut s,
        );
        let parts = &out[0]["response"]["candidates"][0]["content"]["parts"];
        assert_eq!(parts[0], json!({ "thought": true, "text": "think" }));
        assert_eq!(parts[1], json!({ "text": "answer" }));
        // No id on the chunk: the fallback uses the pinned wall clock (millis).
        assert_eq!(
            out[0]["response"]["responseId"],
            json!("resp_1700000000000")
        );
        assert_eq!(out[0]["response"]["modelVersion"], json!(""));
    }

    #[test]
    fn tool_calls_accumulate_and_emit_once_on_finish() {
        let mut s = state();
        let first = openai_to_antigravity_response(
            &json!({
                "choices": [{
                    "delta": { "tool_calls": [{
                        "index": 0, "id": "call_1",
                        "function": { "name": "read_file", "arguments": "{\"path\"" }
                    }] }
                }]
            }),
            &mut s,
        );
        assert!(first.is_empty());
        let second = openai_to_antigravity_response(
            &json!({
                "choices": [{
                    "delta": { "tool_calls": [{
                        "index": 0,
                        "function": { "arguments": ":\"a.js\"}" }
                    }] }
                }]
            }),
            &mut s,
        );
        assert!(second.is_empty());

        let finish = openai_to_antigravity_response(
            &json!({
                "choices": [{ "delta": {}, "finish_reason": "tool_calls" }]
            }),
            &mut s,
        );
        assert_eq!(finish.len(), 1);
        let candidate = &finish[0]["response"]["candidates"][0];
        assert_eq!(candidate["finishReason"], json!("STOP"));
        assert_eq!(
            candidate["content"]["parts"][0]["functionCall"]["name"],
            json!("read_file")
        );
        assert_eq!(
            candidate["content"]["parts"][0]["functionCall"]["args"],
            json!({ "path": "a.js" })
        );
    }

    #[test]
    fn cloaked_tool_names_are_restored_and_bad_args_become_empty_object() {
        let mut s = state();
        s.tool_name_map = Some(HashMap::from([(
            "read_file".to_string(),
            "actual_read".to_string(),
        )]));
        openai_to_antigravity_response(
            &json!({
                "choices": [{ "delta": { "tool_calls": [{
                    "index": 3, "id": "call_9",
                    "function": { "name": "read_file", "arguments": "not json" }
                }] } }]
            }),
            &mut s,
        );
        let finish = openai_to_antigravity_response(
            &json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] }),
            &mut s,
        );
        let call = &finish[0]["response"]["candidates"][0]["content"]["parts"][0]["functionCall"];
        assert_eq!(call["name"], json!("actual_read"));
        assert_eq!(call["args"], json!({}));
    }

    #[test]
    fn usage_metadata_includes_thought_and_cache_counts() {
        let mut s = state();
        let out = openai_to_antigravity_response(
            &json!({
                "choices": [{ "delta": { "content": "x" }, "finish_reason": "length" }],
                "usage": {
                    "prompt_tokens": 10,
                    "completion_tokens": 5,
                    "total_tokens": 15,
                    "completion_tokens_details": { "reasoning_tokens": 3 },
                    "prompt_tokens_details": { "cached_tokens": 4 }
                }
            }),
            &mut s,
        );
        let usage = &out[0]["response"]["usageMetadata"];
        assert_eq!(usage["promptTokenCount"], json!(10));
        assert_eq!(usage["candidatesTokenCount"], json!(5));
        assert_eq!(usage["totalTokenCount"], json!(15));
        assert_eq!(usage["thoughtsTokenCount"], json!(3));
        assert_eq!(usage["cachedContentTokenCount"], json!(4));
        assert_eq!(
            out[0]["response"]["candidates"][0]["finishReason"],
            json!("MAX_TOKENS")
        );
    }

    #[test]
    fn usage_trailer_is_reused_by_the_finish_chunk() {
        let mut s = state();
        let trailer = openai_to_antigravity_response(
            &json!({
                "id": "chatcmpl-2",
                "choices": [],
                "usage": { "prompt_tokens": 7, "completion_tokens": 2, "total_tokens": 9 }
            }),
            &mut s,
        );
        assert!(trailer.is_empty());

        let finish = openai_to_antigravity_response(
            &json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] }),
            &mut s,
        );
        assert_eq!(
            finish[0]["response"]["usageMetadata"]["promptTokenCount"],
            json!(7)
        );
        assert_eq!(
            finish[0]["response"]["candidates"][0]["content"]["parts"],
            json!([{ "text": "" }])
        );
        // The trailer returns before state init, so its id never becomes responseId.
        assert_eq!(
            finish[0]["response"]["responseId"],
            json!("resp_1700000000000")
        );
    }

    #[test]
    fn empty_deltas_are_dropped_but_unknown_finish_reasons_default_to_stop() {
        let mut s = state();
        assert!(
            openai_to_antigravity_response(&json!({ "choices": [{ "delta": {} }] }), &mut s)
                .is_empty()
        );
        let out = openai_to_antigravity_response(
            &json!({ "choices": [{ "delta": {}, "finish_reason": "weird" }] }),
            &mut s,
        );
        assert_eq!(
            out[0]["response"]["candidates"][0]["finishReason"],
            json!("STOP")
        );
        assert!(openai_to_antigravity_response(&Value::Null, &mut s).is_empty());
    }
}
