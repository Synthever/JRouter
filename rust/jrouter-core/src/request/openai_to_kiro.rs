use crate::capabilities::resolve_kiro_effort_path;
use crate::concerns::image::parse_data_uri;
use crate::concerns::json::{js_truthy, safe_parse_json};
use crate::concerns::kiro_conversation::{
    CanonicalizeKiroInput, canonicalize_kiro_conversation, kiro_constants, kiro_empty_user_content,
    normalize_kiro_tool_specs,
};
use crate::concerns::kiro_replay::{KiroReplayCache, KiroReplayInput, apply_kiro_session_replay};
use crate::entropy::RequestEntropy;
use crate::session::{
    ResolveSessionOptions, SessionStore, resolve_continuation_id, resolve_session_identity,
};
use crate::thinking::{ThinkingConfig, effort_to_budget, extract_thinking, parse_suffix};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

const DEFAULT_IMAGE_MIME: &str = "image/png";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KiroProviderSpecificData {
    pub auth_method: Option<String>,
    pub profile_arn: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KiroCredentials {
    pub raw_headers: Option<Value>,
    pub connection_id: Option<String>,
    pub provider_specific_data: Option<KiroProviderSpecificData>,
    pub resolved_session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KiroRequestOutput {
    pub payload: Option<Value>,
    pub kiro_upstream_model: String,
    pub tool_name_entries: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KiroModelIntent {
    pub model: String,
    pub upstream: String,
    pub agentic: bool,
    pub thinking: bool,
    pub thinking_override: Option<ThinkingConfig>,
}

static CLAUDE_VERSION_RE: OnceLock<Option<Regex>> = OnceLock::new();

fn claude_version_re() -> Option<&'static Regex> {
    CLAUDE_VERSION_RE
        .get_or_init(|| {
            Regex::new(r"(?:^|[/.])claude(?:[/.][a-z]+)*[/.](\d+)(?:[/.](\d+))?(?:[/.]|$)").ok()
        })
        .as_ref()
}

pub(crate) fn resolve_kiro_model_intent(model: &str) -> KiroModelIntent {
    let parsed = parse_suffix(model);
    let c = kiro_constants();
    let ag_suffix = if c.kiro_agentic_suffix.is_empty() {
        "-agentic"
    } else {
        c.kiro_agentic_suffix.as_str()
    };
    let th_suffix = if c.kiro_thinking_suffix.is_empty() {
        "-thinking"
    } else {
        c.kiro_thinking_suffix.as_str()
    };

    let mut upstream = parsed.clean_model.clone();
    let mut agentic = false;
    let mut thinking = false;
    if let Some(stripped) = upstream.strip_suffix(ag_suffix) {
        agentic = true;
        upstream = stripped.to_string();
    }
    if let Some(stripped) = upstream.strip_suffix(th_suffix) {
        thinking = true;
        upstream = stripped.to_string();
    }

    KiroModelIntent {
        model: parsed.clean_model,
        upstream,
        agentic,
        thinking,
        thinking_override: parsed.override_cfg,
    }
}

pub(crate) fn apply_kiro_thinking_override(
    body: &Value,
    override_cfg: Option<&ThinkingConfig>,
) -> Value {
    let Some(ov) = override_cfg else {
        return body.clone();
    };
    let mut next = body.as_object().cloned().unwrap_or_default();
    if ov.mode == "budget" {
        next.remove("output_config");
        next.remove("reasoning_effort");
        next.remove("reasoning");
        next.insert(
            "thinking".to_string(),
            json!({
                "type": "enabled",
                "budget_tokens": ov.budget.unwrap_or(0)
            }),
        );
        return Value::Object(next);
    }

    let effort = if ov.mode == "level" {
        ov.level.as_deref().unwrap_or("")
    } else {
        ov.mode.as_str()
    };
    let mut oc = next
        .get("output_config")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    oc.insert("effort".to_string(), Value::String(effort.to_string()));
    next.insert("output_config".to_string(), Value::Object(oc));
    Value::Object(next)
}

fn default_thinking_budget() -> i64 {
    let b = kiro_constants().kiro_thinking_budget_default;
    if b <= 0 { 16000 } else { b }
}

fn pick_header<'a>(headers: Option<&'a Value>, name: &str) -> Option<&'a str> {
    let obj = headers?.as_object()?;
    if let Some(v) = obj.get(name).and_then(Value::as_str) {
        return Some(v);
    }
    obj.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .and_then(|(_, v)| v.as_str())
}

fn contains_tag_in_text(text: &str) -> bool {
    if text.is_empty() || !text.contains("<thinking_mode>") {
        return false;
    }
    text.contains("<thinking_mode>enabled</thinking_mode>")
        || text.contains("<thinking_mode>interleaved</thinking_mode>")
}

fn contains_thinking_mode_tag(body: &Value) -> bool {
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for msg in messages {
            let role = msg.get("role").and_then(Value::as_str);
            if !matches!(role, Some("system" | "user")) {
                continue;
            }
            match msg.get("content") {
                Some(Value::String(s)) if contains_tag_in_text(s) => return true,
                Some(Value::Array(arr)) => {
                    for part in arr {
                        if let Some(t) = part.get("text").and_then(Value::as_str)
                            && contains_tag_in_text(t)
                        {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(sys) = body.get("system").and_then(Value::as_str)
        && contains_tag_in_text(sys)
    {
        return true;
    }
    false
}

pub(crate) fn resolve_kiro_thinking_budget(
    body: &Value,
    headers: Option<&Value>,
    model: &str,
) -> Option<i64> {
    let def_budget = default_thinking_budget();
    if let Some(cfg) = extract_thinking(body) {
        if cfg.mode == "none" {
            return None;
        }
        if cfg.mode == "level" && cfg.level.as_deref() == Some("disabled") {
            return None;
        }
        if cfg.mode == "budget" {
            return cfg.budget;
        }
        if cfg.mode == "level" {
            return Some(
                cfg.level
                    .as_deref()
                    .and_then(effort_to_budget)
                    .unwrap_or(def_budget),
            );
        }
        return Some(def_budget);
    }

    if let Some(beta) = pick_header(headers, "anthropic-beta")
        && beta.to_lowercase().contains("interleaved-thinking")
    {
        return Some(def_budget);
    }

    if contains_thinking_mode_tag(body) {
        return Some(def_budget);
    }

    if !model.is_empty() {
        let m = model.to_lowercase();
        if m.contains("thinking") || m.contains("-reason") {
            return Some(def_budget);
        }
    }

    None
}

fn parse_claude_version(model: &str) -> Option<(u64, Option<u64>)> {
    let normalized = model.to_lowercase().replace('-', ".");
    let caps = claude_version_re()?.captures(&normalized)?;
    let major: u64 = caps.get(1)?.as_str().parse().ok()?;
    let minor: Option<u64> = caps.get(2).and_then(|m| m.as_str().parse().ok());
    Some((major, minor))
}

fn kiro_model_lacks_xhigh(model: &str) -> bool {
    match parse_claude_version(model) {
        None => true,
        Some((major, minor)) => major == 4 && minor.is_some_and(|m| m <= 6),
    }
}

fn raw_effort_str(body: &Value) -> Option<&str> {
    body.get("output_config")
        .and_then(|o| o.get("effort"))
        .and_then(Value::as_str)
        .or_else(|| body.get("reasoning_effort").and_then(Value::as_str))
        .or_else(|| {
            body.get("reasoning")
                .and_then(Value::as_object)
                .and_then(|r| r.get("effort"))
                .and_then(Value::as_str)
        })
}

fn extract_kiro_effort_level(body: &Value, model: &str) -> Option<&'static str> {
    let effort = raw_effort_str(body)?;
    match effort.to_lowercase().as_str() {
        "none" | "off" | "disabled" => None,
        "xhigh" => Some(if kiro_model_lacks_xhigh(model) {
            "high"
        } else {
            "xhigh"
        }),
        "max" => Some("max"),
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        _ => None,
    }
}

fn extract_kiro_gpt_effort_level(body: &Value) -> Option<&'static str> {
    let effort = raw_effort_str(body)?;
    match effort.to_lowercase().as_str() {
        "max" => Some("xhigh"),
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" => Some("xhigh"),
        _ => None,
    }
}

pub(crate) fn build_kiro_additional_model_request_fields_for_model(
    body: &Value,
    model: &str,
) -> Option<Value> {
    let effort_path = resolve_kiro_effort_path(model)?;
    if effort_path == "reasoning" {
        let effort = extract_kiro_gpt_effort_level(body)?;
        Some(json!({ "reasoning": { "effort": effort } }))
    } else {
        let effort = extract_kiro_effort_level(body, model)?;
        Some(json!({
            "thinking": { "type": "adaptive", "display": "summarized" },
            "output_config": { "effort": effort }
        }))
    }
}

pub(crate) fn uses_kiro_native_gpt_effort(body: &Value, model: &str) -> bool {
    resolve_kiro_effort_path(model) == Some("reasoning")
        && extract_kiro_gpt_effort_level(body).is_some()
}

pub(crate) fn build_thinking_system_prefix(budget: i64) -> String {
    let effective = if budget == 0 {
        default_thinking_budget()
    } else {
        budget
    };
    let safe_budget = effective.clamp(1, 32000);
    format!(
        "<thinking_mode>enabled</thinking_mode>\n<max_thinking_length>{safe_budget}</max_thinking_length>"
    )
}

pub(crate) fn resolve_profile_arn(credentials: Option<&KiroCredentials>) -> String {
    let c = kiro_constants();
    let psd = credentials.and_then(|cr| cr.provider_specific_data.as_ref());
    let auth_method = psd.and_then(|p| p.auth_method.as_deref());
    let resolved_arn = psd
        .and_then(|p| p.profile_arn.as_deref())
        .filter(|s| !s.is_empty());

    let account_bound = matches!(auth_method, Some("api_key" | "idc" | "external_idp"));
    if account_bound {
        resolved_arn.unwrap_or("").to_string()
    } else if let Some(arn) = resolved_arn {
        arn.to_string()
    } else {
        let social = matches!(auth_method, Some("google" | "github"));
        let key = if social { "social" } else { "builder-id" };
        c.kiro_default_profile_arns
            .get(key)
            .cloned()
            .unwrap_or_else(|| c.kiro_default_profile_arn.clone())
    }
}

pub(crate) fn format_from_mime(mime_type: &str) -> &str {
    mime_type
        .split('/')
        .nth(1)
        .filter(|s| !s.is_empty())
        .unwrap_or(mime_type)
}

pub(crate) fn merge_consecutive_user_history(history: Vec<Value>) -> Vec<Value> {
    let mut merged: Vec<Value> = Vec::with_capacity(history.len());
    for current in history {
        let can_merge = current.get("userInputMessage").is_some_and(js_truthy)
            && merged
                .last()
                .and_then(|p| p.get("userInputMessage"))
                .is_some_and(js_truthy);
        if can_merge {
            if let Some(prev_u) = merged
                .last_mut()
                .and_then(|p| p.get_mut("userInputMessage"))
                .and_then(Value::as_object_mut)
                && let Some(cur_u) = current.get("userInputMessage").and_then(Value::as_object)
            {
                let prev_content = prev_u.get("content").and_then(Value::as_str).unwrap_or("");
                let cur_content = cur_u.get("content").and_then(Value::as_str).unwrap_or("");
                prev_u.insert(
                    "content".to_string(),
                    Value::String(format!("{prev_content}\n\n{cur_content}")),
                );
                if let Some(cur_ctx) = cur_u
                    .get("userInputMessageContext")
                    .and_then(Value::as_object)
                {
                    if !prev_u
                        .get("userInputMessageContext")
                        .is_some_and(Value::is_object)
                    {
                        prev_u.insert(
                            "userInputMessageContext".to_string(),
                            Value::Object(cur_ctx.clone()),
                        );
                    } else if let Some(prev_ctx) = prev_u
                        .get_mut("userInputMessageContext")
                        .and_then(Value::as_object_mut)
                    {
                        if let Some(cur_results) =
                            cur_ctx.get("toolResults").and_then(Value::as_array)
                            && !cur_results.is_empty()
                        {
                            let mut combined = prev_ctx
                                .get("toolResults")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default();
                            combined.extend(cur_results.iter().cloned());
                            prev_ctx.insert("toolResults".to_string(), Value::Array(combined));
                        }
                        if let Some(cur_tools) = cur_ctx.get("tools").and_then(Value::as_array)
                            && !cur_tools.is_empty()
                        {
                            let mut combined = prev_ctx
                                .get("tools")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default();
                            combined.extend(cur_tools.iter().cloned());
                            prev_ctx.insert("tools".to_string(), Value::Array(combined));
                        }
                    }
                }
            }
        } else {
            merged.push(current);
        }
    }
    merged
}

struct OpenAIConvertedMessages {
    history: Vec<Value>,
    current_message: Value,
}

fn convert_messages(
    messages: &[Value],
    model: &str,
    entropy: &mut RequestEntropy,
) -> OpenAIConvertedMessages {
    let mut history: Vec<Value> = Vec::new();
    let mut current_message: Option<Value> = None;

    let mut pending_user_content: Vec<String> = Vec::new();
    let mut pending_assistant_content: Vec<String> = Vec::new();
    let mut pending_tool_results: Vec<Value> = Vec::new();
    let mut pending_images: Vec<Value> = Vec::new();
    let mut current_role: Option<&str> = None;

    let flush_pending = |current_role: Option<&str>,
                         history: &mut Vec<Value>,
                         current_message: &mut Option<Value>,
                         pending_user_content: &mut Vec<String>,
                         pending_assistant_content: &mut Vec<String>,
                         pending_tool_results: &mut Vec<Value>,
                         pending_images: &mut Vec<Value>| {
        if current_role == Some("user") {
            let joined = pending_user_content.join("\n\n");
            let trimmed = joined.trim();
            let content = if trimmed.is_empty() {
                kiro_empty_user_content(!pending_tool_results.is_empty()).to_string()
            } else {
                trimmed.to_string()
            };

            let mut u = Map::new();
            u.insert("content".to_string(), Value::String(content));
            u.insert("modelId".to_string(), Value::String(String::new()));
            if !pending_images.is_empty() {
                u.insert(
                    "images".to_string(),
                    Value::Array(std::mem::take(pending_images)),
                );
            }
            if !pending_tool_results.is_empty() {
                u.insert(
                    "userInputMessageContext".to_string(),
                    json!({ "toolResults": std::mem::take(pending_tool_results) }),
                );
            }
            let user_msg = json!({ "userInputMessage": Value::Object(u) });
            *current_message = Some(user_msg.clone());
            history.push(user_msg);
            pending_user_content.clear();
        } else if current_role == Some("assistant") {
            let joined = pending_assistant_content.join("\n\n");
            let trimmed = joined.trim();
            let content = if trimmed.is_empty() {
                "...".to_string()
            } else {
                trimmed.to_string()
            };
            let assistant_msg = json!({
                "assistantResponseMessage": {
                    "content": content
                }
            });
            history.push(assistant_msg);
            pending_assistant_content.clear();
        }
    };

    for msg in messages {
        let orig_role = msg.get("role").and_then(Value::as_str).unwrap_or("");
        let was_system = orig_role == "system";
        let role = if orig_role == "system" || orig_role == "tool" {
            "user"
        } else {
            orig_role
        };

        if let Some(cur_r) = current_role
            && role != cur_r
        {
            flush_pending(
                current_role,
                &mut history,
                &mut current_message,
                &mut pending_user_content,
                &mut pending_assistant_content,
                &mut pending_tool_results,
                &mut pending_images,
            );
        }
        current_role = Some(role);

        if role == "user" {
            let mut content = String::new();
            match msg.get("content") {
                Some(Value::String(s)) => {
                    content = s.clone();
                }
                Some(Value::Array(arr)) => {
                    let mut text_parts = Vec::new();
                    for c in arr {
                        let b_type = c.get("type").and_then(Value::as_str);
                        if b_type == Some("text") || c.get("text").is_some_and(js_truthy) {
                            text_parts.push(
                                c.get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            );
                        } else if b_type == Some("image_url") {
                            let url = c
                                .get("image_url")
                                .and_then(|iu| iu.get("url"))
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            if let Some(parsed) = parse_data_uri(url) {
                                let fmt = format_from_mime(&parsed.mime_type);
                                pending_images.push(json!({
                                    "format": fmt,
                                    "source": { "bytes": parsed.base64 }
                                }));
                            } else if url.starts_with("http://") || url.starts_with("https://") {
                                text_parts.push(format!("[Image: {url}]"));
                            }
                        } else if b_type == Some("image")
                            && let Some(src) = c.get("source")
                            && src.get("type").and_then(Value::as_str) == Some("base64")
                            && let Some(data) = src
                                .get("data")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                        {
                            let media_type = src
                                .get("media_type")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .unwrap_or(DEFAULT_IMAGE_MIME);
                            let fmt = format_from_mime(media_type);
                            pending_images.push(json!({
                                "format": fmt,
                                "source": { "bytes": data }
                            }));
                        }
                    }
                    content = text_parts.join("\n");

                    for block in arr {
                        if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                            let text = match block.get("content") {
                                Some(Value::Array(items)) => items
                                    .iter()
                                    .map(|item| {
                                        item.get("text").and_then(Value::as_str).unwrap_or("")
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                                Some(Value::String(s)) => s.clone(),
                                _ => String::new(),
                            };
                            let status = if block.get("is_error").is_some_and(js_truthy) {
                                "error"
                            } else {
                                "success"
                            };
                            pending_tool_results.push(json!({
                                "toolUseId": block.get("tool_use_id").cloned().unwrap_or(Value::Null),
                                "status": status,
                                "content": [{ "text": text }]
                            }));
                        }
                    }
                }
                _ => {}
            }

            if orig_role == "tool" {
                let tool_content = msg.get("content").and_then(Value::as_str).unwrap_or("");
                let status = if msg.get("is_error").is_some_and(js_truthy)
                    || msg.get("status").and_then(Value::as_str) == Some("error")
                {
                    "error"
                } else {
                    "success"
                };
                pending_tool_results.push(json!({
                    "toolUseId": msg.get("tool_call_id").cloned().unwrap_or(Value::Null),
                    "status": status,
                    "content": [{ "text": tool_content }]
                }));
            } else if !content.is_empty() {
                if was_system {
                    pending_user_content
                        .push(format!("<instructions>\n{content}\n</instructions>"));
                } else {
                    pending_user_content.push(content);
                }
            }
        } else if role == "assistant" {
            let mut text_content = String::new();
            let mut tool_uses: Vec<Value> = Vec::new();

            if let Some(arr) = msg.get("content").and_then(Value::as_array) {
                text_content = arr
                    .iter()
                    .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
                    .map(|b| b.get("text").and_then(Value::as_str).unwrap_or(""))
                    .collect::<Vec<_>>()
                    .join("\n")
                    .trim()
                    .to_string();
                tool_uses = arr
                    .iter()
                    .filter(|c| c.get("type").and_then(Value::as_str) == Some("tool_use"))
                    .cloned()
                    .collect();
            } else if let Some(s) = msg.get("content").and_then(Value::as_str) {
                text_content = s.trim().to_string();
            }

            if let Some(tc_arr) = msg.get("tool_calls").and_then(Value::as_array)
                && !tc_arr.is_empty()
            {
                tool_uses = tc_arr.clone();
            }

            if !text_content.is_empty() {
                pending_assistant_content.push(text_content);
            }

            if !tool_uses.is_empty() {
                flush_pending(
                    current_role,
                    &mut history,
                    &mut current_message,
                    &mut pending_user_content,
                    &mut pending_assistant_content,
                    &mut pending_tool_results,
                    &mut pending_images,
                );

                let mapped_uses: Vec<Value> = tool_uses
                    .into_iter()
                    .map(|tc| {
                        let id = tc
                            .get("id")
                            .filter(|v| js_truthy(v))
                            .cloned()
                            .unwrap_or_else(|| Value::String(entropy.next_uuid()));
                        if let Some(func) = tc.get("function").filter(|v| js_truthy(v)) {
                            let input = match func.get("arguments").filter(|v| !v.is_null()) {
                                Some(args) => safe_parse_json(args, json!({})),
                                None => json!({}),
                            };
                            json!({
                                "toolUseId": id,
                                "name": func.get("name").cloned().unwrap_or(Value::Null),
                                "input": input
                            })
                        } else {
                            let input = tc
                                .get("input")
                                .filter(|v| js_truthy(v))
                                .cloned()
                                .unwrap_or_else(|| json!({}));
                            json!({
                                "toolUseId": id,
                                "name": tc.get("name").cloned().unwrap_or(Value::Null),
                                "input": input
                            })
                        }
                    })
                    .collect();

                if let Some(last_asst) = history
                    .last_mut()
                    .and_then(|m| m.get_mut("assistantResponseMessage"))
                    .and_then(Value::as_object_mut)
                {
                    last_asst.insert("toolUses".to_string(), Value::Array(mapped_uses));
                }
                current_role = None;
            }
        }
    }

    if current_role.is_some() {
        flush_pending(
            current_role,
            &mut history,
            &mut current_message,
            &mut pending_user_content,
            &mut pending_assistant_content,
            &mut pending_tool_results,
            &mut pending_images,
        );
    }

    if let Some(pos) = history
        .iter()
        .rposition(|item| item.get("userInputMessage").is_some_and(js_truthy))
    {
        current_message = Some(history.remove(pos));
    }

    for item in &mut history {
        if let Some(u) = item
            .get_mut("userInputMessage")
            .and_then(Value::as_object_mut)
        {
            if u.get("userInputMessageContext")
                .and_then(Value::as_object)
                .is_some_and(Map::is_empty)
            {
                u.remove("userInputMessageContext");
            }
            if !u.get("modelId").is_some_and(js_truthy) {
                u.insert("modelId".to_string(), Value::String(model.to_string()));
            }
        }
    }

    let merged_history = merge_consecutive_user_history(history);
    let final_current = current_message.unwrap_or_else(|| {
        json!({
            "userInputMessage": {
                "content": "",
                "modelId": model
            }
        })
    });

    OpenAIConvertedMessages {
        history: merged_history,
        current_message: final_current,
    }
}

pub(crate) fn build_restored_tool_names(
    name_entries: &[(String, String)],
) -> Vec<(String, String)> {
    name_entries
        .iter()
        .filter(|(original, sanitized)| original != sanitized)
        .map(|(original, sanitized)| (sanitized.clone(), original.clone()))
        .collect()
}

pub(crate) struct KiroPayloadArgs<'a> {
    pub conversation_id: String,
    pub upstream_model: &'a str,
    pub canonical_history: Vec<Value>,
    pub canonical_current: Value,
    pub profile_arn: &'a str,
    pub additional_fields: Option<Value>,
    pub max_tokens: i64,
    pub temperature: Option<&'a Value>,
    pub top_p: Option<&'a Value>,
    pub context_before_images: bool,
}

pub(crate) fn build_kiro_payload(args: KiroPayloadArgs<'_>) -> Value {
    let KiroPayloadArgs {
        conversation_id,
        upstream_model,
        canonical_history,
        canonical_current,
        profile_arn,
        additional_fields,
        max_tokens,
        temperature,
        top_p,
        context_before_images,
    } = args;
    let replay_current = canonical_current
        .get("userInputMessage")
        .and_then(Value::as_object);
    let content = replay_current
        .and_then(|u| u.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let images = replay_current
        .and_then(|u| u.get("images"))
        .and_then(Value::as_array)
        .filter(|imgs| !imgs.is_empty())
        .cloned();
    let context = replay_current
        .and_then(|u| u.get("userInputMessageContext"))
        .filter(|v| js_truthy(v))
        .cloned();

    let mut user_input = Map::new();
    user_input.insert("content".to_string(), Value::String(content.to_string()));
    user_input.insert(
        "modelId".to_string(),
        Value::String(upstream_model.to_string()),
    );
    user_input.insert("origin".to_string(), Value::String("AI_EDITOR".to_string()));

    if context_before_images {
        if let Some(ctx) = context {
            user_input.insert("userInputMessageContext".to_string(), ctx);
        }
        if let Some(imgs) = images {
            user_input.insert("images".to_string(), Value::Array(imgs));
        }
    } else {
        if let Some(imgs) = images {
            user_input.insert("images".to_string(), Value::Array(imgs));
        }
        if let Some(ctx) = context {
            user_input.insert("userInputMessageContext".to_string(), ctx);
        }
    }

    let mut payload = Map::new();
    payload.insert(
        "conversationState".to_string(),
        json!({
            "chatTriggerType": "MANUAL",
            "conversationId": conversation_id,
            "currentMessage": {
                "userInputMessage": Value::Object(user_input)
            },
            "history": canonical_history
        }),
    );

    if !profile_arn.is_empty() {
        payload.insert(
            "profileArn".to_string(),
            Value::String(profile_arn.to_string()),
        );
    }
    if let Some(fields) = additional_fields {
        payload.insert("additionalModelRequestFields".to_string(), fields);
    }

    if max_tokens > 0 || temperature.is_some() || top_p.is_some() {
        let mut inf = Map::new();
        if max_tokens > 0 {
            inf.insert("maxTokens".to_string(), Value::from(max_tokens));
        }
        if let Some(t) = temperature {
            inf.insert("temperature".to_string(), t.clone());
        }
        if let Some(tp) = top_p {
            inf.insert("topP".to_string(), tp.clone());
        }
        payload.insert("inferenceConfig".to_string(), Value::Object(inf));
    }

    Value::Object(payload)
}

/// Port of `openaiToKiroRequest` (`open-sse/translator/request/openai-to-kiro.js`).
pub fn openai_to_kiro_request(
    model: &str,
    body: &Value,
    stream: bool,
    credentials: Option<&KiroCredentials>,
    entropy: &mut RequestEntropy,
) -> KiroRequestOutput {
    let mut dummy_replay = KiroReplayCache::new();
    openai_to_kiro_request_inner(
        model,
        body,
        stream,
        credentials,
        entropy,
        None,
        &mut dummy_replay,
        true,
    )
}

/// Same as `openai_to_kiro_request`, using caller-provided `SessionStore` and `KiroReplayCache`.
pub fn openai_to_kiro_request_with_stores(
    model: &str,
    body: &Value,
    stream: bool,
    credentials: Option<&KiroCredentials>,
    entropy: &mut RequestEntropy,
    session_store: &mut SessionStore,
    replay_cache: &mut KiroReplayCache,
) -> KiroRequestOutput {
    openai_to_kiro_request_inner(
        model,
        body,
        stream,
        credentials,
        entropy,
        Some(session_store),
        replay_cache,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn openai_to_kiro_request_inner(
    model: &str,
    body: &Value,
    _stream: bool,
    credentials: Option<&KiroCredentials>,
    entropy: &mut RequestEntropy,
    session_store: Option<&mut SessionStore>,
    replay_cache: &mut KiroReplayCache,
    use_global_stores: bool,
) -> KiroRequestOutput {
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let tools = body
        .get("tools")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let max_tokens: i64 = 32000;
    let temperature = body.get("temperature");
    let top_p = body.get("top_p");

    let model_intent = resolve_kiro_model_intent(model);
    let upstream_model = model_intent.upstream.clone();
    let thinking_body = apply_kiro_thinking_override(body, model_intent.thinking_override.as_ref());
    let raw_headers = credentials.and_then(|c| c.raw_headers.as_ref());
    let thinking_budget =
        resolve_kiro_thinking_budget(&thinking_body, raw_headers, &model_intent.model);
    let additional_fields =
        build_kiro_additional_model_request_fields_for_model(&thinking_body, &upstream_model);
    let uses_native_gpt_effort = uses_kiro_native_gpt_effort(&thinking_body, &upstream_model);

    let norm_tools = normalize_kiro_tool_specs(tools);
    let converted = convert_messages(messages, &upstream_model, entropy);
    let profile_arn = resolve_profile_arn(credentials);

    let timestamp = entropy.now_iso();
    let mut system_prompt_parts: Vec<String> = Vec::new();
    if let Some(budget) = thinking_budget
        && !uses_native_gpt_effort
    {
        system_prompt_parts.push(build_thinking_system_prefix(budget));
    }
    if model_intent.agentic {
        system_prompt_parts.push(kiro_constants().kiro_agentic_system_prompt.clone());
    }
    let system_prompt = system_prompt_parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let current_time_context = format!("[Context: Current time is {timestamp}]");
    let content_prefix = [system_prompt.as_str(), current_time_context.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");

    let connection_id = credentials.and_then(|c| c.connection_id.as_deref());
    let conversation_id = if let Some(sid) = credentials.and_then(|c| c.resolved_session_id.as_deref()) {
        sid.to_string()
    } else {
        let session_opts = ResolveSessionOptions {
            headers: raw_headers,
            body: Some(body),
            connection_id,
            workspace_id: None,
            scope: "kiro",
        };
        let session_identity = if let Some(store) = session_store {
            let id = store.resolve_session_identity(&session_opts, entropy);
            let _continuation_id = store.resolve_continuation_id(
                Some(&id.session_id),
                connection_id,
                "kiro",
                id.ephemeral,
                entropy,
            );
            id
        } else {
            let id = resolve_session_identity(&session_opts, entropy);
            let _continuation_id = resolve_continuation_id(
                Some(&id.session_id),
                connection_id,
                "kiro",
                id.ephemeral,
                entropy,
            );
            id
        };
        session_identity.session_id
    };

    let replay_input = KiroReplayInput {
        conversation_id: Some(conversation_id.clone()),
        connection_id: connection_id.map(str::to_string),
        model_id: upstream_model.clone(),
        system_prompt,
        content_prefix,
        current_content_prefix: current_time_context,
        history: converted.history,
        current_message: Some(converted.current_message),
    };
    let now_ms = entropy.now_millis();
    let replay = if use_global_stores {
        apply_kiro_session_replay(replay_input, now_ms)
    } else {
        replay_cache.apply(replay_input, now_ms)
    };

    let canonical = canonicalize_kiro_conversation(CanonicalizeKiroInput {
        history: &replay.history,
        current_message: Some(&replay.current_message),
        model_id: &upstream_model,
        tool_specs: &norm_tools.specs,
        name_map: &norm_tools.name_map,
    });

    let tool_name_entries = build_restored_tool_names(&norm_tools.name_entries);
    if !canonical.valid {
        return KiroRequestOutput {
            payload: None,
            kiro_upstream_model: upstream_model,
            tool_name_entries,
        };
    }

    let payload = build_kiro_payload(KiroPayloadArgs {
        conversation_id,
        upstream_model: &upstream_model,
        canonical_history: canonical.history,
        canonical_current: canonical.current_message,
        profile_arn: &profile_arn,
        additional_fields,
        max_tokens,
        temperature,
        top_p,
        context_before_images: false,
    });

    KiroRequestOutput {
        payload: Some(payload),
        kiro_upstream_model: upstream_model,
        tool_name_entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn openai_to_kiro_omits_system_prompt_injects_thinking_and_agentic_and_respects_auth() {
        let mut entropy = RequestEntropy::default();
        entropy.now_iso = Some("2026-11-30T10:00:00.000Z".to_string());
        entropy.uuid_seed = Some(42);
        let mut session_store = SessionStore::new();
        let mut replay_cache = KiroReplayCache::new();

        let body = json!({
            "reasoning_effort": "high",
            "messages": [
                { "role": "system", "content": "Follow rules" },
                { "role": "user", "content": "Hello" }
            ],
            "tools": [
                {
                    "type": "function",
                    "function": {
                        "name": "my.tool/search",
                        "description": "Search",
                        "parameters": { "type": "object", "properties": {} }
                    }
                }
            ]
        });

        // OAuth / default auth falls back to builder-id default profileArn
        let oauth_creds = KiroCredentials {
            raw_headers: Some(json!({ "x-session-id": "sess-o2k-1" })),
            connection_id: Some("conn-1".to_string()),
            provider_specific_data: Some(KiroProviderSpecificData {
                auth_method: Some("builder-id".to_string()),
                profile_arn: None,
            }),
            ..Default::default()
        };

        let out = openai_to_kiro_request_with_stores(
            "claude-sonnet-5-thinking-agentic",
            &body,
            true,
            Some(&oauth_creds),
            &mut entropy,
            &mut session_store,
            &mut replay_cache,
        );

        assert_eq!(out.kiro_upstream_model, "claude-sonnet-5");
        assert_eq!(
            out.tool_name_entries,
            vec![("my_tool_search".to_string(), "my.tool/search".to_string())]
        );

        let payload = out.payload.expect("payload");
        assert!(payload.get("systemPrompt").is_none());
        assert_eq!(
            payload["profileArn"],
            json!("arn:aws:codewhisperer:us-east-1:638616132270:profile/AAAACCCCXXXX")
        );
        assert_eq!(
            payload["additionalModelRequestFields"],
            json!({
                "thinking": { "type": "adaptive", "display": "summarized" },
                "output_config": { "effort": "high" }
            })
        );
        let content = payload["conversationState"]["currentMessage"]["userInputMessage"]["content"]
            .as_str()
            .unwrap_or("");
        assert!(content.contains("<thinking_mode>enabled</thinking_mode>"));
        assert!(content.contains("<max_thinking_length>24576</max_thinking_length>"));
        assert!(content.contains("CHUNKED WRITE PROTOCOL"));
        assert!(content.contains("[Context: Current time is 2026-11-30T10:00:00.000Z]"));
        assert!(content.contains("<instructions>\nFollow rules\n</instructions>"));

        // Account-bound auth (api_key / idc / external_idp) must NOT fall back to default profileArn
        for method in ["api_key", "idc", "external_idp"] {
            let api_key_creds = KiroCredentials {
                provider_specific_data: Some(KiroProviderSpecificData {
                    auth_method: Some(method.to_string()),
                    profile_arn: None,
                }),
                ..Default::default()
            };
            let out_api = openai_to_kiro_request_with_stores(
                "claude-sonnet-4.5",
                &json!({ "messages": [{ "role": "user", "content": "hi" }] }),
                true,
                Some(&api_key_creds),
                &mut entropy,
                &mut session_store,
                &mut replay_cache,
            );
            assert!(
                out_api
                    .payload
                    .expect("payload")
                    .get("profileArn")
                    .is_none()
            );
        }
    }

    #[test]
    fn openai_to_kiro_handles_gpt56_effort_images_tool_flattening_and_clamping() {
        let mut entropy = RequestEntropy::default();
        entropy.now_iso = Some("2026-11-30T12:00:00.000Z".to_string());
        entropy.uuid_seed = Some(99);
        let mut session_store = SessionStore::new();
        let mut replay_cache = KiroReplayCache::new();

        // GPT-5.6 native effort omits legacy prompt tags
        let gpt_body = json!({
            "reasoning": { "effort": "max" },
            "messages": [{ "role": "user", "content": "Reason cleanly" }]
        });
        let gpt_out = openai_to_kiro_request_with_stores(
            "gpt-5.6-sol",
            &gpt_body,
            true,
            None,
            &mut entropy,
            &mut session_store,
            &mut replay_cache,
        );
        let gpt_payload = gpt_out.payload.expect("gpt payload");
        assert_eq!(
            gpt_payload["additionalModelRequestFields"],
            json!({ "reasoning": { "effort": "xhigh" } })
        );
        let gpt_content =
            gpt_payload["conversationState"]["currentMessage"]["userInputMessage"]["content"]
                .as_str()
                .unwrap_or("");
        assert!(!gpt_content.contains("<thinking_mode>"));
        assert!(!gpt_content.contains("<max_thinking_length>"));

        // Claude 4.6 clamps xhigh -> high and budget 32768 -> 32000
        let c46_out = openai_to_kiro_request_with_stores(
            "claude-sonnet-4.6",
            &json!({
                "reasoning": { "effort": "xhigh" },
                "messages": [{ "role": "user", "content": "Clamp" }]
            }),
            true,
            None,
            &mut entropy,
            &mut session_store,
            &mut replay_cache,
        );
        let c46_payload = c46_out.payload.expect("c46 payload");
        assert_eq!(
            c46_payload["additionalModelRequestFields"],
            json!({
                "thinking": { "type": "adaptive", "display": "summarized" },
                "output_config": { "effort": "high" }
            })
        );
        assert!(
            c46_payload["conversationState"]["currentMessage"]["userInputMessage"]["content"]
                .as_str()
                .is_some_and(|s| s.contains("<max_thinking_length>32000</max_thinking_length>"))
        );

        // Date-suffixed Claude 4 stays legacy (no additionalModelRequestFields)
        let dated_out = openai_to_kiro_request_with_stores(
            "claude-sonnet-4-20250514",
            &json!({
                "reasoning_effort": "high",
                "messages": [{ "role": "user", "content": "Legacy" }]
            }),
            true,
            None,
            &mut entropy,
            &mut session_store,
            &mut replay_cache,
        );
        assert!(
            dated_out
                .payload
                .expect("dated payload")
                .get("additionalModelRequestFields")
                .is_none()
        );

        // Images (base64 + http fallback) + tool flattening when no tools array
        let img_tool_body = json!({
            "messages": [
                {
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "Inspect" },
                        { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAA" } },
                        { "type": "image_url", "image_url": { "url": "https://example.com/a.jpg" } }
                    ]
                },
                {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [
                        { "id": "call_1", "type": "function", "function": { "name": "read", "arguments": "{\"p\":\"x\"}" } }
                    ]
                },
                { "role": "tool", "tool_call_id": "call_1", "content": "contents" }
            ]
        });
        let img_out = openai_to_kiro_request_with_stores(
            "claude-sonnet-4.6",
            &img_tool_body,
            true,
            None,
            &mut entropy,
            &mut session_store,
            &mut replay_cache,
        );
        let img_payload = img_out.payload.expect("img payload");
        let h0 = &img_payload["conversationState"]["history"][0]["userInputMessage"];
        assert_eq!(h0["images"][0]["format"], json!("png"));
        assert!(
            h0["content"]
                .as_str()
                .is_some_and(|s| s.contains("[Image: https://example.com/a.jpg]"))
        );
        let all_json = serde_json::to_string(&img_payload).unwrap_or_default();
        assert!(!all_json.contains("toolUses"));
        assert!(!all_json.contains("toolResults"));
        assert!(all_json.contains("[Tool call: read("));
        assert!(all_json.contains("[Tool result: contents]"));
    }
}
