use crate::concerns::json::js_truthy;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

static CONSTANTS_JSON: &str = include_str!("../../data/constants.json");

pub const KIRO_TOOL_RESULTS_PLACEHOLDER: &str = "Tool results provided.";
pub const KIRO_EMPTY_USER_PLACEHOLDER: &str = "continue";

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", default)]
struct RawConstantsRoot {
    kiro_constants: RawKiroConstants,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", default)]
pub(crate) struct RawKiroConstants {
    pub kiro_agentic_suffix: String,
    pub kiro_thinking_suffix: String,
    pub kiro_tool_name_max_length: usize,
    pub kiro_tool_description_max_length: usize,
    pub kiro_tool_id_max_length: usize,
    pub kiro_codewhisperer_target: String,
    pub kiro_default_profile_arns: HashMap<String, String>,
    pub kiro_default_profile_arn: String,
    pub kiro_thinking_budget_default: i64,
    pub kiro_agentic_system_prompt: String,
}

static KIRO_CONSTANTS: OnceLock<RawKiroConstants> = OnceLock::new();

pub(crate) fn kiro_constants() -> &'static RawKiroConstants {
    KIRO_CONSTANTS.get_or_init(|| {
        serde_json::from_str::<RawConstantsRoot>(CONSTANTS_JSON)
            .map(|r| r.kiro_constants)
            .unwrap_or_default()
    })
}

fn tool_name_max_len() -> usize {
    let n = kiro_constants().kiro_tool_name_max_length;
    if n == 0 { 64 } else { n }
}

fn tool_description_max_len() -> usize {
    let n = kiro_constants().kiro_tool_description_max_length;
    if n == 0 { 10237 } else { n }
}

fn tool_id_max_len() -> usize {
    let n = kiro_constants().kiro_tool_id_max_length;
    if n == 0 { 64 } else { n }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KiroRepairs {
    pub missing_results: usize,
    pub orphan_results: usize,
    pub invalid_tool_uses: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NormalizedKiroTools {
    pub specs: Vec<Value>,
    pub name_map: HashMap<String, String>,
    pub name_entries: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KiroValidation {
    pub valid: bool,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct CanonicalizeKiroInput<'a> {
    pub history: &'a [Value],
    pub current_message: Option<&'a Value>,
    pub model_id: &'a str,
    pub tool_specs: &'a [Value],
    pub name_map: &'a HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CanonicalizedKiroConversation {
    pub history: Vec<Value>,
    pub current_message: Value,
    pub repairs: KiroRepairs,
    pub valid: bool,
    pub errors: Vec<String>,
}

/// Placeholder content for a user turn with no text of its own (`kiroEmptyUserContent`).
pub fn kiro_empty_user_content(has_tool_results: bool) -> &'static str {
    if has_tool_results {
        KIRO_TOOL_RESULTS_PLACEHOLDER
    } else {
        KIRO_EMPTY_USER_PLACEHOLDER
    }
}

fn js_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn append_text(target: &mut Map<String, Value>, extra: &str) {
    if extra.is_empty() {
        return;
    }
    let existing = target
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("");
    let next = if existing.is_empty() {
        extra.to_string()
    } else {
        format!("{existing}\n\n{extra}")
    };
    target.insert("content".to_string(), Value::String(next));
}

fn trim_code_points(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

fn is_valid_tool_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn unique_name(raw_name: &str, index: usize, used_names: &mut HashSet<String>) -> String {
    let max_len = tool_name_max_len();
    let replaced: String = raw_name
        .trim()
        .chars()
        .map(|c| if is_valid_tool_char(c) { c } else { '_' })
        .collect();
    let cleaned = replaced.trim_matches('_');
    let fallback = format!("tool_{}", index + 1);
    let base_src = if cleaned.is_empty() {
        fallback.as_str()
    } else {
        cleaned
    };
    let base = trim_code_points(base_src, max_len);
    let mut candidate = base.clone();
    let mut suffix = 2usize;
    while used_names.contains(&candidate) {
        let tail = format!("_{suffix}");
        suffix += 1;
        let prefix_len = max_len.saturating_sub(tail.len());
        let prefix = trim_code_points(&base, prefix_len);
        candidate = format!("{prefix}{tail}");
    }
    used_names.insert(candidate.clone());
    candidate
}

fn clean_schema_value(value: &Value) -> Value {
    match value {
        Value::Array(arr) => Value::Array(arr.iter().map(clean_schema_value).collect()),
        Value::Object(obj) => {
            let mut cleaned = Map::with_capacity(obj.len());
            for (k, v) in obj {
                if k == "additionalProperties" {
                    continue;
                }
                if k == "required" && v.as_array().is_some_and(Vec::is_empty) {
                    continue;
                }
                cleaned.insert(k.clone(), clean_schema_value(v));
            }
            Value::Object(cleaned)
        }
        other => other.clone(),
    }
}

fn normalize_root_schema(schema: Option<&Value>) -> Value {
    let base = match schema {
        Some(v) if v.is_object() => clean_schema_value(v),
        _ => Value::Object(Map::new()),
    };
    let mut cleaned = match base {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    cleaned.insert("type".to_string(), Value::String("object".to_string()));
    if !cleaned.get("properties").is_some_and(Value::is_object) {
        cleaned.insert("properties".to_string(), Value::Object(Map::new()));
    }
    let valid_props: HashSet<String> = cleaned
        .get("properties")
        .and_then(Value::as_object)
        .map(|p| p.keys().cloned().collect())
        .unwrap_or_default();
    if let Some(req_arr) = cleaned.get("required").and_then(Value::as_array) {
        let mut seen = HashSet::new();
        let mut filtered = Vec::new();
        for item in req_arr {
            if let Some(name) = item.as_str()
                && valid_props.contains(name)
                && seen.insert(name.to_string())
            {
                filtered.push(Value::String(name.to_string()));
            }
        }
        if filtered.is_empty() {
            cleaned.remove("required");
        } else {
            cleaned.insert("required".to_string(), Value::Array(filtered));
        }
    }
    Value::Object(cleaned)
}

/// Normalize OpenAI- or Claude-shaped tool definitions into Kiro tool specs (`normalizeKiroToolSpecs`).
pub fn normalize_kiro_tool_specs(tools: &[Value]) -> NormalizedKiroTools {
    let mut specs = Vec::new();
    let mut name_map = HashMap::new();
    let mut name_entries = Vec::new();
    let mut used_names = HashSet::new();
    let desc_max = tool_description_max_len();

    for (index, tool) in tools.iter().enumerate() {
        let Some(tool_obj) = tool.as_object() else {
            continue;
        };
        let fn_obj = tool_obj.get("function").and_then(Value::as_object);
        let raw_name_val = fn_obj
            .and_then(|f| f.get("name"))
            .filter(|v| !v.is_null())
            .or_else(|| tool_obj.get("name"));
        let Some(raw_name) = raw_name_val.and_then(Value::as_str) else {
            continue;
        };
        if raw_name.trim().is_empty() {
            continue;
        }
        if name_map.contains_key(raw_name) {
            continue;
        }

        let name = unique_name(raw_name, index, &mut used_names);
        name_map.insert(raw_name.to_string(), name.clone());
        name_entries.push((raw_name.to_string(), name.clone()));

        let raw_desc_val = fn_obj
            .and_then(|f| f.get("description"))
            .filter(|v| !v.is_null())
            .or_else(|| tool_obj.get("description").filter(|v| !v.is_null()));
        let desc_str = match raw_desc_val {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            Some(Value::String(_)) | None => format!("Tool: {raw_name}"),
            Some(other) => {
                let s = js_text(Some(other));
                if s.is_empty() {
                    format!("Tool: {raw_name}")
                } else {
                    s
                }
            }
        };
        let description = trim_code_points(&desc_str, desc_max);

        let schema = fn_obj
            .and_then(|f| f.get("parameters"))
            .filter(|v| !v.is_null())
            .or_else(|| tool_obj.get("parameters").filter(|v| !v.is_null()))
            .or_else(|| tool_obj.get("input_schema").filter(|v| !v.is_null()));

        specs.push(json!({
            "toolSpecification": {
                "name": name,
                "description": description,
                "inputSchema": { "json": normalize_root_schema(schema) }
            }
        }));
    }

    NormalizedKiroTools {
        specs,
        name_map,
        name_entries,
    }
}

fn tool_call_text(name: Option<&str>, input: Option<&Value>) -> String {
    let n = name.filter(|s| !s.is_empty()).unwrap_or("unknown");
    let input_val = input.filter(|v| js_truthy(v));
    let args = match input_val {
        Some(v) => js_text(Some(v)),
        None => "{}".to_string(),
    };
    format!("[Tool call: {n}({args})]")
}

fn tool_result_text(tool_result: &Value) -> String {
    let content = match tool_result.get("content") {
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|part| {
                let inner = part
                    .get("text")
                    .filter(|v| !v.is_null())
                    .unwrap_or(part);
                js_text(Some(inner))
            })
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        other => js_text(other),
    };
    let err_suffix = if tool_result.get("status").and_then(Value::as_str) == Some("error") {
        " (error)"
    } else {
        ""
    };
    format!("[Tool result{err_suffix}: {content}]")
}

fn merge_user(target: &mut Map<String, Value>, source: &Map<String, Value>) {
    let extra = js_text(source.get("content"));
    append_text(target, &extra);

    if let Some(src_imgs) = source.get("images").and_then(Value::as_array)
        && !src_imgs.is_empty()
    {
        let mut merged = target
            .get("images")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        merged.extend(src_imgs.iter().cloned());
        target.insert("images".to_string(), Value::Array(merged));
    }

    if let Some(src_results) = source
        .get("userInputMessageContext")
        .and_then(|c| c.get("toolResults"))
        .and_then(Value::as_array)
        && !src_results.is_empty()
    {
        if !target
            .get("userInputMessageContext")
            .is_some_and(Value::is_object)
        {
            target.insert(
                "userInputMessageContext".to_string(),
                Value::Object(Map::new()),
            );
        }
        if let Some(ctx) = target
            .get_mut("userInputMessageContext")
            .and_then(Value::as_object_mut)
        {
            let mut merged = ctx
                .get("toolResults")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            merged.extend(src_results.iter().cloned());
            ctx.insert("toolResults".to_string(), Value::Array(merged));
        }
    }
}

fn merge_assistant(target: &mut Map<String, Value>, source: &Map<String, Value>) {
    let extra = js_text(source.get("content"));
    append_text(target, &extra);

    if let Some(src_uses) = source.get("toolUses").and_then(Value::as_array)
        && !src_uses.is_empty()
    {
        let mut merged = target
            .get("toolUses")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        merged.extend(src_uses.iter().cloned());
        target.insert("toolUses".to_string(), Value::Array(merged));
    }
}

fn normalize_turns(
    history: &[Value],
    current_message: Option<&Value>,
    model_id: &str,
) -> Vec<Value> {
    let mut raw_turns: Vec<&Value> = history.iter().collect();
    if let Some(cm) = current_message {
        raw_turns.push(cm);
    }

    let mut turns: Vec<Value> = Vec::new();
    for raw in raw_turns {
        let user_msg = raw.get("userInputMessage").filter(|v| js_truthy(v));
        let asst_msg = raw.get("assistantResponseMessage").filter(|v| js_truthy(v));
        let is_user = user_msg.is_some();
        let is_assistant = asst_msg.is_some();
        if is_user == is_assistant {
            continue;
        }

        if let Some(u) = user_msg {
            let mut u_cloned = u.clone();
            if let Some(prev_user) = turns
                .last_mut()
                .and_then(|p| p.get_mut("userInputMessage"))
                .and_then(Value::as_object_mut)
                && let Some(src_obj) = u_cloned.as_object()
            {
                merge_user(prev_user, src_obj);
                continue;
            }
            if !u_cloned.is_object() {
                u_cloned = Value::Object(Map::new());
            }
            turns.push(json!({ "userInputMessage": u_cloned }));
        } else if let Some(a) = asst_msg {
            let mut a_cloned = a.clone();
            if let Some(prev_asst) = turns
                .last_mut()
                .and_then(|p| p.get_mut("assistantResponseMessage"))
                .and_then(Value::as_object_mut)
                && let Some(src_obj) = a_cloned.as_object()
            {
                merge_assistant(prev_asst, src_obj);
                continue;
            }
            if !a_cloned.is_object() {
                a_cloned = Value::Object(Map::new());
            }
            turns.push(json!({ "assistantResponseMessage": a_cloned }));
        }
    }

    if turns
        .first()
        .and_then(|t| t.get("assistantResponseMessage"))
        .is_some_and(js_truthy)
    {
        turns.insert(
            0,
            json!({ "userInputMessage": { "content": "continue", "modelId": model_id } }),
        );
    }
    if turns.is_empty()
        || turns
            .last()
            .and_then(|t| t.get("assistantResponseMessage"))
            .is_some_and(js_truthy)
    {
        turns.push(json!({ "userInputMessage": { "content": "continue", "modelId": model_id } }));
    }

    for turn in &mut turns {
        if let Some(u) = turn.get_mut("userInputMessage").and_then(Value::as_object_mut) {
            let has_results = u
                .get("userInputMessageContext")
                .and_then(|c| c.get("toolResults"))
                .and_then(Value::as_array)
                .is_some_and(|r| !r.is_empty());
            let trimmed = js_text(u.get("content")).trim().to_string();
            let final_content = if trimmed.is_empty() {
                kiro_empty_user_content(has_results).to_string()
            } else {
                trimmed
            };
            u.insert("content".to_string(), Value::String(final_content));
            if !u.get("modelId").is_some_and(js_truthy) {
                u.insert("modelId".to_string(), Value::String(model_id.to_string()));
            }
            if let Some(ctx) = u
                .get_mut("userInputMessageContext")
                .and_then(Value::as_object_mut)
            {
                ctx.remove("tools");
            }
        } else if let Some(a) = turn
            .get_mut("assistantResponseMessage")
            .and_then(Value::as_object_mut)
        {
            let trimmed = js_text(a.get("content")).trim().to_string();
            let final_content = if trimmed.is_empty() {
                "...".to_string()
            } else {
                trimmed
            };
            a.insert("content".to_string(), Value::String(final_content));
        }
    }

    turns
}

fn raw_id(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_default()
}

fn reserve_tool_id(
    value: &str,
    turn_index: usize,
    call_index: usize,
    name: &str,
    used_ids: &mut HashSet<String>,
) -> String {
    let max_len = tool_id_max_len();
    let sanitized: String = value.chars().filter(|&c| is_valid_tool_char(c)).collect();
    let n = if name.is_empty() { "tool" } else { name };
    let generated = format!("call_msg{turn_index}_tc{call_index}_{n}");
    let base_src = if sanitized.is_empty() {
        generated.as_str()
    } else {
        sanitized.as_str()
    };
    let base = trim_code_points(base_src, max_len);
    let mut candidate = base.clone();
    let mut suffix = 2usize;
    while used_ids.contains(&candidate) {
        let tail = format!("_{suffix}");
        suffix += 1;
        let prefix_len = max_len.saturating_sub(tail.len());
        let prefix = trim_code_points(&base, prefix_len);
        candidate = format!("{prefix}{tail}");
    }
    used_ids.insert(candidate.clone());
    candidate
}

fn normalize_tool_input(input: Option<&Value>) -> Option<Value> {
    match input {
        None | Some(Value::Null) => Some(Value::Object(Map::new())),
        Some(Value::Object(_)) => input.cloned(),
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(v) if v.is_object() => Some(v),
            _ => None,
        },
        _ => None,
    }
}

fn normalize_tool_result(result: &Value) -> Value {
    let mut content: Vec<Value> = match result.get("content") {
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|part| {
                let inner = part
                    .get("text")
                    .filter(|v| !v.is_null())
                    .unwrap_or(part);
                json!({ "text": js_text(Some(inner)) })
            })
            .collect(),
        other => vec![json!({ "text": js_text(other) })],
    };
    if content.is_empty() {
        content.push(json!({ "text": "" }));
    }
    let status = if result.get("status").and_then(Value::as_str) == Some("error") {
        "error"
    } else {
        "success"
    };
    json!({
        "toolUseId": raw_id(result.get("toolUseId")),
        "status": status,
        "content": content
    })
}

fn flatten_results(user_message: &mut Map<String, Value>, results: &[Value]) {
    for res in results {
        append_text(user_message, &tool_result_text(res));
    }
}

fn clean_user_context(user_message: &mut Map<String, Value>) {
    let remove_ctx = match user_message
        .get_mut("userInputMessageContext")
        .and_then(Value::as_object_mut)
    {
        Some(ctx) => {
            if ctx
                .get("toolResults")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty)
            {
                ctx.remove("toolResults");
            }
            if ctx
                .get("tools")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty)
            {
                ctx.remove("tools");
            }
            ctx.is_empty()
        }
        None => false,
    };
    if remove_ctx {
        user_message.remove("userInputMessageContext");
    }
}

struct CallRecord {
    call_index: usize,
    key: String,
    mapped_name: String,
    raw_input: Option<Value>,
    normalized_input: Option<Value>,
    result: Option<Value>,
}

fn reconcile_tool_pair(
    assistant: &mut Map<String, Value>,
    user: &mut Map<String, Value>,
    turn_index: usize,
    name_map: &HashMap<String, String>,
    spec_names: &HashSet<String>,
    used_ids: &mut HashSet<String>,
    repairs: &mut KiroRepairs,
) {
    let calls = assistant
        .get("toolUses")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let results: Vec<Value> = user
        .get("userInputMessageContext")
        .and_then(|c| c.get("toolResults"))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(normalize_tool_result).collect())
        .unwrap_or_default();

    if calls.is_empty() {
        if !results.is_empty() {
            flatten_results(user, &results);
            repairs.orphan_results += results.len();
        }
        if let Some(ctx) = user
            .get_mut("userInputMessageContext")
            .and_then(Value::as_object_mut)
        {
            ctx.remove("toolResults");
        }
        clean_user_context(user);
        return;
    }

    let mut call_queues: HashMap<String, Vec<usize>> = HashMap::new();
    let mut call_records: Vec<CallRecord> = Vec::with_capacity(calls.len());

    for (call_index, call) in calls.iter().enumerate() {
        let key = raw_id(call.get("toolUseId"));
        let raw_name = call.get("name").and_then(Value::as_str).unwrap_or("");
        let mapped_name = name_map
            .get(raw_name)
            .cloned()
            .unwrap_or_else(|| raw_name.to_string());
        let raw_input = call.get("input").cloned();
        let normalized_input = normalize_tool_input(raw_input.as_ref());
        call_queues
            .entry(key.clone())
            .or_default()
            .push(call_index);
        call_records.push(CallRecord {
            call_index,
            key,
            mapped_name,
            raw_input,
            normalized_input,
            result: None,
        });
    }

    let mut orphan_results = Vec::new();
    for res in results {
        let res_id = raw_id(res.get("toolUseId"));
        let matched_idx = call_queues.get(&res_id).and_then(|queue| {
            queue
                .iter()
                .copied()
                .find(|&idx| call_records.get(idx).is_some_and(|r| r.result.is_none()))
        });
        if let Some(idx) = matched_idx
            && let Some(rec) = call_records.get_mut(idx)
        {
            rec.result = Some(res);
        } else {
            orphan_results.push(res);
        }
    }

    let mut kept_calls = Vec::new();
    let mut kept_results = Vec::new();

    for rec in call_records {
        let has_spec = !rec.mapped_name.is_empty() && spec_names.contains(&rec.mapped_name);
        let valid = rec.result.is_some() && has_spec && rec.normalized_input.is_some();
        if !valid {
            let line = tool_call_text(Some(&rec.mapped_name), rec.raw_input.as_ref());
            append_text(assistant, &line);
            if rec.result.is_none() {
                repairs.missing_results += 1;
            }
            if !(has_spec && rec.normalized_input.is_some()) {
                repairs.invalid_tool_uses += 1;
            }
            if let Some(res) = rec.result {
                flatten_results(user, &[res]);
                repairs.orphan_results += 1;
            }
            continue;
        }

        let tool_use_id = reserve_tool_id(
            &rec.key,
            turn_index,
            rec.call_index,
            &rec.mapped_name,
            used_ids,
        );
        let input_val = rec.normalized_input.unwrap_or_else(|| json!({}));
        kept_calls.push(json!({
            "toolUseId": tool_use_id,
            "name": rec.mapped_name,
            "input": input_val
        }));
        if let Some(mut res) = rec.result {
            if let Some(res_obj) = res.as_object_mut() {
                res_obj.insert("toolUseId".to_string(), Value::String(tool_use_id));
            }
            kept_results.push(res);
        }
    }

    if !orphan_results.is_empty() {
        flatten_results(user, &orphan_results);
        repairs.orphan_results += orphan_results.len();
    }

    if kept_calls.is_empty() {
        assistant.remove("toolUses");
    } else {
        assistant.insert("toolUses".to_string(), Value::Array(kept_calls));
    }

    if !user
        .get("userInputMessageContext")
        .is_some_and(Value::is_object)
    {
        user.insert(
            "userInputMessageContext".to_string(),
            Value::Object(Map::new()),
        );
    }
    if let Some(ctx) = user
        .get_mut("userInputMessageContext")
        .and_then(Value::as_object_mut)
    {
        if kept_results.is_empty() {
            ctx.remove("toolResults");
        } else {
            ctx.insert("toolResults".to_string(), Value::Array(kept_results));
        }
    }
    clean_user_context(user);
}

/// Validate the final Kiro wire conversation without mutating it (`validateKiroConversation`).
pub fn validate_kiro_conversation(
    history: &[Value],
    current_message: &Value,
    tool_specs: &[Value],
) -> KiroValidation {
    let mut errors = Vec::new();
    let mut turns: Vec<&Value> = history.iter().filter(|v| js_truthy(v)).collect();
    if js_truthy(current_message) {
        turns.push(current_message);
    }

    let spec_names: HashSet<&str> = tool_specs
        .iter()
        .filter_map(|spec| {
            spec.get("toolSpecification")
                .and_then(|ts| ts.get("name"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .collect();
    let mut used_ids: HashSet<String> = HashSet::new();

    for (index, turn) in turns.iter().enumerate() {
        let expected_user = index % 2 == 0;
        let is_user = turn.get("userInputMessage").is_some_and(js_truthy);
        if is_user != expected_user {
            errors.push(format!("role:{index}"));
        }
        if !is_user {
            let calls: Vec<&Value> = turn
                .get("assistantResponseMessage")
                .and_then(|a| a.get("toolUses"))
                .and_then(Value::as_array)
                .map(|arr| arr.iter().collect())
                .unwrap_or_default();
            let results: Vec<&Value> = turns
                .get(index + 1)
                .and_then(|next| next.get("userInputMessage"))
                .and_then(|u| u.get("userInputMessageContext"))
                .and_then(|c| c.get("toolResults"))
                .and_then(Value::as_array)
                .map(|arr| arr.iter().collect())
                .unwrap_or_default();

            let result_ids: HashSet<&str> = results
                .iter()
                .filter_map(|r| r.get("toolUseId").and_then(Value::as_str))
                .collect();
            let any_missing = calls.iter().any(|c| {
                c.get("toolUseId")
                    .and_then(Value::as_str)
                    .is_none_or(|id| !result_ids.contains(id))
            });
            if calls.len() != results.len() || any_missing {
                errors.push(format!("pair:{index}"));
            }

            for call in calls {
                let id_str = call.get("toolUseId").and_then(Value::as_str).unwrap_or("");
                if id_str.is_empty() || used_ids.contains(id_str) {
                    errors.push(format!("id:{index}"));
                }
                if !id_str.is_empty() {
                    used_ids.insert(id_str.to_string());
                }
                let call_name = call.get("name").and_then(Value::as_str).unwrap_or("");
                if !spec_names.contains(call_name) {
                    errors.push(format!("spec:{index}"));
                }
            }
        } else if index == 0 {
            let has_leading_results = turn
                .get("userInputMessage")
                .and_then(|u| u.get("userInputMessageContext"))
                .and_then(|c| c.get("toolResults"))
                .and_then(Value::as_array)
                .is_some_and(|r| !r.is_empty());
            if has_leading_results {
                errors.push("orphan:0".to_string());
            }
        }
    }

    let current_has_content = current_message
        .get("userInputMessage")
        .and_then(|u| u.get("content"))
        .is_some_and(js_truthy);
    if !current_has_content {
        errors.push("current".to_string());
    }

    KiroValidation {
        valid: errors.is_empty(),
        errors,
    }
}

fn flatten_all_structured_tools(turns: &mut [Value], repairs: &mut KiroRepairs) {
    for turn in turns {
        if let Some(asst) = turn
            .get_mut("assistantResponseMessage")
            .and_then(Value::as_object_mut)
            && let Some(Value::Array(calls)) = asst.remove("toolUses")
            && !calls.is_empty()
        {
            for call in &calls {
                let name = call.get("name").and_then(Value::as_str);
                let input = call.get("input");
                append_text(asst, &tool_call_text(name, input));
            }
            repairs.invalid_tool_uses += calls.len();
        }
        if let Some(user) = turn
            .get_mut("userInputMessage")
            .and_then(Value::as_object_mut)
        {
            let removed_results = user
                .get_mut("userInputMessageContext")
                .and_then(Value::as_object_mut)
                .and_then(|ctx| ctx.remove("toolResults"));
            if let Some(Value::Array(results)) = removed_results
                && !results.is_empty()
            {
                flatten_results(user, &results);
                repairs.orphan_results += results.len();
            }
            clean_user_context(user);
        }
    }
}

/// Produce a strict Kiro conversation (`canonicalizeKiroConversation`).
pub fn canonicalize_kiro_conversation(
    input: CanonicalizeKiroInput<'_>,
) -> CanonicalizedKiroConversation {
    let mut turns = normalize_turns(input.history, input.current_message, input.model_id);
    let mut repairs = KiroRepairs::default();
    let spec_names: HashSet<String> = input
        .tool_specs
        .iter()
        .filter_map(|spec| {
            spec.get("toolSpecification")
                .and_then(|ts| ts.get("name"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .collect();
    let mut used_ids = HashSet::new();

    let turns_len = turns.len();
    let mut index = 0usize;
    while index < turns_len {
        if index == 0
            && let Some(user) = turns[0]
                .get_mut("userInputMessage")
                .and_then(Value::as_object_mut)
        {
            let leading = user
                .get_mut("userInputMessageContext")
                .and_then(Value::as_object_mut)
                .and_then(|ctx| ctx.remove("toolResults"));
            if let Some(Value::Array(leading_results)) = leading
                && !leading_results.is_empty()
            {
                flatten_results(user, &leading_results);
                repairs.orphan_results += leading_results.len();
            }
            clean_user_context(user);
        }

        if index + 2 < turns_len {
            let (left, right) = turns.split_at_mut(index + 2);
            if let Some(assistant) = left[index + 1]
                .get_mut("assistantResponseMessage")
                .and_then(Value::as_object_mut)
                && let Some(next_user) = right[0]
                    .get_mut("userInputMessage")
                    .and_then(Value::as_object_mut)
            {
                reconcile_tool_pair(
                    assistant,
                    next_user,
                    index + 1,
                    input.name_map,
                    &spec_names,
                    &mut used_ids,
                    &mut repairs,
                );
            }
        }
        index += 2;
    }

    if let Some(final_current) = turns
        .last_mut()
        .and_then(|t| t.get_mut("userInputMessage"))
        .and_then(Value::as_object_mut)
    {
        if !final_current
            .get("userInputMessageContext")
            .is_some_and(Value::is_object)
        {
            final_current.insert(
                "userInputMessageContext".to_string(),
                Value::Object(Map::new()),
            );
        }
        if !input.tool_specs.is_empty()
            && let Some(ctx) = final_current
                .get_mut("userInputMessageContext")
                .and_then(Value::as_object_mut)
        {
            ctx.insert(
                "tools".to_string(),
                Value::Array(input.tool_specs.to_vec()),
            );
        }
        clean_user_context(final_current);
    }

    let split_idx = turns.len().saturating_sub(1);
    let mut validation = validate_kiro_conversation(
        &turns[..split_idx],
        turns.last().unwrap_or(&Value::Null),
        input.tool_specs,
    );
    if !validation.valid {
        flatten_all_structured_tools(&mut turns, &mut repairs);
        validation = validate_kiro_conversation(
            &turns[..split_idx],
            turns.last().unwrap_or(&Value::Null),
            input.tool_specs,
        );
    }

    let final_current = turns.pop().unwrap_or(Value::Null);
    CanonicalizedKiroConversation {
        history: turns,
        current_message: final_current,
        repairs,
        valid: validation.valid,
        errors: validation.errors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(content: &str, tool_results: Vec<Value>) -> Value {
        if tool_results.is_empty() {
            json!({ "userInputMessage": { "content": content, "modelId": "claude-opus-5" } })
        } else {
            json!({
                "userInputMessage": {
                    "content": content,
                    "modelId": "claude-opus-5",
                    "userInputMessageContext": { "toolResults": tool_results }
                }
            })
        }
    }

    fn assistant(content: &str, tool_uses: Vec<Value>) -> Value {
        if tool_uses.is_empty() {
            json!({ "assistantResponseMessage": { "content": content } })
        } else {
            json!({ "assistantResponseMessage": { "content": content, "toolUses": tool_uses } })
        }
    }

    fn result(tool_use_id: &str, text: &str) -> Value {
        json!({ "toolUseId": tool_use_id, "status": "success", "content": [{ "text": text }] })
    }

    #[test]
    fn normalize_kiro_tool_specs_preserves_mcp_underscores_sanitizes_collisions_and_cleans_schema() {
        let long_desc = "x".repeat(11_000);
        let tools = vec![
            json!({ "name": "mcp__gitea__search_repos", "description": "Search Gitea" }),
            json!({
                "type": "function",
                "function": {
                    "name": "my.tool/search",
                    "description": long_desc,
                    "parameters": {
                        "additionalProperties": false,
                        "properties": {
                            "q": { "type": "string", "additionalProperties": true },
                            "nested": { "type": "object", "required": [] }
                        },
                        "required": ["q", "missing_field"]
                    }
                }
            }),
            json!({ "name": "my_tool_search", "description": "" }),
        ];

        let norm = normalize_kiro_tool_specs(&tools);
        assert_eq!(norm.specs.len(), 3);
        assert_eq!(
            norm.name_map
                .get("mcp__gitea__search_repos")
                .map(String::as_str),
            Some("mcp__gitea__search_repos")
        );
        assert_eq!(
            norm.name_map.get("my.tool/search").map(String::as_str),
            Some("my_tool_search")
        );
        assert_eq!(
            norm.name_map.get("my_tool_search").map(String::as_str),
            Some("my_tool_search_2")
        );

        let spec1 = &norm.specs[1]["toolSpecification"];
        assert_eq!(
            spec1["description"].as_str().map(|s| s.chars().count()),
            Some(10237)
        );
        let schema_str = serde_json::to_string(&spec1["inputSchema"]["json"]).unwrap_or_default();
        assert!(!schema_str.contains("additionalProperties"));
        assert_eq!(spec1["inputSchema"]["json"]["required"], json!(["q"]));

        // Empty description falls back to "Tool: <rawName>"
        assert_eq!(
            norm.specs[2]["toolSpecification"]["description"],
            json!("Tool: my_tool_search")
        );
    }

    #[test]
    fn canonicalize_folds_orphaned_results_and_repairs_partial_parallel_calls() {
        let tools = vec![
            json!({ "name": "first", "input_schema": { "type": "object", "properties": {} } }),
            json!({ "name": "second", "input_schema": { "type": "object", "properties": {} } }),
        ];
        let norm = normalize_kiro_tool_specs(&tools);

        // Partial parallel call: t1 answered, t2 missing result -> t1 kept, t2 flattened
        let cur_partial = user("continue", vec![result("t1", "one")]);
        let canon = canonicalize_kiro_conversation(CanonicalizeKiroInput {
            history: &[
                user("start", vec![]),
                assistant(
                    "run",
                    vec![
                        json!({ "toolUseId": "t1", "name": "first", "input": {} }),
                        json!({ "toolUseId": "t2", "name": "second", "input": {} }),
                    ],
                ),
            ],
            current_message: Some(&cur_partial),
            model_id: "claude-opus-5",
            tool_specs: &norm.specs,
            name_map: &norm.name_map,
        });
        assert!(canon.valid);
        assert_eq!(canon.repairs.missing_results, 1);
        assert_eq!(
            canon.history[1]["assistantResponseMessage"]["toolUses"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );
        assert!(
            canon.history[1]["assistantResponseMessage"]["content"]
                .as_str()
                .is_some_and(|s| s.contains("[Tool call: second("))
        );

        // Orphaned tool_result on turn 0 folded into user text
        let cur_orphan = user("now", vec![]);
        let canon_orphan = canonicalize_kiro_conversation(CanonicalizeKiroInput {
            history: &[user("start", vec![result("ghost", "salvage me")])],
            current_message: Some(&cur_orphan),
            model_id: "claude-opus-5",
            tool_specs: &norm.specs,
            name_map: &norm.name_map,
        });
        assert!(canon_orphan.valid);
        assert_eq!(canon_orphan.repairs.orphan_results, 1);
        assert!(
            canon_orphan.current_message["userInputMessage"]["content"]
                .as_str()
                .is_some_and(|s| s.contains("salvage me"))
        );
    }

    #[test]
    fn canonicalize_runs_second_chance_repair_and_reports_invalid_when_unfixable() {
        // Without tool_specs, structured tool turns get flattened by second-chance repair
        let cur = user("", vec![result("t1", "one")]);
        let canon = canonicalize_kiro_conversation(CanonicalizeKiroInput {
            history: &[
                user("start", vec![]),
                assistant(
                    "run",
                    vec![json!({ "toolUseId": "t1", "name": "first", "input": {} })],
                ),
            ],
            current_message: Some(&cur),
            model_id: "claude-opus-5",
            tool_specs: &[],
            name_map: &HashMap::new(),
        });
        assert!(canon.valid);
        assert_eq!(
            canon.current_message["userInputMessage"]["content"],
            json!("Tool results provided.\n\n[Tool result: one]")
        );

        // Placeholder helper check
        assert_eq!(kiro_empty_user_content(true), "Tool results provided.");
        assert_eq!(kiro_empty_user_content(false), "continue");

        // validate_kiro_conversation rejects non-alternating/empty current turn
        let bad_cur = json!({ "userInputMessage": { "content": "" } });
        let v = validate_kiro_conversation(&[], &bad_cur, &[]);
        assert!(!v.valid);
        assert!(v.errors.contains(&"current".to_string()));
    }

    #[test]
    fn canonicalize_handles_duplicate_ids_malformed_input_trailing_assistant_and_30_calls() {
        // Duplicate IDs remapped together with their adjacent results
        let tools2 = vec![
            json!({ "name": "first", "input_schema": { "type": "object", "properties": {} } }),
            json!({ "name": "second", "input_schema": { "type": "object", "properties": {} } }),
        ];
        let norm2 = normalize_kiro_tool_specs(&tools2);
        let cur_dup = user(
            "continue",
            vec![result("duplicate", "one"), result("duplicate", "two")],
        );
        let canon_dup = canonicalize_kiro_conversation(CanonicalizeKiroInput {
            history: &[
                user("start", vec![]),
                assistant(
                    "run",
                    vec![
                        json!({ "toolUseId": "duplicate", "name": "first", "input": {} }),
                        json!({ "toolUseId": "duplicate", "name": "second", "input": {} }),
                    ],
                ),
            ],
            current_message: Some(&cur_dup),
            model_id: "claude-opus-5",
            tool_specs: &norm2.specs,
            name_map: &norm2.name_map,
        });
        assert!(canon_dup.valid);
        let calls = canon_dup.history[1]["assistantResponseMessage"]["toolUses"]
            .as_array()
            .expect("toolUses");
        let results = canon_dup.current_message["userInputMessage"]["userInputMessageContext"]
            ["toolResults"]
            .as_array()
            .expect("toolResults");
        assert_eq!(calls.len(), 2);
        assert_ne!(calls[0]["toolUseId"], calls[1]["toolUseId"]);
        assert_eq!(calls[0]["toolUseId"], results[0]["toolUseId"]);
        assert_eq!(calls[1]["toolUseId"], results[1]["toolUseId"]);

        // Malformed input & missing spec flattened
        let tools1 = vec![
            json!({ "name": "first", "input_schema": { "type": "object", "properties": {} } }),
        ];
        let norm1 = normalize_kiro_tool_specs(&tools1);
        let cur_mal = user(
            "continue",
            vec![result("t1", "one"), result("t2", "two")],
        );
        let canon_mal = canonicalize_kiro_conversation(CanonicalizeKiroInput {
            history: &[
                user("start", vec![]),
                assistant(
                    "run",
                    vec![
                        json!({ "toolUseId": "t1", "name": "first", "input": "{bad json" }),
                        json!({ "toolUseId": "t2", "name": "removed_tool", "input": {} }),
                    ],
                ),
            ],
            current_message: Some(&cur_mal),
            model_id: "claude-opus-5",
            tool_specs: &norm1.specs,
            name_map: &norm1.name_map,
        });
        assert!(canon_mal.valid);
        assert!(
            canon_mal.history[1]["assistantResponseMessage"]
                .get("toolUses")
                .is_none()
        );
        assert!(
            canon_mal.current_message["userInputMessage"]["content"]
                .as_str()
                .is_some_and(|s| s.contains("one") && s.contains("two"))
        );

        // Trailing assistant tool call flattened + synthetic continue user turn
        let asst_cur = assistant(
            "run",
            vec![json!({ "toolUseId": "t1", "name": "first", "input": {} })],
        );
        let canon_trail = canonicalize_kiro_conversation(CanonicalizeKiroInput {
            history: &[user("start", vec![])],
            current_message: Some(&asst_cur),
            model_id: "claude-opus-5",
            tool_specs: &norm1.specs,
            name_map: &norm1.name_map,
        });
        assert!(canon_trail.valid);
        assert_eq!(
            canon_trail.current_message["userInputMessage"]["content"],
            json!("continue")
        );
        assert!(
            canon_trail.history[1]["assistantResponseMessage"]
                .get("toolUses")
                .is_none()
        );

        // 30-call parallel turn with 1 missing result -> 29 kept
        let tools30: Vec<Value> = (0..30)
            .map(|i| json!({ "name": format!("tool_{i}"), "input_schema": { "type": "object", "properties": {} } }))
            .collect();
        let norm30 = normalize_kiro_tool_specs(&tools30);
        let calls30: Vec<Value> = (0..30)
            .map(|i| json!({ "toolUseId": format!("t{i}"), "name": format!("tool_{i}"), "input": { "index": i } }))
            .collect();
        let results29: Vec<Value> = (0..29)
            .map(|i| result(&format!("t{i}"), &format!("r{i}")))
            .collect();
        let cur30 = user("continue", results29);
        let canon30 = canonicalize_kiro_conversation(CanonicalizeKiroInput {
            history: &[user("start", vec![]), assistant("run", calls30)],
            current_message: Some(&cur30),
            model_id: "claude-opus-5",
            tool_specs: &norm30.specs,
            name_map: &norm30.name_map,
        });
        assert!(canon30.valid);
        assert_eq!(canon30.repairs.missing_results, 1);
        assert_eq!(
            canon30.history[1]["assistantResponseMessage"]["toolUses"]
                .as_array()
                .map(Vec::len),
            Some(29)
        );
        assert_eq!(
            canon30.current_message["userInputMessage"]["userInputMessageContext"]["toolResults"]
                .as_array()
                .map(Vec::len),
            Some(29)
        );
    }
}
