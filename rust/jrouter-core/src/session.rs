use crate::concerns::json::safe_parse_json_str;
use crate::entropy::RequestEntropy;
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

const MAX_SESSIONS: usize = 1000;
const MAX_ASSISTANT_SESSIONS: usize = 5000;
const MAX_CONTINUATION_SESSIONS: usize = 5000;
const ASSISTANT_MIN_LEN: usize = 50;
const ASSISTANT_CAP_LEN: usize = 50;
const SESSION_TTL_MS: u64 = 2 * 60 * 60 * 1000;

const SESSION_HEADER_KEYS: [&str; 4] = [
    "x-session-id",
    "session-id",
    "session_id",
    "x-amp-thread-id",
];
const CLAUDE_CODE_SESSION_HEADER: &str = "x-claude-code-session-id";

#[derive(Debug, Clone, Default)]
pub struct ResolveSessionOptions<'a> {
    pub headers: Option<&'a Value>,
    pub body: Option<&'a Value>,
    pub connection_id: Option<&'a str>,
    pub workspace_id: Option<&'a str>,
    pub scope: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionIdentity {
    pub session_id: String,
    pub ephemeral: bool,
}

#[derive(Debug, Clone)]
struct StoreEntry {
    id: String,
    last_used: u64,
}

#[derive(Debug, Default)]
struct LruStore {
    entries: HashMap<String, StoreEntry>,
    order: VecDeque<String>,
    cap: usize,
}

impl LruStore {
    fn new(cap: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            cap,
        }
    }

    fn clear(&mut self) {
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

    fn get(&mut self, key: &str, now_ms: u64, touch_lru: bool) -> Option<String> {
        let id = {
            let entry = self.entries.get_mut(key)?;
            entry.last_used = now_ms;
            entry.id.clone()
        };
        if touch_lru {
            if let Some(pos) = self.order.iter().position(|k| k == key) {
                self.order.remove(pos);
            }
            self.order.push_back(key.to_string());
        }
        Some(id)
    }

    fn insert(&mut self, key: String, id: String, now_ms: u64) {
        self.evict_expired(now_ms);
        while self.entries.len() >= self.cap {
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
            StoreEntry {
                id,
                last_used: now_ms,
            },
        );
    }
}

#[derive(Debug)]
pub struct SessionStore {
    runtime_sessions: LruStore,
    assistant_sessions: LruStore,
    continuation_sessions: LruStore,
}

impl Default for SessionStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionStore {
    pub fn new() -> Self {
        Self {
            runtime_sessions: LruStore::new(MAX_SESSIONS),
            assistant_sessions: LruStore::new(MAX_ASSISTANT_SESSIONS),
            continuation_sessions: LruStore::new(MAX_CONTINUATION_SESSIONS),
        }
    }

    pub fn clear(&mut self) {
        self.runtime_sessions.clear();
        self.assistant_sessions.clear();
        self.continuation_sessions.clear();
    }

    pub fn derive_session_id(
        &mut self,
        connection_id: Option<&str>,
        entropy: &mut RequestEntropy,
    ) -> String {
        let Some(conn_id) = connection_id.filter(|s| !s.is_empty()) else {
            return generate_binary_style_id(entropy);
        };
        let now_ms = entropy.now_millis();
        if let Some(existing) = self.runtime_sessions.get(conn_id, now_ms, false) {
            return existing;
        }
        let session_id = generate_binary_style_id(entropy);
        self.runtime_sessions
            .insert(conn_id.to_string(), session_id.clone(), now_ms);
        session_id
    }

    fn assistant_text_session_id(
        &mut self,
        scope: &str,
        body: Option<&Value>,
        entropy: &mut RequestEntropy,
    ) -> Option<String> {
        let text = accumulate_assistant_text(body);
        if text.encode_utf16().count() < ASSISTANT_MIN_LEN {
            return None;
        }
        let prefix: String = text.chars().take(ASSISTANT_CAP_LEN).collect();
        let hash = sha16(&format!("{scope}:{prefix}"));
        let now_ms = entropy.now_millis();
        if let Some(existing) = self.assistant_sessions.get(&hash, now_ms, false) {
            return Some(existing);
        }
        let session_id = generate_binary_style_id(entropy);
        self.assistant_sessions
            .insert(hash, session_id.clone(), now_ms);
        Some(session_id)
    }

    pub fn resolve_session_identity(
        &mut self,
        opts: &ResolveSessionOptions<'_>,
        entropy: &mut RequestEntropy,
    ) -> SessionIdentity {
        if let Some(client) = extract_client_session_id(opts.headers, opts.body, opts.scope) {
            return SessionIdentity {
                session_id: client,
                ephemeral: false,
            };
        }
        if opts.scope != "kiro" {
            let scoped = format!("{}:{}", opts.scope, opts.connection_id.unwrap_or(""));
            if let Some(from_assistant) =
                self.assistant_text_session_id(&scoped, opts.body, entropy)
            {
                return SessionIdentity {
                    session_id: from_assistant,
                    ephemeral: false,
                };
            }
        }
        if let Some(ws) = normalize_session_id(opts.workspace_id) {
            return SessionIdentity {
                session_id: ws,
                ephemeral: false,
            };
        }
        if opts.scope == "kiro" {
            return SessionIdentity {
                session_id: generate_binary_style_id(entropy),
                ephemeral: true,
            };
        }
        SessionIdentity {
            session_id: self.derive_session_id(opts.connection_id, entropy),
            ephemeral: false,
        }
    }

    pub fn resolve_continuation_id(
        &mut self,
        session_id: Option<&str>,
        connection_id: Option<&str>,
        scope: &str,
        ephemeral: bool,
        entropy: &mut RequestEntropy,
    ) -> String {
        if ephemeral {
            return entropy.next_uuid();
        }
        let key = format!(
            "{scope}:{}:{}",
            connection_id.unwrap_or(""),
            session_id.unwrap_or("")
        );
        let now_ms = entropy.now_millis();
        if let Some(existing) = self.continuation_sessions.get(&key, now_ms, true) {
            return existing;
        }
        let continuation_id = entropy.next_uuid();
        self.continuation_sessions
            .insert(key, continuation_id.clone(), now_ms);
        continuation_id
    }
}

struct SessionRegexes {
    claude_code_session: Option<Regex>,
    antigravity_conv: Option<Regex>,
}

static SESSION_REGEXES: OnceLock<SessionRegexes> = OnceLock::new();
static GLOBAL_STORE: OnceLock<Mutex<SessionStore>> = OnceLock::new();

fn regexes() -> &'static SessionRegexes {
    SESSION_REGEXES.get_or_init(|| SessionRegexes {
        claude_code_session: Regex::new(r"_session_([a-f0-9-]+)\z").ok(),
        antigravity_conv: Regex::new(r"(?i)\A[a-z]+/([0-9a-f-]{36})/").ok(),
    })
}

fn global_store() -> &'static Mutex<SessionStore> {
    GLOBAL_STORE.get_or_init(|| Mutex::new(SessionStore::new()))
}

pub fn clear_session_store() {
    let mut store = global_store().lock().unwrap_or_else(|e| e.into_inner());
    store.clear();
}

pub fn generate_binary_style_id(entropy: &mut RequestEntropy) -> String {
    format!("{}{}", entropy.next_uuid(), entropy.now_millis())
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(char::from(HEX[(b >> 4) as usize]));
        s.push(char::from(HEX[(b & 0x0f) as usize]));
    }
    s
}

fn sha16(text: &str) -> String {
    let hash: [u8; 32] = Sha256::digest(text.as_bytes()).into();
    encode_hex(&hash[..8])
}

pub fn normalize_session_id(value: Option<&str>) -> Option<String> {
    let v = value?.trim();
    if v.is_empty() || v.len() > 256 {
        None
    } else {
        Some(v.to_string())
    }
}

fn normalize_session_id_value(value: Option<&Value>) -> Option<String> {
    normalize_session_id(value.and_then(Value::as_str))
}

fn extract_claude_code_session(user_id: Option<&str>) -> Option<String> {
    let uid = user_id.filter(|s| !s.is_empty())?;
    if let Some(re) = &regexes().claude_code_session
        && let Some(caps) = re.captures(uid)
        && let Some(m) = caps.get(1)
    {
        return Some(m.as_str().to_string());
    }
    if uid.starts_with('{') {
        let parsed = safe_parse_json_str(uid, Value::Null);
        return normalize_session_id(parsed.get("session_id").and_then(Value::as_str));
    }
    None
}

fn header_value(headers: Option<&Value>, key: &str) -> Option<String> {
    let obj = headers?.as_object()?;
    if let Some(v) = obj.get(key) {
        return normalize_session_id_value(Some(v));
    }
    let lower = key.to_lowercase();
    if let Some(v) = obj.get(&lower) {
        return normalize_session_id_value(Some(v));
    }
    obj.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .and_then(|(_, v)| normalize_session_id_value(Some(v)))
}

fn value_to_nonempty_string(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => {
            if s.is_empty() {
                None
            } else {
                Some(s.clone())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn extract_antigravity_session(body: Option<&Value>) -> Option<String> {
    let b = body?;
    if let Some(sid) = b.get("request").and_then(|r| r.get("sessionId"))
        && let Some(s) = value_to_nonempty_string(sid)
    {
        return normalize_session_id(Some(&s));
    }
    if let Some(req_id) = b.get("requestId").and_then(Value::as_str)
        && let Some(re) = &regexes().antigravity_conv
        && let Some(caps) = re.captures(req_id)
        && let Some(m) = caps.get(1)
    {
        return normalize_session_id(Some(m.as_str()));
    }
    None
}

pub fn extract_client_session_id(
    headers: Option<&Value>,
    body: Option<&Value>,
    scope: &str,
) -> Option<String> {
    let user_id_str = body
        .and_then(|b| b.get("metadata"))
        .and_then(|m| m.get("user_id"))
        .and_then(Value::as_str);

    if let Some(claude) = extract_claude_code_session(user_id_str)
        .or_else(|| header_value(headers, CLAUDE_CODE_SESSION_HEADER))
    {
        return Some(format!("claude:{claude}"));
    }

    if let Some(ag) = extract_antigravity_session(body) {
        return Some(format!("antigravity:{ag}"));
    }

    for key in SESSION_HEADER_KEYS {
        if let Some(v) = header_value(headers, key) {
            return Some(v);
        }
    }

    if scope != "kiro"
        && let Some(req_id) = header_value(headers, "x-client-request-id")
    {
        return Some(req_id);
    }

    let b = body?;
    normalize_session_id_value(b.get("prompt_cache_key"))
        .or_else(|| normalize_session_id_value(b.get("session_id")))
        .or_else(|| normalize_session_id_value(b.get("conversation_id")))
        .or_else(|| {
            if scope == "kiro" {
                None
            } else {
                normalize_session_id_value(b.get("metadata").and_then(|m| m.get("user_id")))
            }
        })
}

fn request_messages(body: Option<&Value>) -> &[Value] {
    let Some(b) = body else {
        return &[];
    };
    if let Some(arr) = b.get("messages").and_then(Value::as_array) {
        return arr;
    }
    if let Some(arr) = b.get("input").and_then(Value::as_array) {
        return arr;
    }
    &[]
}

fn accumulate_assistant_text(body: Option<&Value>) -> String {
    let items = request_messages(body);
    let mut text = String::new();
    for item in items {
        if item.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        match item.get("content") {
            Some(Value::String(s)) => text.push_str(s),
            Some(Value::Array(arr)) => {
                for c in arr {
                    if let Some(t) = c
                        .get("text")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        text.push_str(t);
                    } else if let Some(o) = c
                        .get("output")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        text.push_str(o);
                    }
                }
            }
            _ => {}
        }
        if text.encode_utf16().count() >= ASSISTANT_CAP_LEN {
            break;
        }
    }
    text
}

pub fn derive_session_id(connection_id: Option<&str>, entropy: &mut RequestEntropy) -> String {
    let mut store = global_store().lock().unwrap_or_else(|e| e.into_inner());
    store.derive_session_id(connection_id, entropy)
}

pub fn resolve_session_identity(
    opts: &ResolveSessionOptions<'_>,
    entropy: &mut RequestEntropy,
) -> SessionIdentity {
    let mut store = global_store().lock().unwrap_or_else(|e| e.into_inner());
    store.resolve_session_identity(opts, entropy)
}

pub fn resolve_session_id(
    opts: &ResolveSessionOptions<'_>,
    entropy: &mut RequestEntropy,
) -> String {
    resolve_session_identity(opts, entropy).session_id
}

pub fn resolve_continuation_id(
    session_id: Option<&str>,
    connection_id: Option<&str>,
    scope: &str,
    ephemeral: bool,
    entropy: &mut RequestEntropy,
) -> String {
    let mut store = global_store().lock().unwrap_or_else(|e| e.into_inner());
    store.resolve_continuation_id(session_id, connection_id, scope, ephemeral, entropy)
}

pub fn capture_session_id(
    body: Option<&Value>,
    headers: Option<&Value>,
    connection_id: Option<&str>,
    scope: &str,
    entropy: &mut RequestEntropy,
) -> String {
    resolve_session_id(
        &ResolveSessionOptions {
            headers,
            body,
            connection_id,
            workspace_id: None,
            scope,
        },
        entropy,
    )
}

fn is_ascii_signed_digits(s: &str) -> bool {
    let bytes = s.as_bytes();
    let rest = if bytes.first() == Some(&b'-') {
        &bytes[1..]
    } else {
        bytes
    };
    !rest.is_empty() && rest.iter().all(|b| b.is_ascii_digit())
}

/// Convert any session id to Antigravity numeric format `"-<int64>"` (matches JS `toNumericSessionId`).
pub fn to_numeric_session_id(session_id: Option<&str>) -> Option<String> {
    let v = normalize_session_id(session_id)?;
    if is_ascii_signed_digits(&v) {
        return Some(v);
    }
    let hash: [u8; 32] = Sha256::digest(v.as_bytes()).into();
    let n = u64::from_be_bytes([
        hash[0], hash[1], hash[2], hash[3], hash[4], hash[5], hash[6], hash[7],
    ]) & 0x7fff_ffff_ffff_ffff;
    Some(format!("-{n}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn to_numeric_session_id_passes_numeric_and_hashes_strings() {
        assert_eq!(to_numeric_session_id(Some("-12345")), Some("-12345".into()));
        assert_eq!(to_numeric_session_id(Some("98765")), Some("98765".into()));
        assert_eq!(to_numeric_session_id(Some("   ")), None);
        assert_eq!(to_numeric_session_id(None), None);
        let hashed = to_numeric_session_id(Some("client-sess-123"));
        assert!(hashed.as_deref().is_some_and(|s| s.starts_with('-')));
        assert_eq!(hashed, to_numeric_session_id(Some("client-sess-123")));
    }

    #[test]
    fn extract_client_session_id_respects_priority_and_kiro_scope() {
        let headers = json!({
            "x-session-id": "sess-hdr",
            "x-client-request-id": "req-1"
        });
        let body = json!({
            "metadata": { "user_id": "abc_session_11111111-2222-3333-4444-555555555555" }
        });
        assert_eq!(
            extract_client_session_id(Some(&headers), Some(&body), "codex"),
            Some("claude:11111111-2222-3333-4444-555555555555".into())
        );

        let ag_body = json!({
            "requestId": "agent/11111111-2222-3333-4444-555555555555/0"
        });
        assert_eq!(
            extract_client_session_id(None, Some(&ag_body), "antigravity"),
            Some("antigravity:11111111-2222-3333-4444-555555555555".into())
        );

        let ag_sid_body = json!({
            "request": { "sessionId": -999 }
        });
        assert_eq!(
            extract_client_session_id(None, Some(&ag_sid_body), "antigravity"),
            Some("antigravity:-999".into())
        );

        assert_eq!(
            extract_client_session_id(
                Some(&json!({ "x-client-request-id": "req-1" })),
                Some(&json!({ "metadata": { "user_id": "user-123" } })),
                "kiro"
            ),
            None
        );
        assert_eq!(
            extract_client_session_id(
                Some(&json!({ "x-client-request-id": "req-1" })),
                Some(&json!({})),
                "codex"
            ),
            Some("req-1".into())
        );

        // Claude Code JSON metadata.user_id survives in kiro scope
        let claude_json = json!({
            "metadata": { "user_id": r#"{"session_id":"cc-123"}"# }
        });
        assert_eq!(
            extract_client_session_id(None, Some(&claude_json), "kiro"),
            Some("claude:cc-123".into())
        );
    }

    #[test]
    fn derive_and_resolve_session_id_are_sticky() {
        let mut store = SessionStore::new();
        let mut entropy = RequestEntropy::default();
        entropy.now_iso = Some("2026-11-30T10:00:00.000Z".into());
        entropy.uuid_seed = Some(7);

        let d1 = store.derive_session_id(Some("conn-1"), &mut entropy);
        let d2 = store.derive_session_id(Some("conn-1"), &mut entropy);
        assert!(!d1.is_empty());
        assert_eq!(d1, d2);

        let long_asst = "x".repeat(80);
        let body = json!({ "messages": [{ "role": "assistant", "content": long_asst }] });
        let r1 = store
            .resolve_session_identity(
                &ResolveSessionOptions {
                    body: Some(&body),
                    connection_id: Some("conn-1"),
                    scope: "codex",
                    ..Default::default()
                },
                &mut entropy,
            )
            .session_id;
        let r2 = store
            .resolve_session_identity(
                &ResolveSessionOptions {
                    body: Some(&body),
                    connection_id: Some("conn-1"),
                    scope: "codex",
                    ..Default::default()
                },
                &mut entropy,
            )
            .session_id;
        assert_eq!(r1, r2);

        // Different connectionId -> different session
        let r3 = store
            .resolve_session_identity(
                &ResolveSessionOptions {
                    body: Some(&body),
                    connection_id: Some("conn-2"),
                    scope: "codex",
                    ..Default::default()
                },
                &mut entropy,
            )
            .session_id;
        assert_ne!(r1, r3);

        // Kiro headerless requests get ephemeral sessions
        let kiro_ephemeral = store.resolve_session_identity(
            &ResolveSessionOptions {
                body: Some(&json!({ "messages": [{ "role": "user", "content": "hi" }] })),
                connection_id: Some("conn-1"),
                scope: "kiro",
                ..Default::default()
            },
            &mut entropy,
        );
        assert!(kiro_ephemeral.ephemeral);
        let kiro_ephemeral2 = store.resolve_session_identity(
            &ResolveSessionOptions {
                body: Some(&json!({ "messages": [{ "role": "user", "content": "hi" }] })),
                connection_id: Some("conn-1"),
                scope: "kiro",
                ..Default::default()
            },
            &mut entropy,
        );
        assert_ne!(kiro_ephemeral.session_id, kiro_ephemeral2.session_id);
    }
}
