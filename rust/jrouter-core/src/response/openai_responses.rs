//! Port of `open-sse/translator/response/openai-responses.js` (both directions).
//!
//! * [`openai_to_responses_response`]: OpenAI Chat Completions chunks become
//!   Responses API SSE events. Reasoning, message and (custom) function-call
//!   items are tracked separately and repeated in `response.output` on
//!   `response.completed`, because clients that build their result from the
//!   terminal event would otherwise see an empty turn.
//! * [`openai_responses_to_openai_response`]: Responses API events become OpenAI
//!   chunks. Tool calls are keyed by the upstream item id (`item_id`), not by
//!   stream position, so interleaved parallel calls keep separate indices.
//!
//! JS `state.targetFormat` has no counterpart in [`ResponseState`]; callers put
//! the provider response format in `state.scratch["responses:target_format"]`
//! (the string `"openai"` means the direct openai → openai-responses route,
//! where completion is deferred until the usage trailer arrives). Absent means
//! "unknown", i.e. never defer — the same as the JS default.
//!
//! Request-scoped tool metadata arrives the same way:
//! `state.scratch["responses:chat_to_responses"]` may carry
//! `{ "custom_tool_names": ["exec", ...] }` (the JS `state.customToolNames`).
//!
//! Everything else this module needs to remember lives in
//! [`ResponseState::scratch`] under `responses:` keys.

use super::{
    OPENAI_FINISH_STOP, OPENAI_FINISH_TOOL_CALLS, ResponseState, build_chunk_raw, build_usage,
    reasoning_delta,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Flipped to `true` once the port matches the JS translator.
pub const IMPLEMENTED: bool = true;

const MODEL_FALLBACK: &str = "unknown";
/// Inline reasoning tags some upstreams smuggle into `delta.content`.
const THINK_OPEN: &str = "\u{3c}think\u{3e}";
const THINK_CLOSE: &str = "\u{3c}/think\u{3e}";
const TARGET_FORMAT_KEY: &str = "responses:target_format";
const CHAT_TO_RESPONSES_KEY: &str = "responses:chat_to_responses";
const RESPONSES_TO_CHAT_KEY: &str = "responses:responses_to_chat";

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

/// Template-literal coercion (`${value}`) used for generated ids and strings.
fn js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn bool_map_to_json(map: &BTreeMap<i64, bool>) -> Value {
    Value::Object(
        map.iter()
            .map(|(index, flag)| (index.to_string(), json!(flag)))
            .collect::<Map<String, Value>>(),
    )
}

fn bool_map_from_json(value: Option<&Value>) -> BTreeMap<i64, bool> {
    let mut map = BTreeMap::new();
    if let Some(obj) = value.and_then(Value::as_object) {
        for (key, found) in obj {
            if let Ok(index) = key.parse::<i64>() {
                map.insert(index, js_truthy(found));
            }
        }
    }
    map
}

fn string_map_to_json(map: &BTreeMap<i64, String>) -> Value {
    Value::Object(
        map.iter()
            .map(|(index, text)| (index.to_string(), json!(text)))
            .collect::<Map<String, Value>>(),
    )
}

fn string_map_from_json(value: Option<&Value>) -> BTreeMap<i64, String> {
    let mut map = BTreeMap::new();
    if let Some(obj) = value.and_then(Value::as_object) {
        for (key, found) in obj {
            if let Ok(index) = key.parse::<i64>() {
                map.insert(index, found.as_str().unwrap_or_default().to_string());
            }
        }
    }
    map
}

fn value_map_to_json(map: &BTreeMap<i64, Value>) -> Value {
    Value::Object(
        map.iter()
            .map(|(index, item)| (index.to_string(), item.clone()))
            .collect::<Map<String, Value>>(),
    )
}

fn value_map_from_json(value: Option<&Value>) -> BTreeMap<i64, Value> {
    let mut map = BTreeMap::new();
    if let Some(obj) = value.and_then(Value::as_object) {
        for (key, found) in obj {
            if let Ok(index) = key.parse::<i64>() {
                map.insert(index, found.clone());
            }
        }
    }
    map
}

fn index_set_to_json(set: &BTreeSet<i64>) -> Value {
    Value::Array(set.iter().map(|index| json!(index)).collect())
}

fn index_set_from_json(value: Option<&Value>) -> BTreeSet<i64> {
    value
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(as_integer).collect())
        .unwrap_or_default()
}

fn str_index_map_to_json(map: &BTreeMap<String, i64>) -> Value {
    Value::Object(
        map.iter()
            .map(|(key, index)| (key.clone(), json!(index)))
            .collect::<Map<String, Value>>(),
    )
}

fn str_index_map_from_json(value: Option<&Value>) -> BTreeMap<String, i64> {
    let mut map = BTreeMap::new();
    if let Some(obj) = value.and_then(Value::as_object) {
        for (key, found) in obj {
            if let Some(index) = as_integer(found) {
                map.insert(key.clone(), index);
            }
        }
    }
    map
}

fn has_target_openai(state: &ResponseState) -> bool {
    state.scratch.get(TARGET_FORMAT_KEY).and_then(Value::as_str) == Some("openai")
}

// ---------------------------------------------------------------------------
// OpenAI Chat Completions chunk → Responses API events
// ---------------------------------------------------------------------------

/// `toResponsesUsage`: upstream Chat Completions usage → Responses usage shape.
fn to_responses_usage(usage: Option<&Value>) -> Option<Value> {
    let usage = usage?.as_object()?;
    let input_tokens = usage
        .get("input_tokens")
        .and_then(as_integer)
        .or_else(|| usage.get("prompt_tokens").and_then(as_integer))?;
    let output_tokens = usage
        .get("output_tokens")
        .and_then(as_integer)
        .or_else(|| usage.get("completion_tokens").and_then(as_integer))?;
    if input_tokens + output_tokens <= 0 {
        return None;
    }
    let mut converted = Map::new();
    converted.insert("input_tokens".into(), json!(input_tokens));
    converted.insert("output_tokens".into(), json!(output_tokens));
    converted.insert("total_tokens".into(), json!(input_tokens + output_tokens));
    let cached_tokens = usage
        .get("input_tokens_details")
        .and_then(|details| details.get("cached_tokens"))
        .and_then(as_integer)
        .or_else(|| {
            usage
                .get("prompt_tokens_details")
                .and_then(|details| details.get("cached_tokens"))
                .and_then(as_integer)
        });
    if let Some(cached) = cached_tokens {
        converted.insert(
            "input_tokens_details".into(),
            json!({ "cached_tokens": cached }),
        );
    }
    let reasoning_tokens = usage
        .get("output_tokens_details")
        .and_then(|details| details.get("reasoning_tokens"))
        .and_then(as_integer)
        .or_else(|| {
            usage
                .get("completion_tokens_details")
                .and_then(|details| details.get("reasoning_tokens"))
                .and_then(as_integer)
        });
    if let Some(reasoning) = reasoning_tokens {
        converted.insert(
            "output_tokens_details".into(),
            json!({ "reasoning_tokens": reasoning }),
        );
    }
    Some(Value::Object(converted))
}

#[derive(Debug, Clone, Default)]
struct ChatToResponsesState {
    seq: i64,
    started: bool,
    response_id: Option<String>,
    created: i64,
    responses_usage: Option<Value>,
    completion_pending: bool,
    completed_sent: bool,
    reasoning_id: Option<String>,
    reasoning_index: i64,
    reasoning_buf: String,
    reasoning_done: bool,
    in_thinking: bool,
    msg_item_added: BTreeMap<i64, bool>,
    msg_content_added: BTreeMap<i64, bool>,
    msg_item_done: BTreeMap<i64, bool>,
    msg_text_buf: BTreeMap<i64, String>,
    func_names: BTreeMap<i64, String>,
    func_call_ids: BTreeMap<i64, String>,
    func_item_added: BTreeMap<i64, bool>,
    func_args_buf: BTreeMap<i64, String>,
    func_item_done: BTreeMap<i64, bool>,
    custom_tool_names: Vec<String>,
    completed_output_items: BTreeMap<i64, Value>,
}

impl ChatToResponsesState {
    fn load(state: &ResponseState) -> Self {
        let Some(obj) = state
            .scratch
            .get(CHAT_TO_RESPONSES_KEY)
            .and_then(Value::as_object)
        else {
            // `initState(OPENAI_RESPONSES)` seeds these two from the clock.
            let now_ms = state.now_ms();
            return Self {
                response_id: Some(format!("resp_{now_ms}")),
                created: state.now(),
                reasoning_index: -1,
                ..Self::default()
            };
        };
        Self {
            seq: obj.get("seq").and_then(as_integer).unwrap_or(0),
            started: obj.get("started").and_then(Value::as_bool).unwrap_or(false),
            response_id: obj
                .get("response_id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| Some(format!("resp_{}", state.now_ms()))),
            created: obj
                .get("created")
                .and_then(as_integer)
                .unwrap_or_else(|| state.now()),
            responses_usage: obj
                .get("responses_usage")
                .filter(|usage| !usage.is_null())
                .cloned(),
            completion_pending: obj
                .get("completion_pending")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            completed_sent: obj
                .get("completed_sent")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            reasoning_id: obj
                .get("reasoning_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            reasoning_index: obj
                .get("reasoning_index")
                .and_then(as_integer)
                .unwrap_or(-1),
            reasoning_buf: obj
                .get("reasoning_buf")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            reasoning_done: obj
                .get("reasoning_done")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            in_thinking: obj
                .get("in_thinking")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            msg_item_added: bool_map_from_json(obj.get("msg_item_added")),
            msg_content_added: bool_map_from_json(obj.get("msg_content_added")),
            msg_item_done: bool_map_from_json(obj.get("msg_item_done")),
            msg_text_buf: string_map_from_json(obj.get("msg_text_buf")),
            func_names: string_map_from_json(obj.get("func_names")),
            func_call_ids: string_map_from_json(obj.get("func_call_ids")),
            func_item_added: bool_map_from_json(obj.get("func_item_added")),
            func_args_buf: string_map_from_json(obj.get("func_args_buf")),
            func_item_done: bool_map_from_json(obj.get("func_item_done")),
            custom_tool_names: obj
                .get("custom_tool_names")
                .and_then(Value::as_array)
                .map(|names| {
                    names
                        .iter()
                        .filter_map(|name| name.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            completed_output_items: value_map_from_json(obj.get("completed_output_items")),
        }
    }

    fn save(&self, state: &mut ResponseState) {
        let mut obj = Map::new();
        obj.insert("seq".into(), json!(self.seq));
        obj.insert("started".into(), json!(self.started));
        if let Some(response_id) = &self.response_id {
            obj.insert("response_id".into(), json!(response_id));
        }
        obj.insert("created".into(), json!(self.created));
        if let Some(usage) = &self.responses_usage {
            obj.insert("responses_usage".into(), usage.clone());
        }
        obj.insert("completion_pending".into(), json!(self.completion_pending));
        obj.insert("completed_sent".into(), json!(self.completed_sent));
        if let Some(reasoning_id) = &self.reasoning_id {
            obj.insert("reasoning_id".into(), json!(reasoning_id));
        }
        obj.insert("reasoning_index".into(), json!(self.reasoning_index));
        obj.insert("reasoning_buf".into(), json!(self.reasoning_buf));
        obj.insert("reasoning_done".into(), json!(self.reasoning_done));
        obj.insert("in_thinking".into(), json!(self.in_thinking));
        obj.insert(
            "msg_item_added".into(),
            bool_map_to_json(&self.msg_item_added),
        );
        obj.insert(
            "msg_content_added".into(),
            bool_map_to_json(&self.msg_content_added),
        );
        obj.insert(
            "msg_item_done".into(),
            bool_map_to_json(&self.msg_item_done),
        );
        obj.insert(
            "msg_text_buf".into(),
            string_map_to_json(&self.msg_text_buf),
        );
        obj.insert("func_names".into(), string_map_to_json(&self.func_names));
        obj.insert(
            "func_call_ids".into(),
            string_map_to_json(&self.func_call_ids),
        );
        obj.insert(
            "func_item_added".into(),
            bool_map_to_json(&self.func_item_added),
        );
        obj.insert(
            "func_args_buf".into(),
            string_map_to_json(&self.func_args_buf),
        );
        obj.insert(
            "func_item_done".into(),
            bool_map_to_json(&self.func_item_done),
        );
        obj.insert(
            "custom_tool_names".into(),
            Value::Array(
                self.custom_tool_names
                    .iter()
                    .map(|name| json!(name))
                    .collect(),
            ),
        );
        obj.insert(
            "completed_output_items".into(),
            value_map_to_json(&self.completed_output_items),
        );
        state
            .scratch
            .insert(CHAT_TO_RESPONSES_KEY.into(), Value::Object(obj));
    }
}

fn emit(s: &mut ChatToResponsesState, events: &mut Vec<Value>, event_type: &str, mut data: Value) {
    s.seq += 1;
    if let Some(obj) = data.as_object_mut() {
        obj.insert("sequence_number".into(), json!(s.seq));
    }
    events.push(json!({ "event": event_type, "data": data }));
}

fn start_reasoning(s: &mut ChatToResponsesState, events: &mut Vec<Value>, idx: i64) {
    if s.reasoning_id.is_some() {
        return;
    }
    let reasoning_id = format!("rs_{}_{}", s.response_id.clone().unwrap_or_default(), idx);
    s.reasoning_id = Some(reasoning_id.clone());
    s.reasoning_index = idx;

    emit(
        s,
        events,
        "response.output_item.added",
        json!({
            "type": "response.output_item.added",
            "output_index": idx,
            "item": { "id": reasoning_id, "type": "reasoning", "summary": [] }
        }),
    );
    emit(
        s,
        events,
        "response.reasoning_summary_part.added",
        json!({
            "type": "response.reasoning_summary_part.added",
            "item_id": reasoning_id,
            "output_index": idx,
            "summary_index": 0,
            "part": { "type": "summary_text", "text": "" }
        }),
    );
}

fn emit_reasoning_delta(s: &mut ChatToResponsesState, events: &mut Vec<Value>, text: &str) {
    if text.is_empty() {
        return;
    }
    s.reasoning_buf.push_str(text);
    emit(
        s,
        events,
        "response.reasoning_summary_text.delta",
        json!({
            "type": "response.reasoning_summary_text.delta",
            "item_id": s.reasoning_id.clone().unwrap_or_default(),
            "output_index": s.reasoning_index,
            "summary_index": 0,
            "delta": text
        }),
    );
}

fn close_reasoning(s: &mut ChatToResponsesState, events: &mut Vec<Value>) {
    let Some(reasoning_id) = s.reasoning_id.clone() else {
        return;
    };
    if s.reasoning_done {
        return;
    }
    s.reasoning_done = true;
    let text = s.reasoning_buf.clone();

    emit(
        s,
        events,
        "response.reasoning_summary_text.done",
        json!({
            "type": "response.reasoning_summary_text.done",
            "item_id": reasoning_id,
            "output_index": s.reasoning_index,
            "summary_index": 0,
            "text": text
        }),
    );
    emit(
        s,
        events,
        "response.reasoning_summary_part.done",
        json!({
            "type": "response.reasoning_summary_part.done",
            "item_id": reasoning_id,
            "output_index": s.reasoning_index,
            "summary_index": 0,
            "part": { "type": "summary_text", "text": text }
        }),
    );

    let item = json!({
        "id": reasoning_id,
        "type": "reasoning",
        "summary": [{ "type": "summary_text", "text": text }]
    });
    emit(
        s,
        events,
        "response.output_item.done",
        json!({
            "type": "response.output_item.done",
            "output_index": s.reasoning_index,
            "item": item
        }),
    );
    record_completed_output_item(s, s.reasoning_index, item);
}

fn emit_text_content(
    s: &mut ChatToResponsesState,
    events: &mut Vec<Value>,
    idx: i64,
    content: &str,
) {
    let msg_id = format!("msg_{}_{}", s.response_id.clone().unwrap_or_default(), idx);
    if !s.msg_item_added.get(&idx).copied().unwrap_or(false) {
        s.msg_item_added.insert(idx, true);
        emit(
            s,
            events,
            "response.output_item.added",
            json!({
                "type": "response.output_item.added",
                "output_index": idx,
                "item": { "id": msg_id, "type": "message", "content": [], "role": "assistant" }
            }),
        );
    }
    if !s.msg_content_added.get(&idx).copied().unwrap_or(false) {
        s.msg_content_added.insert(idx, true);
        emit(
            s,
            events,
            "response.content_part.added",
            json!({
                "type": "response.content_part.added",
                "item_id": msg_id,
                "output_index": idx,
                "content_index": 0,
                "part": { "type": "output_text", "annotations": [], "logprobs": [], "text": "" }
            }),
        );
    }
    emit(
        s,
        events,
        "response.output_text.delta",
        json!({
            "type": "response.output_text.delta",
            "item_id": msg_id,
            "output_index": idx,
            "content_index": 0,
            "delta": content,
            "logprobs": []
        }),
    );
    s.msg_text_buf.entry(idx).or_default().push_str(content);
}

fn close_message(s: &mut ChatToResponsesState, events: &mut Vec<Value>, idx: i64) {
    if !s.msg_item_added.get(&idx).copied().unwrap_or(false) {
        return;
    }
    if s.msg_item_done.get(&idx).copied().unwrap_or(false) {
        return;
    }
    s.msg_item_done.insert(idx, true);
    let full_text = s.msg_text_buf.get(&idx).cloned().unwrap_or_default();
    let msg_id = format!("msg_{}_{}", s.response_id.clone().unwrap_or_default(), idx);

    emit(
        s,
        events,
        "response.output_text.done",
        json!({
            "type": "response.output_text.done",
            "item_id": msg_id,
            "output_index": idx,
            "content_index": 0,
            "text": full_text,
            "logprobs": []
        }),
    );
    emit(
        s,
        events,
        "response.content_part.done",
        json!({
            "type": "response.content_part.done",
            "item_id": msg_id,
            "output_index": idx,
            "content_index": 0,
            "part": { "type": "output_text", "annotations": [], "logprobs": [], "text": full_text }
        }),
    );

    let item = json!({
        "id": msg_id,
        "type": "message",
        "content": [{ "type": "output_text", "annotations": [], "logprobs": [], "text": full_text }],
        "role": "assistant"
    });
    emit(
        s,
        events,
        "response.output_item.done",
        json!({
            "type": "response.output_item.done",
            "output_index": idx,
            "item": item
        }),
    );
    record_completed_output_item(s, idx, item);
}

fn is_custom_tool(s: &ChatToResponsesState, name: Option<&str>) -> bool {
    name.is_some_and(|name| {
        !name.is_empty() && s.custom_tool_names.iter().any(|custom| custom == name)
    })
}

/// `extractCustomToolInput`: unwrap the Chat JSON wrapper around freeform input.
fn extract_custom_tool_input(arguments_text: &str) -> String {
    if let Ok(parsed) = serde_json::from_str::<Value>(arguments_text)
        && let Some(input) = parsed.get("input").and_then(Value::as_str)
    {
        return input.to_string();
    }
    arguments_text.to_string()
}

fn emit_tool_call(s: &mut ChatToResponsesState, events: &mut Vec<Value>, tc: &Value) {
    let tc_idx = tc.get("index").and_then(as_integer).unwrap_or(0);
    let new_call_id = tc.get("id").filter(|id| js_truthy(id)).map(js_string);
    let func_name = tc
        .get("function")
        .and_then(|function| function.get("name"))
        .filter(|name| js_truthy(name))
        .map(js_string);

    if let Some(name) = &func_name {
        s.func_names.insert(tc_idx, name.clone());
    }
    if let Some(call_id) = &new_call_id {
        s.func_call_ids.insert(tc_idx, call_id.clone());
    }

    // Wait for both the call id and the name before announcing the item: some
    // providers split them across chunks, and a custom tool announced as a
    // function_call can never be repaired afterwards.
    let call_id = s.func_call_ids.get(&tc_idx).cloned();
    let name = s.func_names.get(&tc_idx).cloned();
    if !s.func_item_added.get(&tc_idx).copied().unwrap_or(false)
        && let (Some(call_id), Some(name)) = (call_id, name.clone())
    {
        s.func_item_added.insert(tc_idx, true);
        let custom = is_custom_tool(s, Some(&name));
        let mut item = Map::new();
        item.insert(
            "id".into(),
            json!(format!("{}_{}", if custom { "ctc" } else { "fc" }, call_id)),
        );
        item.insert(
            "type".into(),
            json!(if custom {
                "custom_tool_call"
            } else {
                "function_call"
            }),
        );
        if custom {
            item.insert("input".into(), json!(""));
        } else {
            item.insert("arguments".into(), json!(""));
        }
        item.insert("call_id".into(), json!(call_id));
        item.insert("name".into(), json!(name));
        emit(
            s,
            events,
            "response.output_item.added",
            json!({
                "type": "response.output_item.added",
                "output_index": tc_idx,
                "item": Value::Object(item)
            }),
        );
    }

    s.func_args_buf.entry(tc_idx).or_default();

    if let Some(arguments) = tc
        .get("function")
        .and_then(|function| function.get("arguments"))
        .filter(|arguments| js_truthy(arguments))
    {
        let ref_call_id = s.func_call_ids.get(&tc_idx).cloned().or(new_call_id);
        let name = s.func_names.get(&tc_idx).cloned();
        if s.func_item_added.get(&tc_idx).copied().unwrap_or(false)
            && let Some(ref_call_id) = ref_call_id
            && !is_custom_tool(s, name.as_deref())
        {
            emit(
                s,
                events,
                "response.function_call_arguments.delta",
                json!({
                    "type": "response.function_call_arguments.delta",
                    "item_id": format!("fc_{ref_call_id}"),
                    "output_index": tc_idx,
                    "delta": arguments
                }),
            );
        }
        // Custom input is emitted once at close, after the JSON wrapper can be
        // parsed and unwrapped; streaming raw fragments would expose the wrapper.
        let text = js_string(arguments);
        s.func_args_buf.entry(tc_idx).or_default().push_str(&text);
    }
}

fn close_tool_call(s: &mut ChatToResponsesState, events: &mut Vec<Value>, idx: i64) {
    let Some(call_id) = s.func_call_ids.get(&idx).cloned() else {
        return;
    };
    if s.func_item_done.get(&idx).copied().unwrap_or(false) {
        return;
    }
    let args = s
        .func_args_buf
        .get(&idx)
        .filter(|args| !args.is_empty())
        .cloned()
        .unwrap_or_else(|| "{}".to_string());
    let name = s.func_names.get(&idx).cloned().unwrap_or_default();
    let custom = is_custom_tool(s, Some(&name));

    if custom {
        let input = extract_custom_tool_input(&args);
        emit(
            s,
            events,
            "response.custom_tool_call_input.delta",
            json!({
                "type": "response.custom_tool_call_input.delta",
                "item_id": format!("ctc_{call_id}"),
                "output_index": idx,
                "delta": input
            }),
        );
        emit(
            s,
            events,
            "response.custom_tool_call_input.done",
            json!({
                "type": "response.custom_tool_call_input.done",
                "item_id": format!("ctc_{call_id}"),
                "output_index": idx,
                "input": input
            }),
        );
    } else {
        emit(
            s,
            events,
            "response.function_call_arguments.done",
            json!({
                "type": "response.function_call_arguments.done",
                "item_id": format!("fc_{call_id}"),
                "output_index": idx,
                "arguments": args
            }),
        );
    }

    let mut item = Map::new();
    item.insert(
        "id".into(),
        json!(format!("{}_{}", if custom { "ctc" } else { "fc" }, call_id)),
    );
    item.insert(
        "type".into(),
        json!(if custom {
            "custom_tool_call"
        } else {
            "function_call"
        }),
    );
    if custom {
        item.insert("input".into(), json!(extract_custom_tool_input(&args)));
    } else {
        item.insert("arguments".into(), json!(args));
    }
    item.insert("call_id".into(), json!(call_id));
    item.insert("name".into(), json!(name));
    let item = Value::Object(item);

    emit(
        s,
        events,
        "response.output_item.done",
        json!({
            "type": "response.output_item.done",
            "output_index": idx,
            "item": item
        }),
    );
    record_completed_output_item(s, idx, item);
    s.func_item_done.insert(idx, true);
}

fn record_completed_output_item(s: &mut ChatToResponsesState, output_index: i64, item: Value) {
    s.completed_output_items.insert(output_index, item);
}

fn collect_completed_output_items(s: &ChatToResponsesState) -> Vec<Value> {
    s.completed_output_items.values().cloned().collect()
}

fn send_completed(s: &mut ChatToResponsesState, events: &mut Vec<Value>) {
    if s.completed_sent {
        return;
    }
    s.completed_sent = true;

    let mut response = Map::new();
    response.insert(
        "id".into(),
        json!(s.response_id.clone().unwrap_or_default()),
    );
    response.insert("object".into(), json!("response"));
    response.insert("created_at".into(), json!(s.created));
    response.insert("status".into(), json!("completed"));
    response.insert("background".into(), json!(false));
    response.insert("error".into(), Value::Null);
    response.insert(
        "output".into(),
        Value::Array(collect_completed_output_items(s)),
    );
    if let Some(usage) = &s.responses_usage {
        response.insert("usage".into(), usage.clone());
    }

    emit(
        s,
        events,
        "response.completed",
        json!({
            "type": "response.completed",
            "response": Value::Object(response)
        }),
    );
}

fn flush_events(s: &mut ChatToResponsesState) -> Vec<Value> {
    if s.completed_sent {
        return Vec::new();
    }
    let mut events = Vec::new();
    let message_indices: Vec<i64> = s.msg_item_added.keys().copied().collect();
    for index in message_indices {
        close_message(s, &mut events, index);
    }
    close_reasoning(s, &mut events);
    let call_indices: Vec<i64> = s.func_call_ids.keys().copied().collect();
    for index in call_indices {
        close_tool_call(s, &mut events, index);
    }
    send_completed(s, &mut events);
    events
}

/// `extractReasoningText`: reasoning_content → reasoning → reasoning_details[].
fn extract_reasoning_text(delta: &Value) -> String {
    if let Some(text) = delta
        .get("reasoning_content")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    {
        return text.to_string();
    }
    if let Some(text) = delta
        .get("reasoning")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    {
        return text.to_string();
    }
    if let Some(details) = delta.get("reasoning_details").and_then(Value::as_array) {
        return details
            .iter()
            .map(|detail| match detail {
                Value::String(text) => text.clone(),
                other => other
                    .get("text")
                    .filter(|text| js_truthy(text))
                    .map(js_string)
                    .or_else(|| {
                        other
                            .get("content")
                            .filter(|content| js_truthy(content))
                            .map(js_string)
                    })
                    .unwrap_or_default(),
            })
            .collect();
    }
    String::new()
}

/// OpenAI chunk → Responses API events.
pub fn openai_to_responses_response(chunk: &Value, state: &mut ResponseState) -> Vec<Value> {
    let mut s = ChatToResponsesState::load(state);
    let out = translate_chat_chunk(chunk, &mut s, state);
    s.save(state);
    out
}

fn translate_chat_chunk(
    chunk: &Value,
    s: &mut ChatToResponsesState,
    state: &ResponseState,
) -> Vec<Value> {
    if chunk.is_null() {
        return flush_events(s);
    }

    let mut events: Vec<Value> = Vec::new();

    // Capture usage before the choices guard: OpenAI sends it in a trailer with
    // an empty choices array.
    if let Some(converted) = to_responses_usage(chunk.get("usage")) {
        s.responses_usage = Some(converted);
    }

    let choices = chunk.get("choices").and_then(Value::as_array);
    if choices.is_none_or(|choices| choices.is_empty()) {
        return if s.completion_pending && s.responses_usage.is_some() {
            flush_events(s)
        } else {
            Vec::new()
        };
    }

    let Some(choice) = choices.and_then(|choices| choices.first()) else {
        return Vec::new();
    };
    let idx = choice.get("index").and_then(as_integer).unwrap_or(0);
    let empty = Value::Null;
    let delta = choice
        .get("delta")
        .filter(|delta| delta.is_object())
        .unwrap_or(&empty);

    if !s.started {
        s.started = true;
        if let Some(id) = chunk.get("id").filter(|id| js_truthy(id)) {
            s.response_id = Some(format!("resp_{}", js_string(id)));
        }
        let response_id = s.response_id.clone().unwrap_or_default();

        emit(
            s,
            &mut events,
            "response.created",
            json!({
                "type": "response.created",
                "response": {
                    "id": response_id,
                    "object": "response",
                    "created_at": s.created,
                    "status": "in_progress",
                    "background": false,
                    "error": null,
                    "output": []
                }
            }),
        );
        emit(
            s,
            &mut events,
            "response.in_progress",
            json!({
                "type": "response.in_progress",
                "response": {
                    "id": response_id,
                    "object": "response",
                    "created_at": s.created,
                    "status": "in_progress"
                }
            }),
        );
    }

    // Reasoning across vendor shapes (reasoning_content / reasoning / details).
    let reasoning_text = extract_reasoning_text(delta);
    if !reasoning_text.is_empty() {
        start_reasoning(s, &mut events, idx);
        emit_reasoning_delta(s, &mut events, &reasoning_text);
    }

    if let Some(content) = delta.get("content").filter(|content| js_truthy(content))
        && let Some(mut content) = content.as_str().map(str::to_string)
    {
        if content.contains(THINK_OPEN) {
            s.in_thinking = true;
            content = content.replacen(THINK_OPEN, "", 1);
            start_reasoning(s, &mut events, idx);
        }

        if content.contains(THINK_CLOSE) {
            let mut parts = content.splitn(2, THINK_CLOSE);
            let think_part = parts.next().unwrap_or_default();
            let text_part = parts.next().unwrap_or_default();
            if !think_part.is_empty() {
                emit_reasoning_delta(s, &mut events, think_part);
            }
            close_reasoning(s, &mut events);
            s.in_thinking = false;
            content = text_part.to_string();
        }

        if s.in_thinking && !content.is_empty() {
            emit_reasoning_delta(s, &mut events, &content);
            return events;
        }

        if !content.is_empty() {
            // The answer starts, so thinking is over. Upstreams that report
            // reasoning via reasoning_content never emit the closing tag.
            close_reasoning(s, &mut events);
            emit_text_content(s, &mut events, idx, &content);
        }
    }

    // An empty tool_calls array is truthy but has no calls: the JS guard checks
    // `.length`, so nothing is closed for it either.
    if let Some(calls) = delta.get("tool_calls").filter(|calls| js_truthy(calls))
        && let Some(calls) = calls.as_array().filter(|calls| !calls.is_empty())
    {
        close_reasoning(s, &mut events);
        close_message(s, &mut events, idx);
        for call in calls {
            emit_tool_call(s, &mut events, call);
        }
    }

    if choice
        .get("finish_reason")
        .filter(|reason| js_truthy(reason))
        .is_some()
    {
        let message_indices: Vec<i64> = s.msg_item_added.keys().copied().collect();
        for index in message_indices {
            close_message(s, &mut events, index);
        }
        close_reasoning(s, &mut events);
        let call_indices: Vec<i64> = s.func_call_ids.keys().copied().collect();
        for index in call_indices {
            close_tool_call(s, &mut events, index);
        }
        // Only the direct openai → openai-responses route also sees the
        // terminal null chunk; on a pivot the terminal completion has to be
        // sent here or it would never be sent at all.
        if s.responses_usage.is_some() || !has_target_openai(state) {
            send_completed(s, &mut events);
        } else {
            s.completion_pending = true;
        }
    }

    events
}

// ---------------------------------------------------------------------------
// Responses API events → OpenAI Chat Completions chunks
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct ResponsesToChatState {
    started: bool,
    chat_id: Option<String>,
    created: i64,
    current_tool_call_id: Option<String>,
    tool_chat_index: BTreeMap<String, i64>,
    args_emitted: BTreeSet<i64>,
    error: Option<Value>,
}

impl ResponsesToChatState {
    fn load(state: &ResponseState) -> Self {
        let Some(obj) = state
            .scratch
            .get(RESPONSES_TO_CHAT_KEY)
            .and_then(Value::as_object)
        else {
            return Self::default();
        };
        Self {
            started: obj.get("started").and_then(Value::as_bool).unwrap_or(false),
            chat_id: obj
                .get("chat_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            created: obj.get("created").and_then(as_integer).unwrap_or(0),
            current_tool_call_id: obj
                .get("current_tool_call_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            tool_chat_index: str_index_map_from_json(obj.get("tool_chat_index")),
            args_emitted: index_set_from_json(obj.get("args_emitted")),
            error: obj.get("error").filter(|error| !error.is_null()).cloned(),
        }
    }

    fn save(&self, state: &mut ResponseState) {
        let mut obj = Map::new();
        obj.insert("started".into(), json!(self.started));
        if let Some(chat_id) = &self.chat_id {
            obj.insert("chat_id".into(), json!(chat_id));
        }
        obj.insert("created".into(), json!(self.created));
        if let Some(call_id) = &self.current_tool_call_id {
            obj.insert("current_tool_call_id".into(), json!(call_id));
        }
        obj.insert(
            "tool_chat_index".into(),
            str_index_map_to_json(&self.tool_chat_index),
        );
        obj.insert("args_emitted".into(), index_set_to_json(&self.args_emitted));
        if let Some(error) = &self.error {
            obj.insert("error".into(), error.clone());
        }
        state
            .scratch
            .insert(RESPONSES_TO_CHAT_KEY.into(), Value::Object(obj));
    }
}

fn model_name(state: &ResponseState) -> String {
    state
        .model
        .clone()
        .filter(|model| !model.is_empty())
        .unwrap_or_else(|| MODEL_FALLBACK.to_string())
}

fn chat_chunk(rs: &ResponsesToChatState, state: &ResponseState, delta: Value) -> Value {
    build_chunk_raw(
        &rs.chat_id.clone().unwrap_or_default(),
        rs.created,
        &model_name(state),
        delta,
        None,
    )
}

fn compute_finish_reason(state: &ResponseState, rs: &ResponsesToChatState) -> String {
    if state.tool_call_index > 0
        || rs
            .current_tool_call_id
            .as_ref()
            .is_some_and(|call_id| !call_id.is_empty())
    {
        OPENAI_FINISH_TOOL_CALLS.to_string()
    } else {
        OPENAI_FINISH_STOP.to_string()
    }
}

/// `Math.max(0, (state.toolCallIndex || 1) - 1)`: newest call index, floored at 0.
fn last_tool_index(state: &ResponseState) -> i64 {
    let base = if state.tool_call_index == 0 {
        1
    } else {
        state.tool_call_index
    };
    (base as i64 - 1).max(0)
}

/// `usage.input_tokens || usage.prompt_tokens || 0` (and the output twin).
fn first_truthy_i64(value: &Value, keys: &[&str]) -> i64 {
    keys.iter()
        .find_map(|key| {
            value
                .get(*key)
                .filter(|found| js_truthy(found))
                .map(|found| as_integer(found).unwrap_or(0))
        })
        .unwrap_or(0)
}

/// Responses API event → OpenAI chunk (zero or one element).
pub fn openai_responses_to_openai_response(chunk: &Value, state: &mut ResponseState) -> Vec<Value> {
    let mut rs = ResponsesToChatState::load(state);
    let out = translate_responses_event(chunk, &mut rs, state);
    rs.save(state);
    out
}

fn translate_responses_event(
    chunk: &Value,
    rs: &mut ResponsesToChatState,
    state: &mut ResponseState,
) -> Vec<Value> {
    if chunk.is_null() {
        if state.finish_reason_sent || !rs.started {
            return Vec::new();
        }
        let finish = compute_finish_reason(state, rs);
        state.finish_reason_sent = true;
        state.finish_reason = Some(finish.clone());

        let id = rs
            .chat_id
            .clone()
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| format!("chatcmpl-{}", state.now_ms()));
        let created = if rs.created != 0 {
            rs.created
        } else {
            state.now()
        };
        let mut final_chunk =
            build_chunk_raw(&id, created, &model_name(state), json!({}), Some(&finish));
        if let Some(usage) = state.usage.as_ref().filter(|usage| usage.is_object()) {
            final_chunk["usage"] = usage.clone();
        }
        return vec![final_chunk];
    }

    let event_type = chunk
        .get("type")
        .filter(|kind| js_truthy(kind))
        .or_else(|| chunk.get("event"))
        .map(js_string)
        .unwrap_or_default();
    let data = chunk
        .get("data")
        .filter(|data| js_truthy(data))
        .cloned()
        .unwrap_or_else(|| chunk.clone());

    if !rs.started {
        rs.started = true;
        rs.chat_id = Some(format!("chatcmpl-{}", state.now_ms()));
        rs.created = state.now();
        state.tool_call_index = 0;
        rs.current_tool_call_id = None;
    }

    if event_type == "response.output_text.delta" {
        let delta = data
            .get("delta")
            .filter(|delta| js_truthy(delta))
            .map(js_string)
            .unwrap_or_default();
        if delta.is_empty() {
            return Vec::new();
        }
        return vec![chat_chunk(rs, state, json!({ "content": delta }))];
    }

    if event_type == "response.output_text.done" {
        return Vec::new();
    }

    if event_type == "response.output_item.added"
        && let Some(item) = data.get("item")
        && matches!(
            item.get("type").and_then(Value::as_str),
            Some("function_call" | "custom_tool_call")
        )
    {
        let call_id = item
            .get("call_id")
            .filter(|call_id| js_truthy(call_id))
            .map(js_string)
            .unwrap_or_else(|| format!("call_{}", state.now_ms()));
        rs.current_tool_call_id = Some(call_id.clone());
        // The server item id is the correlator; stream position would merge
        // parallel calls whenever every added lands before any delta.
        let key = item
            .get("id")
            .filter(|id| js_truthy(id))
            .map(js_string)
            .or_else(|| {
                data.get("item_id")
                    .filter(|id| js_truthy(id))
                    .map(js_string)
            })
            .unwrap_or_else(|| call_id.clone());
        let index = match rs.tool_chat_index.get(&key) {
            Some(index) => *index,
            None => {
                let index = state.tool_call_index as i64;
                state.tool_call_index += 1;
                rs.tool_chat_index.insert(key, index);
                index
            }
        };
        let name = item
            .get("name")
            .filter(|name| js_truthy(name))
            .map(js_string)
            .unwrap_or_default();
        return vec![chat_chunk(
            rs,
            state,
            json!({
                "tool_calls": [{
                    "index": index,
                    "id": call_id,
                    "type": "function",
                    "function": { "name": name, "arguments": "" }
                }]
            }),
        )];
    }

    if event_type == "response.function_call_arguments.delta"
        || event_type == "response.custom_tool_call_input.delta"
    {
        let args_delta = data
            .get("delta")
            .filter(|delta| js_truthy(delta))
            .map(js_string)
            .unwrap_or_default();
        if args_delta.is_empty() {
            return Vec::new();
        }
        let known = data
            .get("item_id")
            .filter(|item_id| js_truthy(item_id))
            .map(js_string)
            .and_then(|key| rs.tool_chat_index.get(&key).copied());
        let index = known.unwrap_or_else(|| last_tool_index(state));
        rs.args_emitted.insert(index);
        return vec![chat_chunk(
            rs,
            state,
            json!({
                "tool_calls": [{ "index": index, "function": { "arguments": args_delta } }]
            }),
        )];
    }

    if event_type == "response.output_item.done"
        && let Some(item) = data.get("item")
        && matches!(
            item.get("type").and_then(Value::as_str),
            Some("function_call" | "custom_tool_call")
        )
    {
        let key = item
            .get("id")
            .filter(|id| js_truthy(id))
            .map(js_string)
            .or_else(|| {
                data.get("item_id")
                    .filter(|id| js_truthy(id))
                    .map(js_string)
            });
        let index = key
            .and_then(|key| rs.tool_chat_index.get(&key).copied())
            .unwrap_or_else(|| last_tool_index(state));
        // Some upstreams send complete arguments only here, with no deltas.
        if let Some(full_args) = item
            .get("arguments")
            .and_then(Value::as_str)
            .filter(|args| !args.is_empty())
            && !rs.args_emitted.contains(&index)
        {
            rs.args_emitted.insert(index);
            return vec![chat_chunk(
                rs,
                state,
                json!({
                    "tool_calls": [{
                        "index": index,
                        "function": { "arguments": full_args }
                    }]
                }),
            )];
        }
        return Vec::new();
    }

    if event_type == "response.completed" || event_type == "response.done" {
        if let Some(response_usage) = data
            .get("response")
            .and_then(|response| response.get("usage"))
            .filter(|usage| usage.is_object())
        {
            let input_tokens = first_truthy_i64(response_usage, &["input_tokens", "prompt_tokens"]);
            let output_tokens =
                first_truthy_i64(response_usage, &["output_tokens", "completion_tokens"]);
            // Responses input_tokens already includes cached_tokens.
            let cache_read_tokens = response_usage
                .get("input_tokens_details")
                .and_then(|details| details.get("cached_tokens"))
                .filter(|tokens| js_truthy(tokens))
                .and_then(as_integer)
                .or_else(|| {
                    response_usage
                        .get("cache_read_input_tokens")
                        .filter(|tokens| js_truthy(tokens))
                        .and_then(as_integer)
                })
                .unwrap_or(0);
            state.usage = Some(build_usage(
                input_tokens,
                output_tokens,
                input_tokens + output_tokens,
                cache_read_tokens,
                0,
                0,
            ));
        }

        if state.finish_reason_sent {
            return Vec::new();
        }
        let finish = compute_finish_reason(state, rs);
        state.finish_reason_sent = true;
        state.finish_reason = Some(finish.clone());

        let mut final_chunk = build_chunk_raw(
            &rs.chat_id.clone().unwrap_or_default(),
            rs.created,
            &model_name(state),
            json!({}),
            Some(&finish),
        );
        if let Some(usage) = state.usage.as_ref().filter(|usage| usage.is_object()) {
            final_chunk["usage"] = usage.clone();
        }
        return vec![final_chunk];
    }

    if event_type == "error" || event_type == "response.failed" {
        // `error` and `response.failed` arrive back-to-back: emit one chunk.
        if state.finish_reason_sent {
            return Vec::new();
        }
        let error = data
            .get("error")
            .filter(|error| js_truthy(error))
            .or_else(|| {
                data.get("response")
                    .and_then(|response| response.get("error"))
                    .filter(|error| js_truthy(error))
            });
        if let Some(error) = error {
            rs.error = Some(error.clone());
            state.finish_reason_sent = true;
            let message = error
                .get("message")
                .filter(|message| js_truthy(message))
                .map(js_string)
                .unwrap_or_else(|| serde_json::to_string(error).unwrap_or_default());
            let id = rs
                .chat_id
                .clone()
                .unwrap_or_else(|| format!("chatcmpl-{}", state.now_ms()));
            let created = if rs.created != 0 {
                rs.created
            } else {
                state.now()
            };
            return vec![build_chunk_raw(
                &id,
                created,
                &model_name(state),
                json!({ "content": format!("[Error] {message}") }),
                Some(OPENAI_FINISH_STOP),
            )];
        }
        return Vec::new();
    }

    if event_type == "response.reasoning_summary_text.delta" {
        let delta = data
            .get("delta")
            .filter(|delta| js_truthy(delta))
            .map(js_string)
            .unwrap_or_default();
        if delta.is_empty() {
            return Vec::new();
        }
        return vec![chat_chunk(rs, state, reasoning_delta(&delta))];
    }

    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> ResponseState {
        ResponseState {
            now_secs: Some(1_700_000_000),
            now_ms: Some(1_700_000_000_000),
            model: Some("gpt-5".into()),
            ..Default::default()
        }
    }

    fn event_names(events: &[Value]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|event| event.get("event").and_then(Value::as_str))
            .collect()
    }

    #[test]
    fn text_stream_emits_created_item_and_completion() {
        let mut s = state();
        let first = openai_to_responses_response(
            &json!({
                "id": "chatcmpl-abc",
                "model": "gpt-5",
                "choices": [{ "index": 0, "delta": { "content": "Hi" } }]
            }),
            &mut s,
        );
        assert_eq!(
            event_names(&first),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.content_part.added",
                "response.output_text.delta",
            ]
        );
        assert_eq!(
            first[0]["data"]["response"]["id"],
            json!("resp_chatcmpl-abc")
        );
        assert_eq!(
            first[0]["data"]["response"]["created_at"],
            json!(1_700_000_000)
        );
        assert_eq!(first[0]["data"]["sequence_number"], json!(1));
        assert_eq!(
            first[2]["data"]["item"]["id"],
            json!("msg_resp_chatcmpl-abc_0")
        );
        assert_eq!(first[4]["data"]["delta"], json!("Hi"));
        assert_eq!(first[4]["data"]["sequence_number"], json!(5));

        let finish = openai_to_responses_response(
            &json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }] }),
            &mut s,
        );
        assert_eq!(
            event_names(&finish),
            vec![
                "response.output_text.done",
                "response.content_part.done",
                "response.output_item.done",
                "response.completed",
            ]
        );
        assert_eq!(finish[0]["data"]["sequence_number"], json!(6));
        assert_eq!(finish[0]["data"]["text"], json!("Hi"));
        let completed = &finish[3]["data"]["response"];
        assert_eq!(completed["status"], json!("completed"));
        assert_eq!(completed["output"].as_array().map(Vec::len), Some(1));
        assert_eq!(completed["output"][0]["content"][0]["text"], json!("Hi"));
        // No usage was seen, so response.completed carries none.
        assert!(completed.get("usage").is_none());

        // A second null flush is inert once completion was sent.
        assert!(openai_to_responses_response(&Value::Null, &mut s).is_empty());
    }

    #[test]
    fn usage_trailer_flushes_a_deferred_completion() {
        let mut s = state();
        s.scratch.insert(TARGET_FORMAT_KEY.into(), json!("openai"));
        let open = openai_to_responses_response(
            &json!({
                "id": "abc",
                "choices": [{ "index": 0, "delta": { "content": "Hi" } }]
            }),
            &mut s,
        );
        assert_eq!(open.len(), 5);

        let finish = openai_to_responses_response(
            &json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }] }),
            &mut s,
        );
        // Deferred: item closes, but no response.completed yet.
        assert_eq!(
            event_names(&finish),
            vec![
                "response.output_text.done",
                "response.content_part.done",
                "response.output_item.done",
            ]
        );

        let trailer = openai_to_responses_response(
            &json!({
                "choices": [],
                "usage": { "prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14 }
            }),
            &mut s,
        );
        assert_eq!(event_names(&trailer), vec!["response.completed"]);
        let usage = &trailer[0]["data"]["response"]["usage"];
        assert_eq!(usage["input_tokens"], json!(10));
        assert_eq!(usage["output_tokens"], json!(4));
        assert_eq!(usage["total_tokens"], json!(14));
    }

    #[test]
    fn reasoning_content_produces_a_reasoning_item() {
        let mut s = state();
        let first = openai_to_responses_response(
            &json!({
                "id": "abc",
                "choices": [{ "index": 0, "delta": { "reasoning_content": "plan" } }]
            }),
            &mut s,
        );
        assert_eq!(
            event_names(&first),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.reasoning_summary_part.added",
                "response.reasoning_summary_text.delta",
            ]
        );
        assert_eq!(first[2]["data"]["item"]["type"], json!("reasoning"));
        assert_eq!(first[2]["data"]["item"]["id"], json!("rs_resp_abc_0"));
        assert_eq!(first[4]["data"]["delta"], json!("plan"));

        let text = openai_to_responses_response(
            &json!({
                "choices": [{ "index": 0, "delta": { "content": "answer" } }]
            }),
            &mut s,
        );
        assert_eq!(
            event_names(&text)[..3],
            [
                "response.reasoning_summary_text.done",
                "response.reasoning_summary_part.done",
                "response.output_item.done",
            ]
        );
        assert_eq!(text[0]["data"]["text"], json!("plan"));
        assert_eq!(text[3]["data"]["item"]["type"], json!("message"));
    }

    #[test]
    fn inline_think_tags_route_text_into_reasoning() {
        let mut s = state();
        let thinking = openai_to_responses_response(
            &json!({
                "id": "abc",
                "choices": [{ "index": 0, "delta": { "content": "a\u{3c}think\u{3e}secret" } }]
            }),
            &mut s,
        );
        // The whole remaining text stays in the thinking block and no message
        // item is started yet.
        assert_eq!(
            event_names(&thinking),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.reasoning_summary_part.added",
                "response.reasoning_summary_text.delta",
            ]
        );
        assert_eq!(thinking[4]["data"]["delta"], json!("asecret"));

        let answer = openai_to_responses_response(
            &json!({
                "choices": [{ "index": 0, "delta": { "content": "\u{3c}/think\u{3e}visible" } }]
            }),
            &mut s,
        );
        assert_eq!(
            event_names(&answer),
            vec![
                "response.reasoning_summary_text.done",
                "response.reasoning_summary_part.done",
                "response.output_item.done",
                "response.output_item.added",
                "response.content_part.added",
                "response.output_text.delta",
            ]
        );
        assert_eq!(answer[0]["data"]["text"], json!("asecret"));
        assert_eq!(answer[5]["data"]["delta"], json!("visible"));
    }

    #[test]
    fn tool_call_item_and_argument_deltas_are_streamed() {
        let mut s = state();
        let first = openai_to_responses_response(
            &json!({
                "id": "abc",
                "choices": [{ "index": 0, "delta": { "tool_calls": [{
                    "index": 0,
                    "id": "call_1",
                    "function": { "name": "get_weather", "arguments": "{\"city\":" }
                }] } }]
            }),
            &mut s,
        );
        assert_eq!(
            event_names(&first),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.function_call_arguments.delta",
            ]
        );
        assert_eq!(first[2]["data"]["item"]["id"], json!("fc_call_1"));
        assert_eq!(first[2]["data"]["item"]["type"], json!("function_call"));
        assert_eq!(first[3]["data"]["item_id"], json!("fc_call_1"));

        let second = openai_to_responses_response(
            &json!({
                "choices": [{ "index": 0, "delta": { "tool_calls": [{
                    "index": 0,
                    "function": { "arguments": "\"Paris\"}" }
                }] } }]
            }),
            &mut s,
        );
        assert_eq!(
            event_names(&second),
            vec!["response.function_call_arguments.delta"]
        );

        let finish = openai_to_responses_response(
            &json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }] }),
            &mut s,
        );
        assert_eq!(
            event_names(&finish),
            vec![
                "response.function_call_arguments.done",
                "response.output_item.done",
                "response.completed",
            ]
        );
        assert_eq!(
            finish[0]["data"]["arguments"],
            json!("{\"city\":\"Paris\"}")
        );
        let item = &finish[2]["data"]["response"]["output"][0];
        assert_eq!(item["type"], json!("function_call"));
        assert_eq!(item["arguments"], json!("{\"city\":\"Paris\"}"));
    }

    #[test]
    fn custom_tool_input_is_unwrapped_at_close() {
        let mut s = state();
        s.scratch.insert(
            CHAT_TO_RESPONSES_KEY.into(),
            json!({ "custom_tool_names": ["exec"] }),
        );
        let first = openai_to_responses_response(
            &json!({
                "id": "abc",
                "choices": [{ "index": 0, "delta": { "tool_calls": [{
                    "index": 0,
                    "id": "call_2",
                    "function": { "name": "exec", "arguments": "{\"input\":\"ls -la\"}" }
                }] } }]
            }),
            &mut s,
        );
        assert_eq!(
            event_names(&first),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
            ]
        );
        assert_eq!(first[2]["data"]["item"]["type"], json!("custom_tool_call"));
        assert_eq!(first[2]["data"]["item"]["input"], json!(""));

        let finish = openai_to_responses_response(
            &json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }] }),
            &mut s,
        );
        assert_eq!(
            event_names(&finish),
            vec![
                "response.custom_tool_call_input.delta",
                "response.custom_tool_call_input.done",
                "response.output_item.done",
                "response.completed",
            ]
        );
        assert_eq!(finish[0]["data"]["delta"], json!("ls -la"));
        assert_eq!(finish[2]["data"]["item"]["input"], json!("ls -la"));
    }

    #[test]
    fn null_flush_closes_open_items_without_a_finish_reason() {
        let mut s = state();
        openai_to_responses_response(
            &json!({
                "id": "abc",
                "choices": [{ "index": 0, "delta": { "content": "partial" } }]
            }),
            &mut s,
        );
        let flushed = openai_to_responses_response(&Value::Null, &mut s);
        assert_eq!(
            event_names(&flushed),
            vec![
                "response.output_text.done",
                "response.content_part.done",
                "response.output_item.done",
                "response.completed",
            ]
        );
        assert_eq!(flushed[0]["data"]["text"], json!("partial"));
    }

    #[test]
    fn text_delta_becomes_an_openai_chunk() {
        let mut s = state();
        let out = openai_responses_to_openai_response(
            &json!({
                "type": "response.output_text.delta",
                "data": { "delta": "Hi" }
            }),
            &mut s,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["id"], json!("chatcmpl-1700000000000"));
        assert_eq!(out[0]["object"], json!("chat.completion.chunk"));
        assert_eq!(out[0]["created"], json!(1_700_000_000));
        assert_eq!(out[0]["model"], json!("gpt-5"));
        assert_eq!(out[0]["choices"][0]["delta"]["content"], json!("Hi"));
        assert_eq!(out[0]["choices"][0]["finish_reason"], Value::Null);

        assert!(
            openai_responses_to_openai_response(
                &json!({ "type": "response.output_text.done", "data": { "text": "Hi" } }),
                &mut s
            )
            .is_empty()
        );
    }

    #[test]
    fn model_falls_back_to_unknown() {
        let mut s = ResponseState {
            now_secs: Some(1_700_000_000),
            ..Default::default()
        };
        let out = openai_responses_to_openai_response(
            &json!({ "event": "response.output_text.delta", "data": { "delta": "x" } }),
            &mut s,
        );
        assert_eq!(out[0]["model"], json!("unknown"));
    }

    #[test]
    fn tool_item_added_assigns_indices_and_deltas_route_by_item_id() {
        let mut s = state();
        let first = openai_responses_to_openai_response(
            &json!({
                "type": "response.output_item.added",
                "data": { "item": {
                    "id": "fc_1", "type": "function_call", "call_id": "call_a", "name": "alpha"
                } }
            }),
            &mut s,
        );
        assert_eq!(
            first[0]["choices"][0]["delta"]["tool_calls"][0]["index"],
            json!(0)
        );
        assert_eq!(
            first[0]["choices"][0]["delta"]["tool_calls"][0]["id"],
            json!("call_a")
        );
        assert_eq!(
            first[0]["choices"][0]["delta"]["tool_calls"][0]["function"]["name"],
            json!("alpha")
        );

        let second = openai_responses_to_openai_response(
            &json!({
                "type": "response.output_item.added",
                "data": { "item": {
                    "id": "fc_2", "type": "function_call", "call_id": "call_b", "name": "beta"
                } }
            }),
            &mut s,
        );
        assert_eq!(
            second[0]["choices"][0]["delta"]["tool_calls"][0]["index"],
            json!(1)
        );

        let delta = openai_responses_to_openai_response(
            &json!({
                "type": "response.function_call_arguments.delta",
                "data": { "item_id": "fc_2", "delta": "{\"x\"" }
            }),
            &mut s,
        );
        assert_eq!(
            delta[0]["choices"][0]["delta"]["tool_calls"][0]["index"],
            json!(1)
        );

        let routed = openai_responses_to_openai_response(
            &json!({
                "type": "response.function_call_arguments.delta",
                "data": { "item_id": "fc_1", "delta": "{}" }
            }),
            &mut s,
        );
        assert_eq!(
            routed[0]["choices"][0]["delta"]["tool_calls"][0]["index"],
            json!(0)
        );
    }

    #[test]
    fn done_without_deltas_emits_full_arguments_once() {
        let mut s = state();
        openai_responses_to_openai_response(
            &json!({
                "type": "response.output_item.added",
                "data": { "item": {
                    "id": "fc_9", "type": "function_call", "call_id": "call_9", "name": "f"
                } }
            }),
            &mut s,
        );
        let done = json!({
            "type": "response.output_item.done",
            "data": {
                "item_id": "fc_9",
                "item": { "id": "fc_9", "type": "function_call", "arguments": "{\"a\":1}" }
            }
        });
        let out = openai_responses_to_openai_response(&done, &mut s);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0]["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
            json!("{\"a\":1}")
        );
        assert!(openai_responses_to_openai_response(&done, &mut s).is_empty());
    }

    #[test]
    fn completed_event_sets_usage_and_finish_reason() {
        let mut s = state();
        let out = openai_responses_to_openai_response(
            &json!({
                "type": "response.completed",
                "data": { "response": {
                    "id": "resp_1",
                    "usage": {
                        "input_tokens": 10,
                        "output_tokens": 5,
                        "input_tokens_details": { "cached_tokens": 3 }
                    }
                } }
            }),
            &mut s,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["choices"][0]["finish_reason"], json!("stop"));
        assert_eq!(out[0]["usage"]["prompt_tokens"], json!(10));
        assert_eq!(out[0]["usage"]["completion_tokens"], json!(5));
        assert_eq!(out[0]["usage"]["total_tokens"], json!(15));
        assert_eq!(
            out[0]["usage"]["prompt_tokens_details"]["cached_tokens"],
            json!(3)
        );

        // The terminal null chunk has nothing left to say.
        assert!(openai_responses_to_openai_response(&Value::Null, &mut s).is_empty());
    }

    #[test]
    fn null_flush_reports_tool_calls() {
        let mut s = state();
        openai_responses_to_openai_response(
            &json!({
                "type": "response.output_item.added",
                "data": { "item": {
                    "id": "fc_1", "type": "function_call", "call_id": "call_a", "name": "alpha"
                } }
            }),
            &mut s,
        );
        let flushed = openai_responses_to_openai_response(&Value::Null, &mut s);
        assert_eq!(flushed.len(), 1);
        assert_eq!(
            flushed[0]["choices"][0]["finish_reason"],
            json!("tool_calls")
        );
        assert_eq!(flushed[0]["id"], json!("chatcmpl-1700000000000"));

        // Already finished: a second flush is inert.
        assert!(openai_responses_to_openai_response(&Value::Null, &mut s).is_empty());
    }

    #[test]
    fn error_events_become_one_error_chunk() {
        let mut s = state();
        let out = openai_responses_to_openai_response(
            &json!({ "type": "error", "error": { "message": "boom", "type": "invalid" } }),
            &mut s,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0]["choices"][0]["delta"]["content"],
            json!("[Error] boom")
        );
        assert_eq!(out[0]["choices"][0]["finish_reason"], json!("stop"));

        // response.failed right behind it must not duplicate the error.
        assert!(
            openai_responses_to_openai_response(
                &json!({ "type": "response.failed", "response": { "error": { "message": "boom" } } }),
                &mut s
            )
            .is_empty()
        );
    }

    #[test]
    fn reasoning_summary_delta_maps_to_reasoning_content() {
        let mut s = state();
        let out = openai_responses_to_openai_response(
            &json!({
                "type": "response.reasoning_summary_text.delta",
                "data": { "delta": "hmm" }
            }),
            &mut s,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0]["choices"][0]["delta"]["reasoning_content"],
            json!("hmm")
        );
        assert!(out[0]["choices"][0]["delta"].get("content").is_none());
    }

    #[test]
    fn empty_text_delta_is_dropped() {
        let mut s = state();
        assert!(
            openai_responses_to_openai_response(
                &json!({ "type": "response.output_text.delta", "data": {} }),
                &mut s
            )
            .is_empty()
        );
        // State still initialised: the eventual flush can finish the turn.
        let flushed = openai_responses_to_openai_response(&Value::Null, &mut s);
        assert_eq!(flushed[0]["choices"][0]["finish_reason"], json!("stop"));
    }
}
