use crate::capabilities::{RuntimeCapOverrides, cloak_tools_on_oauth, preserve_cache_control};
use crate::concerns::json::js_truthy;
use crate::concerns::kiro_replay::KiroReplayCache;
use crate::concerns::tool_call::{ensure_tool_call_ids, fix_missing_tool_responses};
use crate::entropy::RequestEntropy;
use crate::formats::claude::{
    cloak_claude_tools, ensure_trailing_user_turn, prepare_claude_request_with_overrides,
};
use crate::formats::openai::filter_to_openai_format;
use crate::request::claude_to_kiro::claude_to_kiro_request_with_stores;
use crate::request::claude_to_openai::claude_to_openai_request;
use crate::request::openai_to_claude::openai_to_claude_request_with_overrides;
use crate::request::openai_to_gemini::{
    GeminiCredentials, openai_to_antigravity_request, openai_to_gemini_cli_request,
    openai_to_gemini_request, wrap_in_cloud_code_envelope,
};
use crate::request::openai_to_kiro::{
    KiroCredentials, KiroProviderSpecificData, openai_to_kiro_request_with_stores,
};
use crate::request::openai_to_vertex::openai_to_vertex_request;
use crate::session::{ResolveSessionOptions, SessionStore};
use crate::thinking::{apply_thinking_with_overrides, capture_thinking};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    let opt = Option::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TranslateHotCredentials {
    pub access_token: Option<String>,
    pub api_key: Option<String>,
    pub raw_headers: Option<Value>,
    pub connection_id: Option<String>,
    pub project_id: Option<String>,
    pub email: Option<String>,
    #[serde(alias = "_clientSessionId")]
    pub client_session_id: Option<String>,
    pub provider_specific_data: Option<KiroProviderSpecificData>,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub thought_signatures: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TranslateHotInput {
    pub source_format: String,
    pub target_format: String,
    pub model: String,
    pub body: Value,
    pub stream: Option<bool>,
    pub credentials: Option<TranslateHotCredentials>,
    pub provider: Option<String>,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub strip_list: Vec<String>,
    pub connection_id: Option<String>,
    pub runtime_caps: Option<RuntimeCapOverrides>,
    pub model_runtime_caps: Option<RuntimeCapOverrides>,
    pub thought_signatures: Option<HashMap<String, String>>,
    #[serde(
        rename = "captureOpenAIIntermediate",
        deserialize_with = "deserialize_null_default"
    )]
    pub capture_openai_intermediate: bool,
    pub resolved_session_id: Option<String>,
    pub resolved_kiro_session_id: Option<String>,
    pub entropy: Option<RequestEntropy>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateHotOutput {
    pub body: Value,
    pub client_session_id: Option<String>,
    pub tool_name_entries: Vec<(String, String)>,
    pub kiro_upstream_model: Option<String>,
    pub openai_intermediate: Option<Value>,
}

static TRANSLATE_SESSION_STORE: OnceLock<Mutex<SessionStore>> = OnceLock::new();
static TRANSLATE_REPLAY_CACHE: OnceLock<Mutex<KiroReplayCache>> = OnceLock::new();

fn global_session_store() -> &'static Mutex<SessionStore> {
    TRANSLATE_SESSION_STORE.get_or_init(|| Mutex::new(SessionStore::new()))
}

fn global_replay_cache() -> &'static Mutex<KiroReplayCache> {
    TRANSLATE_REPLAY_CACHE.get_or_init(|| Mutex::new(KiroReplayCache::new()))
}

pub fn is_hot_pair(source_format: &str, target_format: &str) -> bool {
    matches!(source_format, "openai" | "claude")
        && matches!(
            target_format,
            "openai" | "claude" | "gemini" | "gemini-cli" | "antigravity" | "vertex" | "kiro"
        )
}

fn strip_content_types(body: &mut Value, strip_list: &[String]) {
    if strip_list.is_empty() {
        return;
    }
    let strip_image = strip_list.iter().any(|s| s == "image");
    let strip_audio = strip_list.iter().any(|s| s == "audio");
    if !strip_image && !strip_audio {
        return;
    }
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    for msg in messages {
        let Some(content_arr) = msg.get("content").and_then(Value::as_array) else {
            continue;
        };
        let filtered: Vec<Value> = content_arr
            .iter()
            .filter(|part| {
                let p_type = part.get("type").and_then(Value::as_str).unwrap_or("");
                if strip_image && matches!(p_type, "image_url" | "image") {
                    return false;
                }
                if strip_audio && matches!(p_type, "audio_url" | "input_audio") {
                    return false;
                }
                true
            })
            .cloned()
            .collect();
        if let Some(msg_obj) = msg.as_object_mut() {
            if filtered.is_empty() {
                msg_obj.insert("content".to_string(), Value::String(String::new()));
            } else {
                msg_obj.insert("content".to_string(), Value::Array(filtered));
            }
        }
    }
}

fn is_last_message_from_user(body: &Value) -> bool {
    let Some(obj) = body.as_object() else {
        return true;
    };
    let list = obj
        .get("messages")
        .filter(|v| js_truthy(v))
        .or_else(|| obj.get("contents").filter(|v| js_truthy(v)));
    let Some(arr) = list.and_then(Value::as_array) else {
        return true;
    };
    if arr.is_empty() {
        return true;
    }
    arr.last()
        .and_then(|m| m.get("role"))
        .and_then(Value::as_str)
        == Some("user")
}

fn normalize_thinking_config(body: &mut Value) {
    if !is_last_message_from_user(body)
        && let Some(obj) = body.as_object_mut()
    {
        obj.remove("thinking");
    }
}

fn detect_client_last_role(body: &Value) -> Option<String> {
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        return messages
            .last()
            .and_then(|m| m.get("role"))
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    let items = body
        .get("contents")
        .and_then(Value::as_array)
        .or_else(|| body.get("input").and_then(Value::as_array))?;
    let role = items
        .last()
        .and_then(|m| m.get("role"))
        .and_then(Value::as_str)?;
    if role == "assistant" || role == "model" {
        Some("assistant".to_string())
    } else {
        None
    }
}

fn build_gemini_credentials(
    creds: Option<&TranslateHotCredentials>,
    top_sigs: Option<&HashMap<String, String>>,
    client_session_id: &str,
) -> Option<GeminiCredentials> {
    let has_creds = creds.is_some();
    let has_top_sigs = top_sigs.is_some_and(|m| !m.is_empty());
    if !has_creds && !has_top_sigs {
        return None;
    }
    let mut sigs = creds
        .map(|c| c.thought_signatures.clone())
        .unwrap_or_default();
    if let Some(extra) = top_sigs {
        for (k, v) in extra {
            sigs.insert(k.clone(), v.clone());
        }
    }
    Some(GeminiCredentials {
        client_session_id: if has_creds {
            Some(client_session_id.to_string())
        } else {
            None
        },
        project_id: creds.and_then(|c| c.project_id.clone()),
        email: creds.and_then(|c| c.email.clone()),
        connection_id: creds.and_then(|c| c.connection_id.clone()),
        thought_signatures: sigs,
    })
}

fn build_kiro_credentials(
    creds: Option<&TranslateHotCredentials>,
    resolved_session_id: Option<&str>,
) -> Option<KiroCredentials> {
    if creds.is_none() && resolved_session_id.is_none() {
        return None;
    }
    Some(KiroCredentials {
        raw_headers: creds.and_then(|c| c.raw_headers.clone()),
        connection_id: creds.and_then(|c| c.connection_id.clone()),
        provider_specific_data: creds.and_then(|c| c.provider_specific_data.clone()),
        resolved_session_id: resolved_session_id.map(str::to_string),
    })
}

fn extract_api_key(creds: Option<&TranslateHotCredentials>) -> Option<&str> {
    let c = creds?;
    c.access_token
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| c.api_key.as_deref().filter(|s| !s.is_empty()))
}

struct OpenAITargetContext<'a> {
    target_format: &'a str,
    model: &'a str,
    body: &'a Value,
    stream: bool,
    gemini_creds: Option<&'a GeminiCredentials>,
    kiro_creds: Option<&'a KiroCredentials>,
    model_runtime_caps: Option<&'a RuntimeCapOverrides>,
}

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

fn translate_from_openai(
    ctx: OpenAITargetContext<'_>,
    entropy: &mut RequestEntropy,
    session_store: &mut SessionStore,
    replay_cache: &mut KiroReplayCache,
) -> (Value, Vec<(String, String)>, Option<String>) {
    match ctx.target_format {
        "claude" => {
            let (out, tool_entries) = openai_to_claude_request_with_overrides(
                ctx.model,
                ctx.body,
                ctx.stream,
                ctx.model_runtime_caps,
            );
            (out, tool_entries, None)
        }
        "gemini" => (
            openai_to_gemini_request(ctx.model, ctx.body, ctx.stream, ctx.gemini_creds, entropy),
            Vec::new(),
            None,
        ),
        "gemini-cli" => {
            let cli = openai_to_gemini_cli_request(ctx.model, ctx.body, ctx.stream, None, entropy);
            let wrapped =
                wrap_in_cloud_code_envelope(ctx.model, &cli, ctx.gemini_creds, false, entropy);
            (wrapped, Vec::new(), None)
        }
        "antigravity" => {
            let wrapped = openai_to_antigravity_request(
                ctx.model,
                ctx.body,
                ctx.stream,
                ctx.gemini_creds,
                entropy,
            )
            .unwrap_or_else(|_| ctx.body.clone());
            (wrapped, Vec::new(), None)
        }
        "vertex" => (
            openai_to_vertex_request(ctx.model, ctx.body, ctx.stream, ctx.gemini_creds, entropy),
            Vec::new(),
            None,
        ),
        "kiro" => {
            let kiro_out = openai_to_kiro_request_with_stores(
                ctx.model,
                ctx.body,
                ctx.stream,
                ctx.kiro_creds,
                entropy,
                session_store,
                replay_cache,
            );
            (
                kiro_out.payload.unwrap_or(Value::Null),
                kiro_out.tool_name_entries,
                Some(kiro_out.kiro_upstream_model),
            )
        }
        _ => (ctx.body.clone(), Vec::new(), None),
    }
}

/// Orchestrate the full request translation pipeline using `jrouter-core`'s internal stores.
pub fn translate_request_hot(input: TranslateHotInput) -> Option<TranslateHotOutput> {
    let mut session_store = global_session_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut replay_cache = global_replay_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    translate_request_hot_with_stores(input, &mut session_store, &mut replay_cache)
}

/// Clear all Kiro session replay cache state held by `jrouter-core`.
pub fn clear_translate_kiro_replay_cache() {
    global_replay_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    crate::concerns::kiro_replay::clear_kiro_session_replay_store();
}

/// Clear all session store state held by `jrouter-core`.
pub fn clear_translate_session_store() {
    global_session_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    crate::session::clear_session_store();
}

/// Orchestrate the full request translation pipeline with caller-supplied stores.
/// Returns `None` when `(source_format, target_format)` is outside the hot pair matrix.
pub fn translate_request_hot_with_stores(
    input: TranslateHotInput,
    session_store: &mut SessionStore,
    replay_cache: &mut KiroReplayCache,
) -> Option<TranslateHotOutput> {
    if !is_hot_pair(&input.source_format, &input.target_format) {
        return None;
    }

    let stream = input.stream.unwrap_or(true);
    let mut entropy = input.entropy.unwrap_or_default();
    let mut result = input.body.clone();
    let client_last_role = detect_client_last_role(&input.body);

    strip_content_types(&mut result, &input.strip_list);
    normalize_thinking_config(&mut result);
    ensure_tool_call_ids(&mut result);

    if input.target_format != "kiro" {
        fix_missing_tool_responses(&mut result);
    }

    let thinking_intent = capture_thinking(&result);

    let raw_headers = input
        .credentials
        .as_ref()
        .and_then(|c| c.raw_headers.as_ref());
    let client_session_id = if let Some(sid) = input.resolved_session_id.as_deref() {
        sid.to_string()
    } else {
        session_store
            .resolve_session_identity(
                &ResolveSessionOptions {
                    headers: raw_headers,
                    body: Some(&result),
                    connection_id: input.connection_id.as_deref(),
                    workspace_id: None,
                    scope: &input.target_format,
                },
                &mut entropy,
            )
            .session_id
    };

    let gemini_creds = build_gemini_credentials(
        input.credentials.as_ref(),
        input.thought_signatures.as_ref(),
        &client_session_id,
    );
    let kiro_creds = build_kiro_credentials(
        input.credentials.as_ref(),
        input.resolved_kiro_session_id.as_deref(),
    );

    let mut tool_name_entries: Vec<(String, String)> = Vec::new();
    let mut kiro_upstream_model: Option<String> = None;
    let mut openai_intermediate: Option<Value> = None;

    if input.source_format != input.target_format {
        if input.source_format == "claude" && input.target_format == "kiro" {
            let kiro_out = claude_to_kiro_request_with_stores(
                &input.model,
                &result,
                stream,
                kiro_creds.as_ref(),
                &mut entropy,
                session_store,
                replay_cache,
            );
            result = kiro_out.payload.unwrap_or(Value::Null);
            tool_name_entries = kiro_out.tool_name_entries;
            kiro_upstream_model = Some(kiro_out.kiro_upstream_model);
        } else {
            if input.source_format != "openai" && input.source_format == "claude" {
                result = claude_to_openai_request(&input.model, &result, stream);
                if input.capture_openai_intermediate && input.target_format != "openai" {
                    openai_intermediate = Some(result.clone());
                }
            }

            if input.target_format != "openai" {
                let model_caps = input
                    .model_runtime_caps
                    .as_ref()
                    .or(input.runtime_caps.as_ref());
                let (translated, entries, upstream) = translate_from_openai(
                    OpenAITargetContext {
                        target_format: &input.target_format,
                        model: &input.model,
                        body: &result,
                        stream,
                        gemini_creds: gemini_creds.as_ref(),
                        kiro_creds: kiro_creds.as_ref(),
                        model_runtime_caps: model_caps,
                    },
                    &mut entropy,
                    session_store,
                    replay_cache,
                );
                result = translated;
                tool_name_entries = entries;
                kiro_upstream_model = upstream;
            }
        }
    }

    let attached_tool_name_map = input.source_format != "claude"
        && input.target_format == "claude"
        && !tool_name_entries.is_empty();
    if attached_tool_name_map && let Some(obj) = result.as_object_mut() {
        obj.insert(
            "_toolNameMap".to_string(),
            Value::Object(Default::default()),
        );
    }

    let kiro_thinking_mapped_by_translator = input.target_format == "kiro"
        && matches!(input.source_format.as_str(), "openai" | "claude");
    if !kiro_thinking_mapped_by_translator {
        apply_thinking_with_overrides(
            &input.target_format,
            &input.model,
            &mut result,
            input.provider.as_deref(),
            thinking_intent.as_ref(),
            input.runtime_caps.as_ref(),
            None,
        );
    }

    if input.target_format == "openai" {
        let preserve = preserve_cache_control(input.provider.as_deref());
        filter_to_openai_format(&mut result, preserve);
    }

    if input.target_format == "claude" {
        let api_key = extract_api_key(input.credentials.as_ref());
        result = prepare_claude_request_with_overrides(
            &result,
            input.provider.as_deref(),
            api_key,
            input.connection_id.as_deref(),
            raw_headers,
            Some(client_session_id.as_str()),
            input.runtime_caps.as_ref(),
            &mut entropy,
        );
        if let Some(obj) = result.as_object_mut()
            && let Some(msgs_val) = obj.get_mut("messages")
            && let Some(msgs_arr) = msgs_val.as_array_mut()
        {
            let taken = std::mem::take(msgs_arr);
            *msgs_arr = ensure_trailing_user_turn(taken, client_last_role.as_deref());
        }
    }

    if attached_tool_name_map && let Some(obj) = result.as_object_mut() {
        remove_key_preserving_order(obj, "_toolNameMap");
    }

    if cloak_tools_on_oauth(input.provider.as_deref()) {
        let api_key = extract_api_key(input.credentials.as_ref());
        if api_key.is_some_and(|k| k.contains("sk-ant-oat")) {
            let (cloaked_body, cloak_entries) = cloak_claude_tools(&result);
            result = cloaked_body;
            if !cloak_entries.is_empty() {
                tool_name_entries = cloak_entries;
            }
        }
    }

    Some(TranslateHotOutput {
        body: result,
        client_session_id: if input.credentials.is_some() {
            Some(client_session_id)
        } else {
            None
        },
        tool_name_entries,
        kiro_upstream_model,
        openai_intermediate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::LimitsOverride;
    use serde_json::json;

    fn seeded_entropy() -> RequestEntropy {
        let mut e = RequestEntropy::default();
        e.now_iso = Some("2026-11-30T10:00:00.000Z".to_string());
        e.uuid_seed = Some(42);
        e.random_hex = Some("a1b2c3d4".to_string());
        e
    }

    #[test]
    fn non_hot_pair_returns_none() {
        let mut ss = SessionStore::new();
        let mut rc = KiroReplayCache::new();
        assert!(
            translate_request_hot_with_stores(
                TranslateHotInput {
                    source_format: "gemini".to_string(),
                    target_format: "claude".to_string(),
                    model: "claude-sonnet-4.5".to_string(),
                    body: json!({ "contents": [] }),
                    ..Default::default()
                },
                &mut ss,
                &mut rc,
            )
            .is_none()
        );
        assert!(
            translate_request_hot_with_stores(
                TranslateHotInput {
                    source_format: "openai".to_string(),
                    target_format: "cursor".to_string(),
                    model: "gpt-5.1".to_string(),
                    body: json!({ "messages": [] }),
                    ..Default::default()
                },
                &mut ss,
                &mut rc,
            )
            .is_none()
        );
    }

    #[test]
    fn strip_content_types_normalize_thinking_ensure_ids_and_fix_missing_responses() {
        let mut ss = SessionStore::new();
        let mut rc = KiroReplayCache::new();
        let input = TranslateHotInput {
            source_format: "openai".to_string(),
            target_format: "openai".to_string(),
            model: "gpt-5.1".to_string(),
            provider: Some("alicode".to_string()),
            strip_list: vec!["image".to_string(), "audio".to_string()],
            body: json!({
                "thinking": { "type": "enabled", "budget_tokens": 2048 },
                "reasoning_effort": "high",
                "messages": [
                    {
                        "role": "user",
                        "content": [
                            { "type": "text", "text": "keep me", "cache_control": { "type": "ephemeral" } },
                            { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAA" } },
                            { "type": "input_audio", "input_audio": { "data": "BBB", "format": "wav" } }
                        ]
                    },
                    {
                        "role": "user",
                        "content": [
                            { "type": "image", "source": { "type": "base64", "data": "CCC" } }
                        ]
                    },
                    {
                        "role": "assistant",
                        "tool_calls": [
                            { "function": { "name": "lookup", "arguments": { "q": "rust" } } }
                        ]
                    },
                    {
                        "role": "user",
                        "content": "next question"
                    },
                    {
                        "role": "assistant",
                        "content": "not ending on user"
                    }
                ]
            }),
            entropy: Some(seeded_entropy()),
            ..Default::default()
        };

        let out = translate_request_hot_with_stores(input, &mut ss, &mut rc).expect("hot");
        // Last message was assistant -> normalizeThinkingConfig removed `thinking` before captureThinking,
        // while reasoning_effort survived and was re-applied by applyThinking.
        assert!(out.body.get("thinking").is_none());
        assert_eq!(out.body["reasoning_effort"], json!("high"));

        let msgs = out.body["messages"].as_array().expect("messages");
        // First user msg kept text + cache_control (alicode preserveCacheControl: true) and stripped image/audio.
        assert_eq!(
            msgs[0]["content"],
            json!([{ "type": "text", "text": "keep me", "cache_control": { "type": "ephemeral" } }])
        );
        // Second user msg had only image -> emptied to "" and then pruned by filterToOpenAIFormat.
        // Assistant tool_call got deterministic id and serialized arguments, followed by synthetic tool msg.
        assert_eq!(msgs[1]["role"], json!("assistant"));
        assert_eq!(
            msgs[1]["tool_calls"][0]["id"],
            json!("call_msg2_tc0_lookup")
        );
        assert_eq!(
            msgs[1]["tool_calls"][0]["function"]["arguments"],
            json!("{\"q\":\"rust\"}")
        );
        assert_eq!(
            msgs[2],
            json!({ "role": "tool", "tool_call_id": "call_msg2_tc0_lookup", "content": "" })
        );
        assert_eq!(msgs[3]["content"], json!("next question"));
    }

    #[test]
    fn two_hop_claude_to_gemini_captures_openai_intermediate_and_session_and_thinking() {
        let mut ss = SessionStore::new();
        let mut rc = KiroReplayCache::new();
        let input = TranslateHotInput {
            source_format: "claude".to_string(),
            target_format: "gemini".to_string(),
            model: "gemini-2.5-pro".to_string(),
            provider: Some("gemini".to_string()),
            stream: Some(true),
            capture_openai_intermediate: true,
            credentials: Some(TranslateHotCredentials {
                raw_headers: Some(json!({ "x-session-id": "sess-g25" })),
                thought_signatures: HashMap::from([(
                    "tu_1".to_string(),
                    "CACHED_SIG_1".to_string(),
                )]),
                ..Default::default()
            }),
            body: json!({
                "max_tokens": 1024,
                "thinking": { "type": "enabled", "budget_tokens": 4096 },
                "system": "Be concise.",
                "messages": [
                    { "role": "user", "content": "start" },
                    {
                        "role": "assistant",
                        "content": [
                            { "type": "tool_use", "id": "tu_1", "name": "read", "input": { "p": "a" } }
                        ]
                    },
                    {
                        "role": "user",
                        "content": [
                            { "type": "tool_result", "tool_use_id": "tu_1", "content": "{\"ok\":true}" }
                        ]
                    },
                    { "role": "user", "content": "summarize" }
                ]
            }),
            entropy: Some(seeded_entropy()),
            ..Default::default()
        };

        let out = translate_request_hot_with_stores(input, &mut ss, &mut rc).expect("hot");
        assert_eq!(out.client_session_id.as_deref(), Some("sess-g25"));
        assert!(out.kiro_upstream_model.is_none());

        let intermediate = out
            .openai_intermediate
            .expect("openaiIntermediate populated");
        assert_eq!(intermediate["model"], json!("gemini-2.5-pro"));
        assert_eq!(intermediate["messages"][0]["role"], json!("system"));

        assert_eq!(
            out.body["generationConfig"]["thinkingConfig"],
            json!({ "thinkingBudget": 4096, "includeThoughts": true })
        );
        assert_eq!(
            out.body["contents"][1]["parts"][0]["thoughtSignature"],
            json!("CACHED_SIG_1")
        );
    }

    #[test]
    fn direct_claude_to_kiro_skips_fix_missing_and_apply_thinking() {
        let mut ss = SessionStore::new();
        let mut rc = KiroReplayCache::new();
        let input = TranslateHotInput {
            source_format: "claude".to_string(),
            target_format: "kiro".to_string(),
            model: "claude-sonnet-4.5-thinking".to_string(),
            provider: Some("kiro".to_string()),
            connection_id: Some("conn-kiro".to_string()),
            credentials: Some(TranslateHotCredentials {
                raw_headers: Some(json!({ "x-session-id": "sess-kiro-1" })),
                connection_id: Some("conn-kiro".to_string()),
                ..Default::default()
            }),
            body: json!({
                "max_tokens": 8192,
                "thinking": { "type": "enabled", "budget_tokens": 2048 },
                "tools": [
                    { "name": "my.tool/run", "description": "Run", "input_schema": { "type": "object", "properties": {} } }
                ],
                "messages": [
                    { "role": "user", "content": "hello" },
                    {
                        "role": "assistant",
                        "content": [
                            { "type": "tool_use", "id": "tu_unanswered", "name": "my.tool/run", "input": {} }
                        ]
                    },
                    { "role": "user", "content": "continue" }
                ]
            }),
            entropy: Some(seeded_entropy()),
            ..Default::default()
        };

        let out = translate_request_hot_with_stores(input, &mut ss, &mut rc).expect("hot");
        assert_eq!(
            out.kiro_upstream_model.as_deref(),
            Some("claude-sonnet-4.5")
        );
        assert_eq!(out.client_session_id.as_deref(), Some("sess-kiro-1"));
        assert_eq!(
            out.tool_name_entries,
            vec![("my_tool_run".to_string(), "my.tool/run".to_string())]
        );
        assert!(out.openai_intermediate.is_none());
        // applyThinking must NOT add top-level `thinking` on Kiro payload
        assert!(out.body.get("thinking").is_none());
        assert!(out.body.get("systemPrompt").is_none());
        // fixMissingToolResponses must NOT run for Kiro; kiro_conversation canonicalizer folds
        // the unanswered tool_use into assistant text rather than pairing a synthetic tool_result.
        let serialized = serde_json::to_string(&out.body).unwrap_or_default();
        assert!(!serialized.contains("[No response received]"));
        assert!(!serialized.contains("\"toolResults\""));
        assert!(serialized.contains("my_tool_run"));
        let hist0_content =
            out.body["conversationState"]["history"][0]["userInputMessage"]["content"]
                .as_str()
                .unwrap_or("");
        assert!(hist0_content.contains("<max_thinking_length>2048</max_thinking_length>"));
    }

    #[test]
    fn openai_to_kiro_skips_apply_thinking_and_fix_missing() {
        let mut ss = SessionStore::new();
        let mut rc = KiroReplayCache::new();
        let input = TranslateHotInput {
            source_format: "openai".to_string(),
            target_format: "kiro".to_string(),
            model: "claude-sonnet-5-thinking".to_string(),
            provider: Some("kiro".to_string()),
            connection_id: Some("conn-o2k".to_string()),
            credentials: Some(TranslateHotCredentials {
                raw_headers: Some(json!({ "x-session-id": "sess-o2k-1" })),
                connection_id: Some("conn-o2k".to_string()),
                ..Default::default()
            }),
            body: json!({
                "reasoning_effort": "high",
                "messages": [
                    { "role": "user", "content": "start" },
                    {
                        "role": "assistant",
                        "tool_calls": [
                            { "id": "call_orphan", "type": "function", "function": { "name": "ping", "arguments": "{}" } }
                        ]
                    },
                    { "role": "user", "content": "next" }
                ]
            }),
            entropy: Some(seeded_entropy()),
            ..Default::default()
        };

        let out = translate_request_hot_with_stores(input, &mut ss, &mut rc).expect("hot");
        assert!(out.body.get("thinking").is_none());
        assert!(out.body.get("reasoning_effort").is_none());
        let serialized = serde_json::to_string(&out.body).unwrap_or_default();
        assert!(!serialized.contains("[No response received]"));
        // If fixMissingToolResponses had run, it would have injected role:"tool" and paired call_orphan
        // into toolResults; skipping it lets Kiro canonicalize fold the orphan into assistant text.
        assert!(!serialized.contains("\"toolResults\""));
        assert!(serialized.contains("<thinking_mode>enabled</thinking_mode>"));
    }

    #[test]
    fn direct_claude_to_openai_does_not_capture_openai_intermediate() {
        let mut ss = SessionStore::new();
        let mut rc = KiroReplayCache::new();
        let input = TranslateHotInput {
            source_format: "claude".to_string(),
            target_format: "openai".to_string(),
            model: "gpt-5.1".to_string(),
            capture_openai_intermediate: true,
            body: json!({
                "max_tokens": 512,
                "messages": [{ "role": "user", "content": "hello" }]
            }),
            entropy: Some(seeded_entropy()),
            ..Default::default()
        };

        let out = translate_request_hot_with_stores(input, &mut ss, &mut rc).expect("hot");
        assert!(out.openai_intermediate.is_none());
        assert_eq!(out.body["model"], json!("gpt-5.1"));
    }

    #[test]
    fn openai_to_claude_oauth_without_tools_omits_tool_name_map_from_cch() {
        let mut ss = SessionStore::new();
        let mut rc = KiroReplayCache::new();
        let input = TranslateHotInput {
            source_format: "openai".to_string(),
            target_format: "claude".to_string(),
            model: "claude-opus-4-6".to_string(),
            provider: Some("claude".to_string()),
            credentials: Some(TranslateHotCredentials {
                access_token: Some("sk-ant-oat01-token".to_string()),
                raw_headers: Some(
                    json!({ "x-claude-code-session-id": "11111111-2222-3333-4444-555555555555" }),
                ),
                ..Default::default()
            }),
            body: json!({
                "max_tokens": 1024,
                "messages": [{ "role": "user", "content": "hello" }]
            }),
            entropy: Some(seeded_entropy()),
            ..Default::default()
        };

        let out = translate_request_hot_with_stores(input, &mut ss, &mut rc).expect("hot");
        assert!(out.tool_name_entries.is_empty());
        // Verify billing header cch was computed WITHOUT _toolNameMap in the hashed payload
        let mut body_without_cloaking = out.body.clone();
        if let Some(obj) = body_without_cloaking.as_object_mut() {
            if let Some(Value::Array(sys)) = obj.get_mut("system")
                && !sys.is_empty()
            {
                sys.remove(0);
            }
            obj.remove("metadata");
        }
        let mut expected_entropy = seeded_entropy();
        let expected_billing = crate::formats::claude::generate_billing_header(
            &body_without_cloaking,
            &mut expected_entropy,
        );
        assert_eq!(
            out.body["system"][0]["text"],
            Value::String(expected_billing)
        );
    }

    #[test]
    fn global_translate_stores_share_and_clear_kiro_replay_cache() {
        clear_translate_kiro_replay_cache();
        let make_turn = |user_text: &str, now_iso: &str| {
            let mut e = seeded_entropy();
            e.now_iso = Some(now_iso.to_string());
            TranslateHotInput {
                source_format: "openai".to_string(),
                target_format: "kiro".to_string(),
                model: "claude-sonnet-4.5".to_string(),
                provider: Some("kiro".to_string()),
                connection_id: Some("conn-global-replay".to_string()),
                credentials: Some(TranslateHotCredentials {
                    raw_headers: Some(json!({ "x-session-id": "global-replay-1" })),
                    connection_id: Some("conn-global-replay".to_string()),
                    ..Default::default()
                }),
                body: json!({
                    "messages": [
                        { "role": "user", "content": user_text },
                        { "role": "assistant", "content": "ack" },
                        { "role": "user", "content": "follow-up" }
                    ]
                }),
                entropy: Some(e),
                ..Default::default()
            }
        };

        let t1 = translate_request_hot(make_turn("original msg0", "2026-11-30T10:00:00.000Z"))
            .expect("t1");
        let t2 = translate_request_hot(make_turn("mutated msg0", "2026-11-30T11:00:00.000Z"))
            .expect("t2");
        let h0_t1 = t1.body["conversationState"]["history"][0].clone();
        let h0_t2 = t2.body["conversationState"]["history"][0].clone();
        assert_eq!(h0_t2, h0_t1, "second turn should replay frozen msg0");

        clear_translate_kiro_replay_cache();
        let t3 = translate_request_hot(make_turn("mutated msg0", "2026-11-30T12:00:00.000Z"))
            .expect("t3");
        let h0_t3 = t3.body["conversationState"]["history"][0].clone();
        assert_ne!(
            h0_t3, h0_t1,
            "after clear, msg0 must not replay stale cache"
        );
    }

    #[test]
    fn openai_to_claude_runs_prepare_trailing_turn_overrides_and_oauth_cloaking() {
        let mut ss = SessionStore::new();
        let mut rc = KiroReplayCache::new();
        let input = TranslateHotInput {
            source_format: "openai".to_string(),
            target_format: "claude".to_string(),
            model: "claude-opus-4-6".to_string(),
            provider: Some("claude".to_string()),
            connection_id: Some("conn-c".to_string()),
            credentials: Some(TranslateHotCredentials {
                access_token: Some("sk-ant-oat01-test-token".to_string()),
                raw_headers: Some(
                    json!({ "x-claude-code-session-id": "11111111-2222-3333-4444-555555555555" }),
                ),
                ..Default::default()
            }),
            runtime_caps: Some(RuntimeCapOverrides {
                manual_limits: Some(LimitsOverride {
                    context_window: None,
                    max_output: Some(4321),
                }),
                ..Default::default()
            }),
            body: json!({
                "max_tokens": 99999,
                "reasoning_effort": "high",
                "tools": [
                    {
                        "type": "function",
                        "function": {
                            "name": "get_weather",
                            "description": "Weather",
                            "parameters": { "type": "object", "properties": {} }
                        }
                    }
                ],
                "tool_choice": { "type": "function", "function": { "name": "get_weather" } },
                "messages": [
                    { "role": "user", "content": "hi" },
                    { "role": "assistant", "content": "working" },
                    { "role": "user", "content": "   " }
                ]
            }),
            entropy: Some(seeded_entropy()),
            ..Default::default()
        };

        let out = translate_request_hot_with_stores(input, &mut ss, &mut rc).expect("hot");
        assert_eq!(
            out.client_session_id.as_deref(),
            Some("claude:11111111-2222-3333-4444-555555555555")
        );
        // Runtime manual_limits maxOutput=4321 clamped max_tokens
        assert_eq!(out.body["max_tokens"], json!(4321));
        // Emptied trailing user turn restored "Continue."
        let msgs = out.body["messages"].as_array().expect("messages");
        assert_eq!(
            msgs.last().and_then(|m| m.get("role")),
            Some(&json!("user"))
        );
        assert_eq!(
            msgs.last().unwrap()["content"][0]["text"],
            json!("Continue.")
        );
        // Cloaked client tool + forced tool_choice + billing header
        assert_eq!(
            out.tool_name_entries,
            vec![("get_weather_ide".to_string(), "get_weather".to_string())]
        );
        assert_eq!(out.body["tools"][0]["name"], json!("get_weather_ide"));
        assert_eq!(
            out.body["tool_choice"],
            json!({ "type": "tool", "name": "get_weather_ide" })
        );
        let billing = out.body["system"][0]["text"].as_str().unwrap_or("");
        assert!(billing.starts_with("x-anthropic-billing-header:"));
    }
}
