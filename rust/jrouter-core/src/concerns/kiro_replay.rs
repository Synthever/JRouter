use crate::concerns::json::js_truthy;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

const MAX_SESSION_STARTS: usize = 5000;
const SESSION_TTL_MS: u64 = 2 * 60 * 60 * 1000;

#[derive(Debug, Clone, Default)]
pub struct KiroReplayInput {
    pub conversation_id: Option<String>,
    pub connection_id: Option<String>,
    pub model_id: String,
    pub system_prompt: String,
    pub content_prefix: String,
    pub current_content_prefix: String,
    pub history: Vec<Value>,
    pub current_message: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KiroReplayOutput {
    pub history: Vec<Value>,
    pub current_message: Value,
    pub replayed: bool,
}

#[derive(Debug, Clone)]
struct ReplayEntry {
    session_start: Value,
    model_id: String,
    system_prompt: String,
    last_used: u64,
}

#[derive(Debug, Default)]
pub struct KiroReplayCache {
    entries: HashMap<String, ReplayEntry>,
    order: VecDeque<String>,
}

static GLOBAL_REPLAY_CACHE: OnceLock<Mutex<KiroReplayCache>> = OnceLock::new();

fn global_replay_cache() -> &'static Mutex<KiroReplayCache> {
    GLOBAL_REPLAY_CACHE.get_or_init(|| Mutex::new(KiroReplayCache::new()))
}

pub fn apply_kiro_session_replay(input: KiroReplayInput, now_ms: u64) -> KiroReplayOutput {
    let mut cache = global_replay_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cache.apply(input, now_ms)
}

pub fn clear_kiro_session_replay_store() {
    let mut cache = global_replay_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cache.clear();
}

fn session_key(connection_id: Option<&str>, conversation_id: Option<&str>) -> String {
    format!(
        "{}:{}",
        connection_id.unwrap_or(""),
        conversation_id.unwrap_or("")
    )
}

fn ensure_user_message_model_id(message: &mut Value, model_id: &str) {
    if model_id.is_empty() {
        return;
    }
    if let Some(u) = message
        .get_mut("userInputMessage")
        .and_then(Value::as_object_mut)
        && !u.get("modelId").is_some_and(js_truthy)
    {
        u.insert("modelId".to_string(), Value::String(model_id.to_string()));
    }
}

fn ensure_history_model_ids(history: &mut [Value], model_id: &str) {
    for item in history {
        ensure_user_message_model_id(item, model_id);
    }
}

fn prefix_user_message(message: Option<Value>, content_prefix: &str, model_id: &str) -> Value {
    let mut out = match message {
        Some(v) if js_truthy(&v) => v,
        _ => json!({ "userInputMessage": { "content": "" } }),
    };
    if !out
        .get("userInputMessage")
        .is_some_and(Value::is_object)
    {
        if !out.is_object() {
            out = Value::Object(Map::new());
        }
        if let Some(obj) = out.as_object_mut() {
            obj.insert(
                "userInputMessage".to_string(),
                json!({ "content": "" }),
            );
        }
    }
    ensure_user_message_model_id(&mut out, model_id);
    if !content_prefix.is_empty()
        && let Some(u) = out
            .get_mut("userInputMessage")
            .and_then(Value::as_object_mut)
    {
        let content = u
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("");
        let next = if content.is_empty() {
            content_prefix.to_string()
        } else {
            format!("{content_prefix}\n\n{content}")
        };
        u.insert("content".to_string(), Value::String(next));
    }
    out
}

fn find_first_user_index(history: &[Value]) -> Option<usize> {
    history
        .iter()
        .position(|item| item.get("userInputMessage").is_some_and(js_truthy))
}

fn has_tool_results(message: &Value) -> bool {
    message
        .get("userInputMessage")
        .and_then(|u| u.get("userInputMessageContext"))
        .and_then(|c| c.get("toolResults"))
        .and_then(Value::as_array)
        .is_some_and(|r| !r.is_empty())
}

fn can_replace_session_start(history: &[Value], first_user_index: Option<usize>) -> bool {
    first_user_index == Some(0) && history.first().is_some_and(|h| !has_tool_results(h))
}

impl KiroReplayCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    fn evict_expired(&mut self, now_ms: u64) {
        if self.entries.is_empty() {
            return;
        }
        let expired: Vec<String> = self
            .entries
            .iter()
            .filter_map(|(k, v)| {
                if now_ms.saturating_sub(v.last_used) > SESSION_TTL_MS {
                    Some(k.clone())
                } else {
                    None
                }
            })
            .collect();
        if !expired.is_empty() {
            for k in &expired {
                self.entries.remove(k);
            }
            self.order.retain(|k| self.entries.contains_key(k));
        }
    }

    fn remember_session_start(
        &mut self,
        key: String,
        session_start: Value,
        model_id: String,
        system_prompt: String,
        now_ms: u64,
    ) {
        self.evict_expired(now_ms);
        while self.entries.len() >= MAX_SESSION_STARTS {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        if !self.entries.contains_key(&key) {
            self.order.push_back(key.clone());
        }
        self.entries.insert(
            key,
            ReplayEntry {
                session_start,
                model_id,
                system_prompt,
                last_used: now_ms,
            },
        );
    }

    /// Port of `applyKiroSessionReplay` (`open-sse/utils/kiroSessionReplay.js`).
    pub fn apply(&mut self, input: KiroReplayInput, now_ms: u64) -> KiroReplayOutput {
        let conv_id = input
            .conversation_id
            .as_deref()
            .filter(|s| !s.is_empty());
        let key = session_key(input.connection_id.as_deref(), conv_id);

        let mut base_history = input.history;
        let base_current = input
            .current_message
            .filter(js_truthy)
            .unwrap_or_else(|| json!({ "userInputMessage": { "content": "" } }));

        if conv_id.is_some()
            && let Some(existing) = self.entries.get_mut(&key)
            && existing.model_id == input.model_id
            && existing.system_prompt == input.system_prompt
        {
            existing.last_used = now_ms;
            let mut session_start = existing.session_start.clone();
            ensure_user_message_model_id(&mut session_start, &input.model_id);
            let first_user_index = find_first_user_index(&base_history);
            if can_replace_session_start(&base_history, first_user_index) {
                base_history[0] = session_start;
            } else {
                base_history.insert(0, session_start);
                if base_history.len() == 1 {
                    base_history.push(json!({ "assistantResponseMessage": { "content": "..." } }));
                }
            }
            ensure_history_model_ids(&mut base_history, &input.model_id);
            let current_message = prefix_user_message(
                Some(base_current),
                &input.current_content_prefix,
                &input.model_id,
            );
            return KiroReplayOutput {
                history: base_history,
                current_message,
                replayed: true,
            };
        }

        let first_user_index = find_first_user_index(&base_history);
        let session_start: Value;
        let mut next_current = base_current.clone();
        ensure_user_message_model_id(&mut next_current, &input.model_id);

        if can_replace_session_start(&base_history, first_user_index) {
            session_start = prefix_user_message(
                Some(base_history[0].clone()),
                &input.content_prefix,
                &input.model_id,
            );
            base_history[0] = session_start.clone();
            next_current = prefix_user_message(
                Some(base_current),
                &input.current_content_prefix,
                &input.model_id,
            );
        } else if first_user_index.is_some() {
            session_start = prefix_user_message(
                Some(json!({ "userInputMessage": { "content": "", "modelId": input.model_id } })),
                &input.content_prefix,
                &input.model_id,
            );
            base_history.insert(0, session_start.clone());
            next_current = prefix_user_message(
                Some(base_current),
                &input.current_content_prefix,
                &input.model_id,
            );
        } else {
            session_start =
                prefix_user_message(Some(base_current), &input.content_prefix, &input.model_id);
            next_current = session_start.clone();
        }

        if conv_id.is_some() {
            self.remember_session_start(
                key,
                session_start,
                input.model_id.clone(),
                input.system_prompt,
                now_ms,
            );
        }

        ensure_history_model_ids(&mut base_history, &input.model_id);
        KiroReplayOutput {
            history: base_history,
            current_message: next_current,
            replayed: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn first_turn_freezes_msg0_and_second_turn_replays_exact_history_0() {
        let mut cache = KiroReplayCache::new();
        let first = cache.apply(
            KiroReplayInput {
                conversation_id: Some("conv-1".to_string()),
                connection_id: Some("conn-1".to_string()),
                model_id: "claude-sonnet-4.5".to_string(),
                system_prompt: "<thinking_mode>enabled</thinking_mode>".to_string(),
                content_prefix:
                    "<thinking_mode>enabled</thinking_mode>\n\n[Context: Current time is t1]"
                        .to_string(),
                current_content_prefix: "[Context: Current time is t1]".to_string(),
                history: Vec::new(),
                current_message: Some(json!({ "userInputMessage": { "content": "first turn" } })),
            },
            1_000,
        );
        assert!(!first.replayed);
        let frozen_msg0 = first.current_message.clone();

        let second = cache.apply(
            KiroReplayInput {
                conversation_id: Some("conv-1".to_string()),
                connection_id: Some("conn-1".to_string()),
                model_id: "claude-sonnet-4.5".to_string(),
                system_prompt: "<thinking_mode>enabled</thinking_mode>".to_string(),
                content_prefix:
                    "<thinking_mode>enabled</thinking_mode>\n\n[Context: Current time is t2]"
                        .to_string(),
                current_content_prefix: "[Context: Current time is t2]".to_string(),
                history: vec![
                    json!({ "userInputMessage": { "content": "client modified first turn" } }),
                    json!({ "assistantResponseMessage": { "content": "reply 1" } }),
                ],
                current_message: Some(json!({ "userInputMessage": { "content": "second turn" } })),
            },
            2_000,
        );
        assert!(second.replayed);
        assert_eq!(second.history[0], frozen_msg0);
        assert_eq!(
            second.current_message["userInputMessage"]["content"],
            json!("[Context: Current time is t2]\n\nsecond turn")
        );

        cache.clear();
        let after_clear = cache.apply(
            KiroReplayInput {
                conversation_id: Some("conv-1".to_string()),
                connection_id: Some("conn-1".to_string()),
                model_id: "claude-sonnet-4.5".to_string(),
                system_prompt: "<thinking_mode>enabled</thinking_mode>".to_string(),
                content_prefix: "prefix".to_string(),
                current_content_prefix: "cur".to_string(),
                history: Vec::new(),
                current_message: Some(json!({ "userInputMessage": { "content": "fresh" } })),
            },
            3_000,
        );
        assert!(!after_clear.replayed);
    }

    #[test]
    fn replay_does_not_replace_history_0_when_it_carries_tool_results() {
        let mut cache = KiroReplayCache::new();
        let first = cache.apply(
            KiroReplayInput {
                conversation_id: Some("conv-tool".to_string()),
                connection_id: Some("conn-1".to_string()),
                model_id: "claude-opus-5".to_string(),
                system_prompt: String::new(),
                content_prefix: "[Context: Current time is t1]".to_string(),
                current_content_prefix: "[Context: Current time is t1]".to_string(),
                history: Vec::new(),
                current_message: Some(
                    json!({ "userInputMessage": { "content": "frozen start" } }),
                ),
            },
            1_000,
        );
        let frozen = first.current_message;

        let second = cache.apply(
            KiroReplayInput {
                conversation_id: Some("conv-tool".to_string()),
                connection_id: Some("conn-1".to_string()),
                model_id: "claude-opus-5".to_string(),
                system_prompt: String::new(),
                content_prefix: "[Context: Current time is t2]".to_string(),
                current_content_prefix: "[Context: Current time is t2]".to_string(),
                history: vec![json!({
                    "userInputMessage": {
                        "content": "Tool results provided.",
                        "userInputMessageContext": {
                            "toolResults": [{ "toolUseId": "t1", "status": "success", "content": [{ "text": "kept" }] }]
                        }
                    }
                })],
                current_message: Some(json!({ "userInputMessage": { "content": "next" } })),
            },
            2_000,
        );
        assert!(second.replayed);
        assert_eq!(second.history.len(), 2);
        assert_eq!(second.history[0], frozen);
        assert_eq!(
            second.history[1]["userInputMessage"]["userInputMessageContext"]["toolResults"][0]
                ["toolUseId"],
            json!("t1")
        );
    }

    #[test]
    fn replay_inserts_assistant_placeholder_when_history_only_has_frozen_start() {
        let mut cache = KiroReplayCache::new();
        let first = cache.apply(
            KiroReplayInput {
                conversation_id: Some("conv-asst".to_string()),
                connection_id: None,
                model_id: "claude-sonnet-4.5".to_string(),
                system_prompt: String::new(),
                content_prefix: "p1".to_string(),
                current_content_prefix: "p1".to_string(),
                history: Vec::new(),
                current_message: Some(json!({ "userInputMessage": { "content": "hi" } })),
            },
            1_000,
        );
        assert!(!first.replayed);

        let second = cache.apply(
            KiroReplayInput {
                conversation_id: Some("conv-asst".to_string()),
                connection_id: None,
                model_id: "claude-sonnet-4.5".to_string(),
                system_prompt: String::new(),
                content_prefix: "p2".to_string(),
                current_content_prefix: "p2".to_string(),
                history: Vec::new(),
                current_message: Some(json!({ "userInputMessage": { "content": "hi2" } })),
            },
            2_000,
        );
        assert!(second.replayed);
        assert_eq!(second.history.len(), 2);
        assert_eq!(
            second.history[1]["assistantResponseMessage"]["content"],
            json!("...")
        );
    }
}
