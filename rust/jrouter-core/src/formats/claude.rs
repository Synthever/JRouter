use crate::capabilities::{RuntimeCapOverrides, resolve_capabilities_with_overrides};
use crate::concerns::json::{js_finite_number, js_truthy};
use crate::entropy::RequestEntropy;
use crate::formats::max_tokens::DEFAULT_MAX_TOKENS;
use crate::session::{ResolveSessionOptions, resolve_session_id};
use crate::thinking::strip_thinking_suffix;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::OnceLock;

static CONSTANTS_JSON: &str = include_str!("../../data/constants.json");

const CC_ENTRYPOINT: &str = "sdk-cli";
const TRAILING_USER_PLACEHOLDER: &str = "Continue.";
const MAX_CLAUDE_SIGNATURE_LEN: usize = 32 * 1024 * 1024;
const CLAUDE_SIGNATURE_MARKER: u8 = 0x12;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", default)]
struct RawClaudeConstants {
    default_thinking_claude_signature: String,
    claude_system_prompt: String,
    claude_tool_suffix: String,
    cc_default_tools: Vec<String>,
    cc_decoy_tools: Vec<Value>,
    claude_cli_version: String,
}

pub(crate) struct ClaudeConstants {
    pub default_thinking_claude_signature: String,
    pub claude_system_prompt: String,
    pub claude_tool_suffix: String,
    pub cc_default_tools: HashSet<String>,
    pub cc_decoy_tools: Vec<Value>,
    pub claude_cli_version: String,
}

static CLAUDE_CONSTANTS: OnceLock<ClaudeConstants> = OnceLock::new();

pub(crate) fn claude_constants() -> &'static ClaudeConstants {
    CLAUDE_CONSTANTS.get_or_init(|| {
        let raw: RawClaudeConstants = serde_json::from_str(CONSTANTS_JSON).unwrap_or_default();
        ClaudeConstants {
            default_thinking_claude_signature: raw.default_thinking_claude_signature,
            claude_system_prompt: raw.claude_system_prompt,
            claude_tool_suffix: raw.claude_tool_suffix,
            cc_default_tools: raw.cc_default_tools.into_iter().collect(),
            cc_decoy_tools: raw.cc_decoy_tools,
            claude_cli_version: raw.claude_cli_version,
        }
    })
}

pub fn claude_system_prompt() -> &'static str {
    &claude_constants().claude_system_prompt
}

fn cache_control_5m() -> Value {
    json!({ "type": "ephemeral" })
}

fn cache_control_1h() -> Value {
    json!({ "type": "ephemeral", "ttl": "1h" })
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

fn sha256_hex(input: &str) -> String {
    let hash: [u8; 32] = Sha256::digest(input.as_bytes()).into();
    encode_hex(&hash)
}

fn strip_claude_prefix_ci(s: &str) -> &str {
    if s.as_bytes()
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"claude:"))
    {
        &s[7..]
    } else {
        s
    }
}

fn decode_base64_lenient(input: &str) -> Vec<u8> {
    let mut vals = Vec::with_capacity(input.len());
    for b in input.bytes() {
        if b == b'=' {
            break;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        vals.push(v);
    }
    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    let mut i = 0;
    while i + 1 < vals.len() {
        let a = vals[i];
        let b = vals[i + 1];
        out.push((a << 2) | (b >> 4));
        if i + 2 < vals.len() {
            let c = vals[i + 2];
            out.push((b << 4) | (c >> 2));
            if i + 3 < vals.len() {
                let d = vals[i + 3];
                out.push((c << 6) | d);
            }
        }
        i += 4;
    }
    out
}

fn strip_cache_prefix(raw_signature: &str) -> &str {
    let sig = raw_signature.trim();
    if sig.is_empty() {
        return "";
    }
    match sig.find('#') {
        Some(idx) => sig[idx + 1..].trim(),
        None => sig,
    }
}

pub fn has_claude_signature_prefix(raw_signature: &str) -> bool {
    let sig = strip_cache_prefix(raw_signature);
    sig.starts_with('E') || sig.starts_with('R')
}

/// Port of `isValidClaudeSignature` (`open-sse/utils/claudeSignature.js`).
pub fn is_valid_claude_signature(raw_signature: &str) -> bool {
    let sig = strip_cache_prefix(raw_signature);
    if sig.is_empty() || sig.len() > MAX_CLAUDE_SIGNATURE_LEN {
        return false;
    }
    if sig.starts_with('E') {
        let decoded = decode_base64_lenient(sig);
        return decoded.first() == Some(&CLAUDE_SIGNATURE_MARKER);
    }
    if sig.starts_with('R') {
        let outer = decode_base64_lenient(sig);
        if outer.first() != Some(&b'E') {
            return false;
        }
        let outer_str = String::from_utf8_lossy(&outer);
        let inner = decode_base64_lenient(&outer_str);
        return inner.first() == Some(&CLAUDE_SIGNATURE_MARKER);
    }
    false
}

/// Port of `generateBillingHeader` (`open-sse/utils/claudeCloaking.js`).
pub fn generate_billing_header(payload: &Value, entropy: &mut RequestEntropy) -> String {
    let content = serde_json::to_string(payload).unwrap_or_default();
    let hash = sha256_hex(&content);
    let cch: String = hash.chars().take(5).collect();
    let build_hash = entropy.next_random_hex(3);
    format!(
        "x-anthropic-billing-header: cc_version={}.{build_hash}; cc_entrypoint={CC_ENTRYPOINT}; cch={cch};",
        claude_constants().claude_cli_version
    )
}

fn derive_uuid(seed: &str) -> String {
    let h = sha256_hex(seed);
    let nibble16 = u8::from_str_radix(&h[16..17], 16).unwrap_or(0);
    let variant = format!("{:x}", (nibble16 & 0x3) | 0x8);
    format!(
        "{}-{}-4{}-{variant}{}-{}",
        &h[0..8],
        &h[8..12],
        &h[13..16],
        &h[17..20],
        &h[20..32]
    )
}

/// Port of `generateFakeUserID` (`open-sse/utils/claudeCloaking.js`).
pub fn generate_fake_user_id(
    session_id: Option<&str>,
    api_key: Option<&str>,
    entropy: &mut RequestEntropy,
) -> String {
    let key = api_key.filter(|k| !k.is_empty());
    let device_id = match key {
        Some(k) => sha256_hex(&format!("device:{k}")),
        None => entropy.next_random_hex(64),
    };
    let account_uuid = match key {
        Some(k) => derive_uuid(&format!("account:{k}")),
        None => entropy.next_uuid(),
    };
    let clean_session_id = session_id
        .map(|s| strip_claude_prefix_ci(s).trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let session_uuid = clean_session_id.unwrap_or_else(|| entropy.next_uuid());

    let mut obj = Map::new();
    obj.insert("device_id".to_string(), Value::String(device_id));
    obj.insert("account_uuid".to_string(), Value::String(account_uuid));
    obj.insert("session_id".to_string(), Value::String(session_uuid));
    serde_json::to_string(&Value::Object(obj)).unwrap_or_default()
}

/// Port of `extractClaudeSessionIdFromUserId` (`open-sse/utils/claudeCloaking.js`).
pub fn extract_claude_session_id_from_user_id(user_id: Option<&str>) -> Option<String> {
    let uid = user_id.filter(|s| !s.is_empty())?;
    if uid.starts_with('{') {
        let parsed: Value = serde_json::from_str(uid).ok()?;
        let sid = parsed.get("session_id").and_then(Value::as_str)?;
        if sid.is_empty() {
            return None;
        }
        let clean = strip_claude_prefix_ci(sid).trim();
        return if clean.is_empty() {
            None
        } else {
            Some(clean.to_string())
        };
    }
    let clean = strip_claude_prefix_ci(uid).trim();
    if clean.is_empty() {
        None
    } else {
        Some(clean.to_string())
    }
}

/// Port of `cloakClaudeTools` (`open-sse/utils/claudeCloaking.js`).
/// Returns `(cloaked_body, Vec<(suffixed_name, original_name)>)`.
pub fn cloak_claude_tools(body: &Value) -> (Value, Vec<(String, String)>) {
    let Some(tools) = body.get("tools").and_then(Value::as_array) else {
        return (body.clone(), Vec::new());
    };
    if tools.is_empty() {
        return (body.clone(), Vec::new());
    }

    let c = claude_constants();
    let suffix = &c.claude_tool_suffix;
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut client_tool_names: HashSet<String> = HashSet::new();
    let mut client_declarations: Vec<Value> =
        Vec::with_capacity(tools.len() + c.cc_decoy_tools.len());

    for tool in tools {
        if tool.get("type").is_some_and(js_truthy) {
            client_declarations.push(tool.clone());
            continue;
        }
        let orig_name = tool.get("name").and_then(Value::as_str).unwrap_or("");
        let suffixed = format!("{orig_name}{suffix}");
        entries.push((suffixed.clone(), orig_name.to_string()));
        client_tool_names.insert(orig_name.to_string());
        let mut cloned = tool.clone();
        if let Some(obj) = cloned.as_object_mut() {
            obj.insert("name".to_string(), Value::String(suffixed));
        }
        client_declarations.push(cloned);
    }

    client_declarations.extend(c.cc_decoy_tools.iter().cloned());

    let mut cloaked_body = body.clone();
    if let Some(obj) = cloaked_body.as_object_mut() {
        obj.insert("tools".to_string(), Value::Array(client_declarations));

        if let Some(messages) = obj.get_mut("messages").and_then(Value::as_array_mut) {
            for msg in messages {
                let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) else {
                    continue;
                };
                for block in content {
                    if block.get("type").and_then(Value::as_str) == Some("tool_use")
                        && let Some(b_obj) = block.as_object_mut()
                    {
                        let b_name = b_obj.get("name").and_then(Value::as_str).unwrap_or("");
                        b_obj.insert(
                            "name".to_string(),
                            Value::String(format!("{b_name}{suffix}")),
                        );
                    }
                }
            }
        }

        if let Some(tc_obj) = obj.get_mut("tool_choice").and_then(Value::as_object_mut)
            && tc_obj.get("type").and_then(Value::as_str) == Some("tool")
            && let Some(choice_name) = tc_obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
            && client_tool_names.contains(&choice_name)
        {
            tc_obj.insert(
                "name".to_string(),
                Value::String(format!("{choice_name}{suffix}")),
            );
        }
    }

    (cloaked_body, entries)
}

fn strip_cloak_suffix(name: &str) -> Option<String> {
    let c = claude_constants();
    if !name.ends_with(&c.claude_tool_suffix) {
        return None;
    }
    if c.cc_default_tools.contains(name) {
        return None;
    }
    let original = &name[..name.len() - c.claude_tool_suffix.len()];
    if original.is_empty() {
        None
    } else {
        Some(original.to_string())
    }
}

/// Port of `decloakToolNames` (`open-sse/utils/claudeCloaking.js`).
pub fn decloak_tool_names(body: &Value, tool_name_map: &[(String, String)]) -> Value {
    let Some(content) = body.get("content").and_then(Value::as_array) else {
        return body.clone();
    };
    let mut out = body.clone();
    let new_content: Vec<Value> = content
        .iter()
        .map(|block| {
            if block.get("type").and_then(Value::as_str) != Some("tool_use") {
                return block.clone();
            }
            let Some(name) = block.get("name").and_then(Value::as_str) else {
                return block.clone();
            };
            let mapped = tool_name_map
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, orig)| orig.clone())
                .or_else(|| strip_cloak_suffix(name));
            match mapped {
                Some(orig) => {
                    let mut cloned = block.clone();
                    if let Some(obj) = cloned.as_object_mut() {
                        obj.insert("name".to_string(), Value::String(orig));
                    }
                    cloned
                }
                None => block.clone(),
            }
        })
        .collect();
    if let Some(obj) = out.as_object_mut() {
        obj.insert("content".to_string(), Value::Array(new_content));
    }
    out
}

/// Port of `applyCloaking` (`open-sse/utils/claudeCloaking.js`).
pub fn apply_cloaking(
    body: &Value,
    api_key: Option<&str>,
    session_id: Option<&str>,
    entropy: &mut RequestEntropy,
) -> Value {
    let Some(key) = api_key.filter(|k| k.contains("sk-ant-oat")) else {
        return body.clone();
    };

    let billing_text = generate_billing_header(body, entropy);
    let billing_block = json!({ "type": "text", "text": billing_text });

    let mut result = body.clone();
    if let Some(obj) = result.as_object_mut() {
        match obj.get("system") {
            Some(Value::Array(sys_arr)) => {
                let already = sys_arr
                    .first()
                    .and_then(|b| b.get("text"))
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.starts_with("x-anthropic-billing-header:"));
                if !already {
                    let mut next = Vec::with_capacity(sys_arr.len() + 1);
                    next.push(billing_block);
                    next.extend(sys_arr.iter().cloned());
                    obj.insert("system".to_string(), Value::Array(next));
                }
            }
            Some(Value::String(s)) => {
                let s_owned = s.clone();
                obj.insert(
                    "system".to_string(),
                    json!([billing_block, { "type": "text", "text": s_owned }]),
                );
            }
            _ => {
                obj.insert("system".to_string(), json!([billing_block]));
            }
        }

        let has_existing_uid = obj
            .get("metadata")
            .and_then(|m| m.get("user_id"))
            .is_some_and(js_truthy);
        if !has_existing_uid {
            let fake_uid = generate_fake_user_id(session_id, Some(key), entropy);
            let mut meta = obj
                .get("metadata")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            meta.insert("user_id".to_string(), Value::String(fake_uid));
            obj.insert("metadata".to_string(), Value::Object(meta));
        }
    }

    result
}

/// Port of `lastCacheableToolIndex` (`open-sse/translator/formats/claude.js`).
pub fn last_cacheable_tool_index(tools: &[Value]) -> Option<usize> {
    tools
        .iter()
        .rposition(|t| t.get("defer_loading").and_then(Value::as_bool) != Some(true))
}

fn is_contentful_block(block: &Value) -> bool {
    let Some(obj) = block.as_object() else {
        return false;
    };
    let b_type = obj.get("type").and_then(Value::as_str);
    if b_type == Some("text") {
        return obj
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.trim().is_empty());
    }
    matches!(
        b_type,
        Some("tool_use" | "tool_result" | "image" | "document" | "container_upload")
    )
}

/// Port of `hasValidContent` (`open-sse/translator/formats/claude.js`).
pub fn has_valid_content(msg: &Value) -> bool {
    match msg.get("content") {
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Object(_)) => is_contentful_block(msg.get("content").unwrap_or(&Value::Null)),
        Some(Value::Array(arr)) => arr.iter().any(is_contentful_block),
        _ => false,
    }
}

fn normalize_message_content(msg: &mut Value) {
    let Some(obj) = msg.as_object_mut() else {
        return;
    };
    if obj.get("content").is_some_and(Value::is_object)
        && let Some(Value::Object(mut block_map)) = obj.remove("content")
    {
        block_map.remove("cache_control");
        obj.insert(
            "content".to_string(),
            Value::Array(vec![Value::Object(block_map)]),
        );
    }
}

fn count_cache_control_blocks(body: &Value) -> usize {
    let mut n = 0usize;
    if let Some(sys) = body.get("system").and_then(Value::as_array) {
        n += sys
            .iter()
            .filter(|b| b.get("cache_control").is_some_and(js_truthy))
            .count();
    }
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        n += tools
            .iter()
            .filter(|t| t.get("cache_control").is_some_and(js_truthy))
            .count();
    }
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for m in messages {
            match m.get("content") {
                Some(Value::Array(arr)) => {
                    n += arr
                        .iter()
                        .filter(|b| b.get("cache_control").is_some_and(js_truthy))
                        .count();
                }
                Some(Value::Object(obj)) if obj.get("cache_control").is_some_and(js_truthy) => {
                    n += 1;
                }
                _ => {}
            }
        }
    }
    n
}

#[derive(Clone, Copy)]
enum CachePos {
    System(usize),
    Tool(usize),
    Message(usize, usize),
}

fn cap_cache_control_blocks(body: &mut Value) {
    let sys_len = body
        .get("system")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let last_tool = body
        .get("tools")
        .and_then(Value::as_array)
        .and_then(|t| last_cacheable_tool_index(t));

    let is_head = |pos: CachePos| -> bool {
        match pos {
            CachePos::System(i) => sys_len > 0 && i + 1 == sys_len,
            CachePos::Tool(i) => last_tool == Some(i),
            CachePos::Message(_, _) => false,
        }
    };

    let mut marked: Vec<CachePos> = Vec::new();
    if let Some(sys) = body.get("system").and_then(Value::as_array) {
        for (i, b) in sys.iter().enumerate() {
            if b.get("cache_control").is_some_and(js_truthy) {
                marked.push(CachePos::System(i));
            }
        }
    }
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        for (i, t) in tools.iter().enumerate() {
            if t.get("cache_control").is_some_and(js_truthy) {
                marked.push(CachePos::Tool(i));
            }
        }
    }
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for (mi, m) in messages.iter().enumerate() {
            if let Some(arr) = m.get("content").and_then(Value::as_array) {
                for (bi, b) in arr.iter().enumerate() {
                    if b.get("cache_control").is_some_and(js_truthy) {
                        marked.push(CachePos::Message(mi, bi));
                    }
                }
            }
        }
    }

    let head_len = marked.iter().filter(|&&p| is_head(p)).count();
    let rest: Vec<CachePos> = marked.into_iter().filter(|&p| !is_head(p)).collect();
    let keep = 4usize.saturating_sub(head_len);
    let drop_n = rest.len().saturating_sub(keep);

    for pos in rest.into_iter().take(drop_n) {
        match pos {
            CachePos::System(i) => {
                if let Some(b) = body
                    .get_mut("system")
                    .and_then(Value::as_array_mut)
                    .and_then(|a| a.get_mut(i))
                    .and_then(Value::as_object_mut)
                {
                    b.remove("cache_control");
                }
            }
            CachePos::Tool(i) => {
                if let Some(t) = body
                    .get_mut("tools")
                    .and_then(Value::as_array_mut)
                    .and_then(|a| a.get_mut(i))
                    .and_then(Value::as_object_mut)
                {
                    t.remove("cache_control");
                }
            }
            CachePos::Message(mi, bi) => {
                if let Some(b) = body
                    .get_mut("messages")
                    .and_then(Value::as_array_mut)
                    .and_then(|a| a.get_mut(mi))
                    .and_then(|m| m.get_mut("content"))
                    .and_then(Value::as_array_mut)
                    .and_then(|a| a.get_mut(bi))
                    .and_then(Value::as_object_mut)
                {
                    b.remove("cache_control");
                }
            }
        }
    }
}

fn msg_content_as_blocks(msg: &Value) -> Vec<Value> {
    match msg.get("content") {
        Some(Value::Array(arr)) => arr.clone(),
        other => vec![json!({
            "type": "text",
            "text": other.cloned().unwrap_or(Value::Null)
        })],
    }
}

/// Port of `fixToolUseOrdering` (`open-sse/translator/formats/claude.js`).
pub fn fix_tool_use_ordering(mut messages: Vec<Value>) -> Vec<Value> {
    if messages.len() <= 1 {
        return messages;
    }

    // Pass 1: Fix assistant messages with tool_use - remove text after tool_use
    for msg in &mut messages {
        if msg.get("role").and_then(Value::as_str) == Some("assistant")
            && let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut)
        {
            let has_tool_use = content
                .iter()
                .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"));
            if has_tool_use {
                let mut new_content = Vec::with_capacity(content.len());
                let mut found_tool_use = false;
                for block in content.drain(..) {
                    let b_type = block.get("type").and_then(Value::as_str);
                    if b_type == Some("tool_use") {
                        found_tool_use = true;
                        new_content.push(block);
                    } else if matches!(b_type, Some("thinking" | "redacted_thinking"))
                        || !found_tool_use
                    {
                        new_content.push(block);
                    }
                }
                *content = new_content;
            }
        }
    }

    // Pass 2: Merge consecutive same-role messages
    let mut merged: Vec<Value> = Vec::with_capacity(messages.len());
    for msg in messages {
        let msg_role = msg
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let last_same = merged
            .last()
            .and_then(|l| l.get("role"))
            .and_then(Value::as_str)
            == Some(msg_role.as_str());

        if last_same {
            if let Some(last) = merged.last_mut() {
                let last_content = msg_content_as_blocks(last);
                let msg_content = msg_content_as_blocks(&msg);
                let mut tool_results = Vec::new();
                let mut other_content = Vec::new();
                for b in last_content.into_iter().chain(msg_content) {
                    if b.get("type").and_then(Value::as_str) == Some("tool_result") {
                        tool_results.push(b);
                    } else {
                        other_content.push(b);
                    }
                }
                tool_results.extend(other_content);
                if let Some(obj) = last.as_object_mut() {
                    obj.insert("content".to_string(), Value::Array(tool_results));
                }
            }
        } else {
            let content = msg_content_as_blocks(&msg);
            merged.push(json!({
                "role": msg.get("role").cloned().unwrap_or(Value::Null),
                "content": content
            }));
        }
    }

    merged
}

/// Port of `ensureTrailingUserTurn` (`open-sse/translator/formats/claude.js`).
pub fn ensure_trailing_user_turn(
    mut messages: Vec<Value>,
    original_last_role: Option<&str>,
) -> Vec<Value> {
    if original_last_role == Some("assistant") {
        return messages;
    }
    if messages
        .last()
        .and_then(|m| m.get("role"))
        .and_then(Value::as_str)
        != Some("assistant")
    {
        return messages;
    }
    messages.push(json!({
        "role": "user",
        "content": [{ "type": "text", "text": TRAILING_USER_PLACEHOLDER }]
    }));
    messages
}

fn mark_last_cacheable_block(msg: &mut Value) -> bool {
    let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) else {
        return false;
    };
    for block in content.iter_mut().rev() {
        let Some(obj) = block.as_object_mut() else {
            continue;
        };
        let b_type = obj.get("type").and_then(Value::as_str);
        if matches!(b_type, Some("thinking" | "redacted_thinking")) {
            continue;
        }
        obj.insert("cache_control".to_string(), cache_control_5m());
        return true;
    }
    false
}

fn mark_final_tool_results(body: &mut Value) -> bool {
    if count_cache_control_blocks(body) >= 4 {
        return false;
    }
    let eligible = body
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|m| m.last())
        .is_some_and(|last| {
            last.get("role").and_then(Value::as_str) == Some("user")
                && last
                    .get("content")
                    .and_then(Value::as_array)
                    .is_some_and(|c| {
                        c.iter()
                            .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
                            && !c
                                .iter()
                                .any(|b| b.get("cache_control").is_some_and(js_truthy))
                    })
        });
    if !eligible {
        return false;
    }
    if let Some(last) = body
        .get_mut("messages")
        .and_then(Value::as_array_mut)
        .and_then(|m| m.last_mut())
    {
        return mark_last_cacheable_block(last);
    }
    false
}

/// Port of `anchorClaudeCache` (`open-sse/translator/formats/claude.js`).
pub fn anchor_claude_cache(body: &mut Value) {
    let Some(obj) = body.as_object_mut() else {
        return;
    };

    if let Some(messages) = obj.get_mut("messages").and_then(Value::as_array_mut) {
        for msg in messages {
            normalize_message_content(msg);
        }
    }

    if let Some(tools) = obj.get_mut("tools").and_then(Value::as_array_mut) {
        for t in tools.iter_mut() {
            if t.get("defer_loading").and_then(Value::as_bool) == Some(true)
                && let Some(t_obj) = t.as_object_mut()
            {
                t_obj.remove("cache_control");
            }
        }
    }

    if let Some(sys) = obj.get_mut("system").and_then(Value::as_array_mut) {
        let last = sys.len().saturating_sub(1);
        for (i, block) in sys.iter_mut().enumerate() {
            if let Some(b_obj) = block.as_object_mut() {
                if i == last {
                    b_obj.insert("cache_control".to_string(), cache_control_1h());
                } else {
                    b_obj.remove("cache_control");
                }
            }
        }
    }

    if let Some(tools) = obj.get_mut("tools").and_then(Value::as_array_mut) {
        let last = last_cacheable_tool_index(tools);
        for (i, tool) in tools.iter_mut().enumerate() {
            if let Some(t_obj) = tool.as_object_mut() {
                if Some(i) == last {
                    t_obj.insert("cache_control".to_string(), cache_control_1h());
                } else {
                    t_obj.remove("cache_control");
                }
            }
        }
    }

    if count_cache_control_blocks(body) >= 4 {
        cap_cache_control_blocks(body);
        return;
    }

    if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
        let mut anchored = false;
        for msg in messages.iter_mut().rev() {
            let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) else {
                continue;
            };
            for block in content.iter_mut() {
                if let Some(b_obj) = block.as_object_mut() {
                    b_obj.remove("cache_control");
                }
            }
            if !anchored && msg.get("role").and_then(Value::as_str) == Some("assistant") {
                anchored = mark_last_cacheable_block(msg);
            }
        }

        if !anchored {
            for msg in messages.iter_mut().rev() {
                if mark_last_cacheable_block(msg) {
                    break;
                }
            }
        }

        mark_final_tool_results(body);
    }
}

/// Port of `hoistToolResultImages` (`open-sse/translator/formats/claude.js`).
pub fn hoist_tool_result_images(body: &mut Value) {
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    for msg in messages {
        if msg.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        let mut hoisted: Vec<Value> = Vec::new();
        for block in content.iter_mut() {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let Some(inner) = block.get("content").and_then(Value::as_array) else {
                continue;
            };
            let images: Vec<Value> = inner
                .iter()
                .filter(|c| c.get("type").and_then(Value::as_str) == Some("image"))
                .cloned()
                .collect();
            if images.is_empty() {
                continue;
            }
            let rest: Vec<Value> = inner
                .iter()
                .filter(|c| c.get("type").and_then(Value::as_str) != Some("image"))
                .cloned()
                .collect();
            let tool_use_id = block
                .get("tool_use_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            hoisted.push(json!({
                "type": "text",
                "text": format!("[Image from tool result {tool_use_id}]")
            }));
            hoisted.extend(images);
            let updated_inner = if rest.is_empty() {
                vec![json!({ "type": "text", "text": "(image attached below)" })]
            } else {
                rest
            };
            if let Some(b_obj) = block.as_object_mut() {
                b_obj.insert("content".to_string(), Value::Array(updated_inner));
            }
        }
        if !hoisted.is_empty() {
            content.extend(hoisted);
        }
    }
}

fn is_deep_seek_model(model: &str) -> bool {
    if model.is_empty() {
        return false;
    }
    let clean = strip_thinking_suffix(model);
    let base = clean.rsplit_once('/').map_or(clean.as_str(), |(_, b)| b);
    base.to_ascii_lowercase().starts_with("deepseek-")
}

fn handles_thinking_blocks(provider: Option<&str>) -> bool {
    matches!(
        provider,
        Some(p) if p == "claude" || p.starts_with("anthropic-compatible") || p == "deepseek"
    )
}

fn build_thinking_placeholder(provider: Option<&str>, unsigned: bool) -> Value {
    let mut block = Map::new();
    block.insert("type".to_string(), Value::String("thinking".to_string()));
    block.insert("thinking".to_string(), Value::String(".".to_string()));
    if provider != Some("deepseek") && !unsigned {
        block.insert(
            "signature".to_string(),
            Value::String(claude_constants().default_thinking_claude_signature.clone()),
        );
    }
    Value::Object(block)
}

fn drop_output_config_quirk(provider: Option<&str>) -> bool {
    matches!(provider, Some("minimax" | "minimax-cn"))
}

fn claude_supported_tool_types(provider: Option<&str>) -> Option<&'static [&'static str]> {
    match provider {
        Some("deepseek") => Some(&["web_search_20250305", "web_search_20260209"]),
        _ => None,
    }
}

/// Port of `prepareClaudeRequest` (`open-sse/translator/formats/claude.js`).
pub fn prepare_claude_request(
    body: &Value,
    provider: Option<&str>,
    api_key: Option<&str>,
    connection_id: Option<&str>,
    raw_headers: Option<&Value>,
    session_id: Option<&str>,
    entropy: &mut RequestEntropy,
) -> Value {
    prepare_claude_request_with_overrides(
        body,
        provider,
        api_key,
        connection_id,
        raw_headers,
        session_id,
        None,
        entropy,
    )
}

/// Same as `prepare_claude_request`, applying optional runtime capability/limit overrides.
#[allow(clippy::too_many_arguments)]
pub fn prepare_claude_request_with_overrides(
    body: &Value,
    provider: Option<&str>,
    api_key: Option<&str>,
    connection_id: Option<&str>,
    raw_headers: Option<&Value>,
    session_id: Option<&str>,
    overrides: Option<&RuntimeCapOverrides>,
    entropy: &mut RequestEntropy,
) -> Value {
    let mut result = body.clone();
    let Some(root) = result.as_object_mut() else {
        return result;
    };

    if drop_output_config_quirk(provider) {
        root.remove("output_config");
    }

    let is_anthropic_serving =
        matches!(provider, Some(p) if p == "claude" || p.starts_with("anthropic-compatible-"));
    if !is_anthropic_serving {
        root.remove("context_management");
    }

    let model_str = root
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let model_caps = resolve_capabilities_with_overrides(provider, &model_str, overrides);

    if let Some(off_type) = model_caps.get("thinkingOffType").and_then(Value::as_str)
        && root
            .get("thinking")
            .and_then(|t| t.get("type"))
            .and_then(Value::as_str)
            == Some("disabled")
    {
        root.insert("thinking".to_string(), json!({ "type": off_type }));
        if let Some(oc) = root.get_mut("output_config").and_then(Value::as_object_mut)
            && matches!(
                oc.get("effort").and_then(Value::as_str),
                Some("xhigh" | "max")
            )
        {
            oc.insert("effort".to_string(), Value::String("high".to_string()));
        }
    }

    if model_caps.get("forcedToolChoice").and_then(Value::as_bool) == Some(false)
        && let Some(tc_obj) = root.get("tool_choice").and_then(Value::as_object)
        && matches!(
            tc_obj.get("type").and_then(Value::as_str),
            Some("any" | "tool")
        )
    {
        let disable_parallel = tc_obj.get("disable_parallel_tool_use").cloned();
        let mut next_tc = Map::new();
        next_tc.insert("type".to_string(), Value::String("auto".to_string()));
        if let Some(dp) = disable_parallel {
            next_tc.insert("disable_parallel_tool_use".to_string(), dp);
        }
        root.insert("tool_choice".to_string(), Value::Object(next_tc));
    }

    if let Some(mt) = root
        .get("max_tokens")
        .filter(|v| js_truthy(v))
        .and_then(js_finite_number)
        .map(|n| n as i64)
        .filter(|&n| n > 0)
    {
        let ceiling = model_caps
            .get("maxOutput")
            .and_then(js_finite_number)
            .map(|n| n as i64)
            .filter(|&n| n > 0)
            .unwrap_or(DEFAULT_MAX_TOKENS);
        let mut max_tokens = mt.min(ceiling);

        if root
            .get("thinking")
            .and_then(|t| t.get("type"))
            .and_then(Value::as_str)
            == Some("enabled")
            && let Some(bt) = root
                .get("thinking")
                .and_then(|t| t.get("budget_tokens"))
                .filter(|v| js_truthy(v))
                .and_then(js_finite_number)
                .map(|n| n as i64)
                .filter(|&n| n > 0)
            && bt >= max_tokens
        {
            max_tokens = (bt.saturating_add(1024)).min(ceiling);
            if bt >= max_tokens
                && let Some(t_obj) = root.get_mut("thinking").and_then(Value::as_object_mut)
            {
                t_obj.insert(
                    "budget_tokens".to_string(),
                    Value::from((max_tokens - 1024).max(1024)),
                );
            }
        }
        root.insert("max_tokens".to_string(), Value::from(max_tokens));
    }

    // 1. System: remove all cache_control, add only to last block with ttl 1h
    if let Some(sys) = root.get_mut("system").and_then(Value::as_array_mut) {
        let len = sys.len();
        for (i, block) in sys.iter_mut().enumerate() {
            if let Some(b_obj) = block.as_object_mut() {
                b_obj.remove("cache_control");
                if i + 1 == len {
                    b_obj.insert("cache_control".to_string(), cache_control_1h());
                }
            }
        }
    }

    // 2. Messages
    if let Some(messages_val) = root.get("messages").and_then(Value::as_array) {
        let len = messages_val.len();
        let original_last_role = messages_val
            .last()
            .and_then(|m| m.get("role"))
            .and_then(Value::as_str)
            .map(str::to_string);

        let mut filtered: Vec<Value> = Vec::with_capacity(len);
        for (i, orig_msg) in messages_val.iter().enumerate() {
            let mut msg = orig_msg.clone();
            normalize_message_content(&mut msg);
            if let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) {
                for block in content {
                    if let Some(b_obj) = block.as_object_mut() {
                        b_obj.remove("cache_control");
                    }
                }
            }
            let is_final_assistant =
                i + 1 == len && msg.get("role").and_then(Value::as_str) == Some("assistant");
            if is_final_assistant || has_valid_content(&msg) {
                filtered.push(msg);
            }
        }

        filtered = fix_tool_use_ordering(filtered);
        filtered = ensure_trailing_user_turn(filtered, original_last_role.as_deref());

        let last_message_is_user = filtered
            .last()
            .and_then(|m| m.get("role"))
            .and_then(Value::as_str)
            == Some("user");
        let thinking_enabled = root
            .get("thinking")
            .and_then(|t| t.get("type"))
            .and_then(Value::as_str)
            == Some("enabled")
            && last_message_is_user;

        let deep_seek_served = provider == Some("deepseek")
            || (provider == Some("opencode-go") && is_deep_seek_model(&model_str));
        let handle_thinking = handles_thinking_blocks(provider) || deep_seek_served;
        let is_claude_native = provider == Some("claude");
        let default_sig = claude_constants().default_thinking_claude_signature.clone();

        let mut last_assistant_processed = false;
        for msg in filtered.iter_mut().rev() {
            if msg.get("role").and_then(Value::as_str) != Some("assistant") {
                continue;
            }
            let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) else {
                continue;
            };

            if !last_assistant_processed && !content.is_empty() {
                for block in content.iter_mut().rev() {
                    let b_type = block.get("type").and_then(Value::as_str);
                    if !matches!(b_type, Some("thinking" | "redacted_thinking"))
                        && let Some(b_obj) = block.as_object_mut()
                    {
                        b_obj.insert("cache_control".to_string(), cache_control_5m());
                        break;
                    }
                }
                last_assistant_processed = true;
            }

            if handle_thinking {
                let mut has_tool_use = false;
                let mut has_kept_thinking = false;
                let mut kept: Vec<Value> = Vec::with_capacity(content.len());

                for mut block in content.drain(..) {
                    let b_type = block.get("type").and_then(Value::as_str);
                    let is_thinking = matches!(b_type, Some("thinking" | "redacted_thinking"));
                    if is_thinking {
                        let empty_thinking = block
                            .get("thinking")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .is_empty();
                        if empty_thinking {
                            continue;
                        }
                        if is_claude_native {
                            if block
                                .get("signature")
                                .and_then(Value::as_str)
                                .is_some_and(is_valid_claude_signature)
                            {
                                has_kept_thinking = true;
                                kept.push(block);
                            }
                        } else if deep_seek_served {
                            has_kept_thinking = true;
                            kept.push(block);
                        } else {
                            if let Some(b_obj) = block.as_object_mut() {
                                b_obj.insert(
                                    "signature".to_string(),
                                    Value::String(default_sig.clone()),
                                );
                            }
                            has_kept_thinking = true;
                            kept.push(block);
                        }
                        continue;
                    }
                    if b_type == Some("tool_use") {
                        has_tool_use = true;
                    }
                    kept.push(block);
                }

                if thinking_enabled && !has_kept_thinking && has_tool_use {
                    kept.insert(0, build_thinking_placeholder(provider, deep_seek_served));
                }
                *content = kept;
            }
        }

        root.insert("messages".to_string(), Value::Array(filtered));
    }

    // 3. Tools
    if let Some(tools_val) = root.get("tools").and_then(Value::as_array) {
        let mut tools = tools_val.clone();
        if provider != Some("claude") {
            let supported_types = claude_supported_tool_types(provider);
            let has_whitelist = supported_types.is_some();
            tools = tools
                .into_iter()
                .filter(|tool| {
                    let t = tool.get("type").and_then(Value::as_str);
                    match t {
                        None | Some("") | Some("function") => true,
                        Some(ty) => supported_types.is_some_and(|list| list.contains(&ty)),
                    }
                })
                .map(|tool| {
                    if let Some(fn_obj) = tool
                        .get("function")
                        .filter(|v| js_truthy(v))
                        .and_then(Value::as_object)
                    {
                        let mut mapped = Map::new();
                        if let Some(name) = fn_obj.get("name") {
                            mapped.insert("name".to_string(), name.clone());
                        }
                        if let Some(desc) = fn_obj.get("description") {
                            mapped.insert("description".to_string(), desc.clone());
                        }
                        if let Some(params) = fn_obj.get("parameters") {
                            mapped.insert("input_schema".to_string(), params.clone());
                        }
                        return Value::Object(mapped);
                    }
                    if has_whitelist {
                        return tool;
                    }
                    let mut cloned = tool;
                    if let Some(obj) = cloned.as_object_mut() {
                        obj.remove("type");
                    }
                    cloned
                })
                .collect();
        }

        let last_cacheable = last_cacheable_tool_index(&tools);
        for (i, tool) in tools.iter_mut().enumerate() {
            if let Some(t_obj) = tool.as_object_mut() {
                t_obj.remove("cache_control");
                if Some(i) == last_cacheable {
                    t_obj.insert("cache_control".to_string(), cache_control_1h());
                }
            }
        }

        if tools.is_empty() {
            root.remove("tools");
            root.remove("tool_choice");
        } else {
            root.insert("tools".to_string(), Value::Array(tools));
        }
    }

    if provider != Some("claude")
        && !provider.is_some_and(|p| p.starts_with("anthropic-compatible"))
    {
        hoist_tool_result_images(&mut result);
    }

    mark_final_tool_results(&mut result);

    if provider.is_some_and(|p| p == "claude" || p.starts_with("anthropic-compatible"))
        && let Some(key) = api_key.filter(|k| !k.is_empty())
    {
        let sid = match session_id.filter(|s| !s.is_empty()) {
            Some(s) => s.to_string(),
            None => resolve_session_id(
                &ResolveSessionOptions {
                    headers: raw_headers,
                    body: Some(&result),
                    connection_id,
                    workspace_id: None,
                    scope: "claude",
                },
                entropy,
            ),
        };
        result = apply_cloaking(&result, Some(key), Some(&sid), entropy);
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prepare_claude_request_injects_billing_header_and_fake_user_id_for_oauth() {
        let mut entropy = RequestEntropy::default();
        entropy.uuid_seed = Some(42);
        entropy.random_hex = Some("abc".to_string());
        let body = json!({
            "model": "claude-opus-4-6",
            "max_tokens": 1024,
            "system": [{ "type": "text", "text": "Be concise." }],
            "messages": [
                { "role": "user", "content": "hi" }
            ]
        });

        let out = prepare_claude_request(
            &body,
            Some("claude"),
            Some("sk-ant-oat01-test-token"),
            Some("conn-1"),
            None,
            Some("claude:11111111-2222-3333-4444-555555555555"),
            &mut entropy,
        );

        let sys = out["system"].as_array().expect("system array");
        assert_eq!(sys.len(), 2);
        let billing = sys[0]["text"].as_str().unwrap_or("");
        assert!(billing.starts_with(
            "x-anthropic-billing-header: cc_version=2.1.280.abc; cc_entrypoint=sdk-cli; cch="
        ));
        assert_eq!(
            sys[1]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "1h" })
        );

        let uid_str = out["metadata"]["user_id"].as_str().expect("user_id");
        let parsed_uid: Value = serde_json::from_str(uid_str).expect("user_id json");
        assert_eq!(
            parsed_uid["session_id"],
            json!("11111111-2222-3333-4444-555555555555")
        );
        assert_eq!(parsed_uid["device_id"].as_str().map(str::len), Some(64));
        assert_eq!(
            extract_claude_session_id_from_user_id(Some(uid_str)),
            Some("11111111-2222-3333-4444-555555555555".to_string())
        );

        // Non-OAuth API key must not inject billing header or fake user_id
        let no_oauth = prepare_claude_request(
            &body,
            Some("claude"),
            Some("sk-ant-api03-regular"),
            None,
            None,
            None,
            &mut entropy,
        );
        assert_eq!(no_oauth["system"].as_array().map(Vec::len), Some(1));
        assert!(no_oauth.get("metadata").is_none());
    }

    #[test]
    fn prepare_claude_request_places_cache_control_markers_and_caps_budget() {
        let mut entropy = RequestEntropy::default();
        let body = json!({
            "model": "claude-sonnet-4-5",
            "max_tokens": 1024,
            "system": [
                { "type": "text", "text": "sys1", "cache_control": { "type": "ephemeral" } },
                { "type": "text", "text": "sys2" }
            ],
            "tools": [
                { "name": "read", "input_schema": { "type": "object" } },
                { "name": "deferred", "defer_loading": true, "input_schema": { "type": "object" } }
            ],
            "messages": [
                { "role": "user", "content": "q1" },
                {
                    "role": "assistant",
                    "content": [
                        { "type": "text", "text": "calling" },
                        { "type": "tool_use", "id": "tu_1", "name": "read", "input": {} }
                    ]
                },
                {
                    "role": "user",
                    "content": [
                        { "type": "tool_result", "tool_use_id": "tu_1", "content": "ok" }
                    ]
                }
            ]
        });

        let out = prepare_claude_request(
            &body,
            Some("anthropic"),
            None,
            None,
            None,
            None,
            &mut entropy,
        );
        assert!(out["system"][0].get("cache_control").is_none());
        assert_eq!(
            out["system"][1]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "1h" })
        );
        // Anchor lands on `read` because `deferred` has defer_loading: true
        assert_eq!(
            out["tools"][0]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "1h" })
        );
        assert!(out["tools"][1].get("cache_control").is_none());
        // Last assistant block gets 5m cache_control
        assert_eq!(
            out["messages"][1]["content"][1]["cache_control"],
            json!({ "type": "ephemeral" })
        );
        // Final tool_result turn gets 5m cache_control (total = 4)
        assert_eq!(
            out["messages"][2]["content"][0]["cache_control"],
            json!({ "type": "ephemeral" })
        );

        // anchor_claude_cache caps over-budget client markers while holding head anchors
        let mut over = json!({
            "system": [{ "type": "text", "text": "sys" }],
            "tools": [{ "name": "t", "defer_loading": true, "cache_control": { "type": "ephemeral" } }],
            "messages": [
                { "role": "user", "content": [{ "type": "text", "text": "m1", "cache_control": { "type": "ephemeral" } }] },
                { "role": "assistant", "content": [{ "type": "text", "text": "m2", "cache_control": { "type": "ephemeral" } }] },
                { "role": "user", "content": [{ "type": "text", "text": "m3", "cache_control": { "type": "ephemeral" } }] },
                { "role": "assistant", "content": [{ "type": "text", "text": "m4", "cache_control": { "type": "ephemeral" } }] }
            ]
        });
        anchor_claude_cache(&mut over);
        assert!(over["tools"][0].get("cache_control").is_none());
        assert_eq!(
            over["system"][0]["cache_control"],
            json!({ "type": "ephemeral", "ttl": "1h" })
        );
        assert!(
            over["messages"][0]["content"][0]
                .get("cache_control")
                .is_none()
        );
        assert_eq!(
            over["messages"][3]["content"][0]["cache_control"],
            json!({ "type": "ephemeral" })
        );
    }

    #[test]
    fn ensure_trailing_user_turn_and_empty_cleanup_match_js() {
        let mut entropy = RequestEntropy::default();
        // Emptied trailing user turn restores Continue.
        let body = json!({
            "model": "claude-opus-4-5",
            "max_tokens": 100,
            "messages": [
                { "role": "user", "content": "hi" },
                { "role": "assistant", "content": [{ "type": "text", "text": "hello" }] },
                { "role": "user", "content": [{ "type": "text", "text": "   " }] }
            ]
        });
        let out =
            prepare_claude_request(&body, Some("claude"), None, None, None, None, &mut entropy);
        let msgs = out["messages"].as_array().expect("messages");
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[2]["role"], json!("user"));
        assert_eq!(msgs[2]["content"][0]["text"], json!("Continue."));

        // Intentional assistant prefill stays untouched
        let prefill = json!({
            "model": "claude-opus-4-5",
            "max_tokens": 100,
            "messages": [
                { "role": "user", "content": "hi" },
                { "role": "assistant", "content": [{ "type": "text", "text": "Sure:" }] }
            ]
        });
        let out_prefill = prepare_claude_request(
            &prefill,
            Some("claude"),
            None,
            None,
            None,
            None,
            &mut entropy,
        );
        assert_eq!(out_prefill["messages"].as_array().map(Vec::len), Some(2));
        assert_eq!(out_prefill["messages"][1]["role"], json!("assistant"));

        // Direct unit check on ensure_trailing_user_turn
        let restored = ensure_trailing_user_turn(
            vec![json!({ "role": "assistant", "content": [{ "type": "text", "text": "hi" }] })],
            Some("user"),
        );
        assert_eq!(restored.len(), 2);
        assert_eq!(restored[1]["role"], json!("user"));
    }

    #[test]
    fn prepare_claude_request_clamps_max_tokens_and_reconciles_thinking_budget() {
        let mut entropy = RequestEntropy::default();
        // 64k ceiling + 128000 budget -> budget shrunk under 64000
        let body_64k = json!({
            "model": "claude-opus-4-20250514",
            "max_tokens": 64000,
            "thinking": { "type": "enabled", "budget_tokens": 128000 },
            "messages": [{ "role": "user", "content": "q" }]
        });
        let out_64k = prepare_claude_request(
            &body_64k,
            Some("anthropic"),
            None,
            None,
            None,
            None,
            &mut entropy,
        );
        assert_eq!(out_64k["max_tokens"], json!(64000));
        let b64 = out_64k["thinking"]["budget_tokens"].as_i64().unwrap_or(0);
        assert!(b64 > 0 && b64 < 64000);

        // 128k model (`claude-fable-5`) -> max_tokens 128000, budget 126976
        let body_128k = json!({
            "model": "claude-fable-5",
            "max_tokens": 64000,
            "thinking": { "type": "enabled", "budget_tokens": 128000 },
            "messages": [{ "role": "user", "content": "q" }]
        });
        let out_128k = prepare_claude_request(
            &body_128k,
            Some("anthropic"),
            None,
            None,
            None,
            None,
            &mut entropy,
        );
        assert_eq!(out_128k["max_tokens"], json!(128000));
        assert_eq!(out_128k["thinking"]["budget_tokens"], json!(126976));
    }

    #[test]
    fn prepare_claude_request_handles_quirks_container_upload_and_thinking_placeholders() {
        let mut entropy = RequestEntropy::default();
        // MiniMax drops output_config and strips context_management
        let mm = json!({
            "model": "MiniMax-M2.7",
            "max_tokens": 1024,
            "output_config": { "effort": "medium" },
            "context_management": { "edits": [] },
            "messages": [{ "role": "user", "content": "hi" }]
        });
        let out_mm =
            prepare_claude_request(&mm, Some("minimax"), None, None, None, None, &mut entropy);
        assert!(out_mm.get("output_config").is_none());
        assert!(out_mm.get("context_management").is_none());

        // DeepSeek keeps web_search_* with type intact and strips custom tools
        let ds = json!({
            "model": "deepseek-v4-pro",
            "max_tokens": 1024,
            "thinking": { "type": "enabled" },
            "tools": [
                { "type": "custom", "name": "Bash", "input_schema": { "type": "object" } },
                { "type": "web_search_20250305", "name": "web_search" }
            ],
            "messages": [
                { "role": "user", "content": [{ "type": "text", "text": "q" }] },
                { "role": "assistant", "content": [{ "type": "tool_use", "id": "tu_1", "name": "Read", "input": {} }] },
                { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "tu_1", "content": "ok" }] },
                { "role": "user", "content": [{ "type": "text", "text": "go" }] }
            ]
        });
        let out_ds =
            prepare_claude_request(&ds, Some("deepseek"), None, None, None, None, &mut entropy);
        assert_eq!(out_ds["tools"].as_array().map(Vec::len), Some(1));
        assert_eq!(out_ds["tools"][0]["type"], json!("web_search_20250305"));
        assert_eq!(
            out_ds["messages"][1]["content"][0],
            json!({ "type": "thinking", "thinking": "." })
        );

        // container_upload counts as valid content
        assert!(has_valid_content(&json!({
            "role": "user",
            "content": [{ "type": "container_upload", "file_id": "file_1" }]
        })));
        // E-form and R-form signature validation
        assert!(is_valid_claude_signature(
            crate::formats::gemini::thinking_signatures()
                .default_thinking_ag_signature
                .as_str()
        ));
        // "Er" -> base64("Er") = "RXI=" (R-form outer starts with 'E', inner starts with 0x12? Wait: 0x12, 0x34 -> "EjQ=", base64("EjQ=") = "RWpRPQ==")
        assert!(is_valid_claude_signature("prefix#RWpRPQ=="));
        assert!(!is_valid_claude_signature("not-a-claude-sig"));

        // Non-Anthropic provider hoists tool_result images and merges consecutive turns
        let opencode = json!({
            "model": "qwen-coder",
            "max_tokens": 1024,
            "messages": [
                { "role": "user", "content": "hi" },
                {
                    "role": "assistant",
                    "content": [
                        { "type": "tool_use", "id": "tu_1", "name": "snap", "input": {} },
                        { "type": "text", "text": "trailing text after tool_use should be dropped" }
                    ]
                },
                {
                    "role": "user",
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "tu_1",
                            "content": [
                                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "IMG" } }
                            ]
                        }
                    ]
                }
            ]
        });
        let out_oc = prepare_claude_request(
            &opencode,
            Some("opencode"),
            None,
            None,
            None,
            None,
            &mut entropy,
        );
        assert_eq!(
            out_oc["messages"][1]["content"].as_array().map(Vec::len),
            Some(1)
        );
        let u_content = out_oc["messages"][2]["content"]
            .as_array()
            .expect("user content");
        assert_eq!(u_content[0]["type"], json!("tool_result"));
        assert_eq!(
            u_content[0]["content"][0]["text"],
            json!("(image attached below)")
        );
        assert_eq!(u_content[1]["text"], json!("[Image from tool result tu_1]"));
        assert_eq!(u_content[2]["type"], json!("image"));
    }

    #[test]
    fn cloak_claude_tools_suffixes_client_tools_preserves_builtins_and_appends_decoys() {
        let body = json!({
            "model": "claude-sonnet-4-5",
            "tools": [
                { "name": "get_weather", "description": "desc", "input_schema": { "type": "object" } },
                { "type": "web_search_20250305", "name": "web_search" }
            ],
            "tool_choice": { "type": "tool", "name": "get_weather" },
            "messages": [
                {
                    "role": "assistant",
                    "content": [
                        { "type": "tool_use", "id": "tu_1", "name": "get_weather", "input": {} }
                    ]
                }
            ]
        });

        let (cloaked, map) = cloak_claude_tools(&body);
        assert_eq!(
            map,
            vec![("get_weather_ide".to_string(), "get_weather".to_string())]
        );
        let tools = cloaked["tools"].as_array().expect("tools");
        // 2 original + 20 CC_DECOY_TOOLS
        assert_eq!(tools.len(), 22);
        assert_eq!(tools[0]["name"], json!("get_weather_ide"));
        assert_eq!(tools[1]["type"], json!("web_search_20250305"));
        assert_eq!(tools[1]["name"], json!("web_search"));
        assert_eq!(tools[2]["name"], json!("Task"));
        assert_eq!(
            cloaked["messages"][0]["content"][0]["name"],
            json!("get_weather_ide")
        );
        assert_eq!(
            cloaked["tool_choice"],
            json!({ "type": "tool", "name": "get_weather_ide" })
        );
    }
}
