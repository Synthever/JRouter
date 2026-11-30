//! Response-side (streaming SSE chunk) translators.
//!
//! One pure-Rust home for the per-chunk conversions that
//! `open-sse/translator/response/*` performs in JavaScript, so an Axum gateway
//! can stream a provider response straight to the client without crossing back
//! into Node.
//!
//! Every translator has the same shape: `(&Value, &mut ResponseState) -> Vec<Value>`,
//! mirroring the JS `(chunk, state) => chunk[]` contract. The JS side still owns
//! its own copies; these are used by the Rust gateway only.

use serde_json::{Map, Value, json};
use std::collections::HashMap;

pub mod claude_to_openai;
pub mod gemini_to_openai;
pub mod kiro_to_claude;
pub mod kiro_to_openai;
pub mod openai_responses;
pub mod openai_to_antigravity;
pub mod openai_to_claude;

pub const ROLE_ASSISTANT: &str = "assistant";

pub const OPENAI_FINISH_STOP: &str = "stop";
pub const OPENAI_FINISH_LENGTH: &str = "length";
pub const OPENAI_FINISH_TOOL_CALLS: &str = "tool_calls";
pub const OPENAI_FINISH_CONTENT_FILTER: &str = "content_filter";

pub const CLAUDE_STOP_END_TURN: &str = "end_turn";
pub const CLAUDE_STOP_MAX_TOKENS: &str = "max_tokens";
pub const CLAUDE_STOP_TOOL_USE: &str = "tool_use";
pub const CLAUDE_STOP_STOP_SEQUENCE: &str = "stop_sequence";
pub const CLAUDE_STOP_REFUSAL: &str = "refusal";

const DEFAULT_IMAGE_MIME: &str = "image/png";

/// Everything a chunk translator may need to remember between chunks.
///
/// The JS translators share one mutable `state` object; this is that object with
/// every field any port touches, so the ports stay a mechanical translation.
#[derive(Debug, Clone)]
pub struct ResponseState {
    /// `chatcmpl-*` id source. Set once from the first upstream chunk.
    pub message_id: Option<String>,
    pub model: Option<String>,
    /// Fixed `created` timestamp (seconds). Tests pin it; production leaves it
    /// `None` and the clock is read once per chunk.
    pub now_secs: Option<i64>,
    /// Fixed wall clock in milliseconds. The JS translators build ids from
    /// `Date.now()` (millis) while `created` uses `Math.floor(Date.now()/1000)`,
    /// so both clocks have to be pinnable.
    pub now_ms: Option<i64>,

    // --- Gemini / Antigravity ---
    pub function_index: usize,
    pub gemini_tool_call_count: usize,
    pub pending_thought_signature: Option<String>,
    /// Thought signatures captured while streaming, keyed by tool-call id.
    pub thought_signatures: Vec<(String, String)>,
    pub session_id: Option<String>,

    // --- Claude ---
    pub claude_block_index: i64,
    pub sent_tool_use: bool,
    pub thinking_signature: Option<String>,
    /// Index of a built-in `server_tool_use` block, whose deltas are dropped.
    pub server_tool_block_index: i64,
    pub tool_call_index: usize,
    pub text_block_started: bool,
    pub thinking_block_started: bool,
    pub finish_reason_sent: bool,

    // --- OpenAI (both directions) ---
    /// Tool-call bookkeeping for the OpenAI → Claude direction.
    pub tool_calls: HashMap<i64, Value>,
    pub finish_reason: Option<String>,
    pub usage: Option<Value>,
    pub reasoning_text: String,

    // --- shared ---
    /// Cloaked tool names to restore on the way out (AG / Claude cloaking).
    pub tool_name_map: Option<HashMap<String, String>>,
    /// Per-translator bookkeeping that has no shared meaning. Each port owns its
    /// own key prefix (`"kiro:..."`, `"responses:..."`) so two translators never
    /// collide, and no port needs to grow this struct.
    pub scratch: HashMap<String, Value>,
}

fn system_now_ms() -> i64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(_) => 0,
    }
}

impl Default for ResponseState {
    /// Mirrors `initState()` in `open-sse/translator/index.js`: block indexes
    /// start at -1, not 0, so "no block seen yet" cannot be mistaken for block 0.
    fn default() -> Self {
        Self {
            message_id: None,
            model: None,
            now_secs: None,
            now_ms: None,
            function_index: 0,
            gemini_tool_call_count: 0,
            pending_thought_signature: None,
            thought_signatures: Vec::new(),
            session_id: None,
            claude_block_index: -1,
            sent_tool_use: false,
            thinking_signature: None,
            server_tool_block_index: -1,
            tool_call_index: 0,
            text_block_started: false,
            thinking_block_started: false,
            finish_reason_sent: false,
            tool_calls: HashMap::new(),
            finish_reason: None,
            usage: None,
            reasoning_text: String::new(),
            tool_name_map: None,
            scratch: HashMap::new(),
        }
    }
}

impl ResponseState {
    /// Wall clock in milliseconds (what the JS id builders use).
    pub fn now_ms(&self) -> i64 {
        self.now_ms.unwrap_or_else(system_now_ms)
    }

    /// Wall clock in whole seconds (`created` on every chunk).
    pub fn now(&self) -> i64 {
        self.now_secs.unwrap_or_else(|| system_now_ms() / 1000)
    }

    /// Restore a cloaked tool name, leaving unknown names untouched.
    pub fn original_tool_name(&self, name: &str) -> String {
        self.tool_name_map
            .as_ref()
            .and_then(|map| map.get(name))
            .cloned()
            .unwrap_or_else(|| name.to_string())
    }
}

/// Build one OpenAI `chat.completion.chunk`.
pub fn build_chunk(state: &ResponseState, delta: Value, finish_reason: Option<&str>) -> Value {
    json!({
        "id": format!("chatcmpl-{}", state.message_id.clone().unwrap_or_default()),
        "object": "chat.completion.chunk",
        "created": state.now(),
        "model": state.model.clone().unwrap_or_default(),
        "choices": [{
            "index": 0,
            "delta": delta,
            "finish_reason": finish_reason,
        }],
    })
}

/// Gemini-style chunk meta uses `state.messageId` verbatim (no prefix) for other
/// translators, so callers that need it pass their own id prefix.
pub fn build_chunk_raw(
    id: &str,
    created: i64,
    model: &str,
    delta: Value,
    finish_reason: Option<&str>,
) -> Value {
    json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": delta,
            "finish_reason": finish_reason,
        }],
    })
}

pub fn reasoning_delta(text: &str) -> Value {
    json!({ "reasoning_content": text })
}

pub fn encode_data_uri(mime_type: &str, base64: &str) -> String {
    format!("data:{mime_type};base64,{base64}")
}

/// `buildUsage` from `open-sse/translator/concerns/usage.js`.
pub fn build_usage(
    prompt_tokens: i64,
    completion_tokens: i64,
    total_tokens: i64,
    cached_tokens: i64,
    cache_creation_tokens: i64,
    reasoning_tokens: i64,
) -> Value {
    let mut usage = Map::new();
    usage.insert("prompt_tokens".into(), json!(prompt_tokens));
    usage.insert("completion_tokens".into(), json!(completion_tokens));
    usage.insert("total_tokens".into(), json!(total_tokens));
    if cached_tokens > 0 || cache_creation_tokens > 0 {
        let mut details = Map::new();
        if cached_tokens > 0 {
            details.insert("cached_tokens".into(), json!(cached_tokens));
        }
        if cache_creation_tokens > 0 {
            details.insert("cache_creation_tokens".into(), json!(cache_creation_tokens));
        }
        usage.insert("prompt_tokens_details".into(), Value::Object(details));
    }
    if reasoning_tokens > 0 {
        usage.insert(
            "completion_tokens_details".into(),
            json!({ "reasoning_tokens": reasoning_tokens }),
        );
    }
    Value::Object(usage)
}

fn n(value: Option<&Value>) -> i64 {
    value.and_then(Value::as_i64).unwrap_or(0)
}

/// `toOpenAIUsage(raw, kind)` — provider-native usage to OpenAI usage.
pub fn to_openai_usage(raw: Option<&Value>, kind: &str) -> Option<Value> {
    let raw = raw?.as_object()?;
    let get = |key: &str| n(raw.get(key));
    Some(match kind {
        "claude" => {
            let prompt = get("input_tokens")
                + get("cache_read_input_tokens")
                + get("cache_creation_input_tokens");
            let output = get("output_tokens");
            build_usage(
                prompt,
                output,
                prompt + output,
                get("cache_read_input_tokens"),
                get("cache_creation_input_tokens"),
                0,
            )
        }
        "gemini" => {
            let cached = get("cachedContentTokenCount");
            let prompt = get("promptTokenCount");
            let thoughts = get("thoughtsTokenCount");
            let total = get("totalTokenCount");
            let mut candidates = get("candidatesTokenCount");
            if candidates == 0 && total > 0 {
                candidates = (total - prompt - thoughts).max(0);
            }
            build_usage(
                prompt,
                candidates + thoughts,
                total,
                cached,
                0,
                thoughts,
            )
        }
        "kiro" => {
            let input = get("inputTokens");
            let output = get("outputTokens");
            let cached = get("cache_read_input_tokens")
                .max(get("cachedTokens"))
                .max(get("cached_tokens"));
            let cache_creation = get("cache_creation_input_tokens");
            build_usage(
                input,
                output,
                input + output,
                cached,
                cache_creation,
                0,
            )
        }
        "ollama" => {
            let input = get("prompt_eval_count");
            let output = get("eval_count");
            build_usage(
                input,
                output,
                input + output,
                get("prompt_eval_cached_count"),
                0,
                0,
            )
        }
        "commandcode" => {
            let input = get("inputTokens");
            let output = get("outputTokens");
            let total = raw
                .get("totalTokens")
                .and_then(Value::as_i64)
                .unwrap_or(input + output);
            build_usage(input, output, total, 0, 0, 0)
        }
        _ => return None,
    })
}

/// `toOpenAIFinish(reason, format)`.
pub fn to_openai_finish(reason: &str, format: &str) -> String {
    match format {
        "claude" => match reason {
            CLAUDE_STOP_END_TURN | CLAUDE_STOP_STOP_SEQUENCE => OPENAI_FINISH_STOP,
            CLAUDE_STOP_MAX_TOKENS => OPENAI_FINISH_LENGTH,
            CLAUDE_STOP_TOOL_USE => OPENAI_FINISH_TOOL_CALLS,
            CLAUDE_STOP_REFUSAL => OPENAI_FINISH_CONTENT_FILTER,
            _ => OPENAI_FINISH_STOP,
        }
        .to_string(),
        "commandcode" => match reason {
            "stop" => OPENAI_FINISH_STOP,
            "length" => OPENAI_FINISH_LENGTH,
            "tool-calls" | "tool_use" => OPENAI_FINISH_TOOL_CALLS,
            "content-filter" => OPENAI_FINISH_CONTENT_FILTER,
            "error" => OPENAI_FINISH_STOP,
            other => other,
        }
        .to_string(),
        "gemini" => match reason.to_uppercase().as_str() {
            "STOP" => OPENAI_FINISH_STOP,
            "MAX_TOKENS" => OPENAI_FINISH_LENGTH,
            "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" => {
                OPENAI_FINISH_CONTENT_FILTER
            }
            _ => OPENAI_FINISH_STOP,
        }
        .to_string(),
        "kiro" | "ollama" => match reason {
            "tool_calls" | "tool_use" => OPENAI_FINISH_TOOL_CALLS,
            "length" | "max_tokens" => OPENAI_FINISH_LENGTH,
            _ => OPENAI_FINISH_STOP,
        }
        .to_string(),
        _ => {
            if reason.is_empty() {
                OPENAI_FINISH_STOP.to_string()
            } else {
                reason.to_string()
            }
        }
    }
}

/// `upstream → openai` conversions this crate implements.
pub fn upstream_to_openai_supported(format: &str) -> bool {
    match format {
        "openai" | "gemini" | "gemini-cli" | "antigravity" | "vertex" | "claude" => true,
        "kiro" => kiro_to_openai::IMPLEMENTED,
        "openai-responses" => openai_responses::IMPLEMENTED,
        _ => false,
    }
}

/// `openai → client` conversions this crate implements.
pub fn openai_to_client_supported(format: &str) -> bool {
    match format {
        "openai" => true,
        "claude" => openai_to_claude::IMPLEMENTED,
        "antigravity" => openai_to_antigravity::IMPLEMENTED,
        "openai-responses" => openai_responses::IMPLEMENTED,
        _ => false,
    }
}

/// True when `translate_response` can serve this direction completely.
pub fn is_supported_pair(upstream_format: &str, client_format: &str) -> bool {
    if upstream_format == client_format {
        return true;
    }
    if matches!((upstream_format, client_format), ("kiro", "claude")) {
        return kiro_to_claude::IMPLEMENTED;
    }
    upstream_to_openai_supported(upstream_format) && openai_to_client_supported(client_format)
}

/// Step 1 of the pivot: upstream-native chunk → OpenAI chunks.
fn upstream_to_openai(upstream_format: &str, chunk: &Value, state: &mut ResponseState) -> Vec<Value> {
    match upstream_format {
        "gemini" | "gemini-cli" | "antigravity" | "vertex" => {
            gemini_to_openai::gemini_to_openai_response(chunk, state)
        }
        "claude" => claude_to_openai::claude_to_openai_response(chunk, state),
        "kiro" => kiro_to_openai::kiro_to_openai_response(chunk, state),
        "openai-responses" => openai_responses::openai_responses_to_openai_response(chunk, state),
        // No translator registered: the JS dispatcher passes the chunk through.
        _ => vec![chunk.clone()],
    }
}

/// Step 2 of the pivot: OpenAI chunk → client-native chunk.
fn openai_to_client(client_format: &str, chunk: &Value, state: &mut ResponseState) -> Vec<Value> {
    match client_format {
        "claude" => openai_to_claude::openai_to_claude_response(chunk, state),
        "antigravity" => openai_to_antigravity::openai_to_antigravity_response(chunk, state),
        "openai-responses" => openai_responses::openai_to_responses_response(chunk, state),
        _ => vec![chunk.clone()],
    }
}

/// Translate one upstream chunk into zero or more client chunks.
///
/// Argument order follows the JS dispatcher: the first argument is the format the
/// provider streams, the second is the format the client expects.
pub fn translate_response(
    upstream_format: &str,
    client_format: &str,
    chunk: &Value,
    state: &mut ResponseState,
) -> Vec<Value> {
    if upstream_format == client_format {
        return vec![chunk.clone()];
    }

    // Direct route: pairs whose shape does not fit the OpenAI pivot.
    if matches!((upstream_format, client_format), ("kiro", "claude")) {
        return kiro_to_claude::kiro_to_claude_response(chunk, state);
    }

    let mut results = if upstream_format == "openai" {
        vec![chunk.clone()]
    } else {
        upstream_to_openai(upstream_format, chunk, state)
    };

    if client_format != "openai" {
        let mut converted: Vec<Value> = Vec::new();
        for item in &results {
            converted.extend(openai_to_client(client_format, item, state));
        }
        results = converted;
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_shape_matches_the_js_builder() {
        let state = ResponseState {
            message_id: Some("abc".into()),
            model: Some("m".into()),
            now_secs: Some(1700000000),
            ..Default::default()
        };
        let chunk = build_chunk(&state, json!({ "content": "hi" }), None);
        assert_eq!(chunk["id"], json!("chatcmpl-abc"));
        assert_eq!(chunk["object"], json!("chat.completion.chunk"));
        assert_eq!(chunk["created"], json!(1700000000));
        assert_eq!(chunk["model"], json!("m"));
        assert_eq!(chunk["choices"][0]["index"], json!(0));
        assert_eq!(chunk["choices"][0]["delta"]["content"], json!("hi"));
        assert_eq!(chunk["choices"][0]["finish_reason"], Value::Null);
    }

    #[test]
    fn usage_matches_the_js_math() {
        let claude = to_openai_usage(
            Some(&json!({
                "input_tokens": 10,
                "output_tokens": 5,
                "cache_read_input_tokens": 3,
                "cache_creation_input_tokens": 2
            })),
            "claude",
        )
        .expect("usage");
        assert_eq!(claude["prompt_tokens"], json!(15));
        assert_eq!(claude["completion_tokens"], json!(5));
        assert_eq!(claude["total_tokens"], json!(20));
        assert_eq!(claude["prompt_tokens_details"]["cached_tokens"], json!(3));
        assert_eq!(
            claude["prompt_tokens_details"]["cache_creation_tokens"],
            json!(2)
        );

        let gemini = to_openai_usage(
            Some(&json!({
                "promptTokenCount": 100,
                "thoughtsTokenCount": 20,
                "totalTokenCount": 150,
                "candidatesTokenCount": 30,
                "cachedContentTokenCount": 7
            })),
            "gemini",
        )
        .expect("usage");
        assert_eq!(gemini["completion_tokens"], json!(50));
        assert_eq!(gemini["completion_tokens_details"]["reasoning_tokens"], json!(20));

        // candidates derived from total when upstream omits it
        let derived = to_openai_usage(
            Some(&json!({ "promptTokenCount": 10, "thoughtsTokenCount": 5, "totalTokenCount": 30 })),
            "gemini",
        )
        .expect("usage");
        assert_eq!(derived["completion_tokens"], json!(20));

        assert!(to_openai_usage(None, "gemini").is_none());
        assert!(to_openai_usage(Some(&json!({})), "unknown").is_none());
    }

    #[test]
    fn finish_reasons_follow_the_js_table() {
        assert_eq!(to_openai_finish("end_turn", "claude"), "stop");
        assert_eq!(to_openai_finish("max_tokens", "claude"), "length");
        assert_eq!(to_openai_finish("tool_use", "claude"), "tool_calls");
        assert_eq!(to_openai_finish("refusal", "claude"), "content_filter");
        assert_eq!(to_openai_finish("MAX_TOKENS", "gemini"), "length");
        assert_eq!(to_openai_finish("safety", "gemini"), "content_filter");
        assert_eq!(to_openai_finish("tool_calls", "kiro"), "tool_calls");
        assert_eq!(to_openai_finish("length", "ollama"), "length");
        assert_eq!(to_openai_finish("weird", "other"), "weird");
        assert_eq!(to_openai_finish("", "other"), "stop");
    }

    #[test]
    fn same_format_chunks_pass_through_untouched() {
        let chunk = json!({ "id": "x", "choices": [] });
        let out = translate_response("claude", "claude", &chunk, &mut ResponseState::default());
        assert_eq!(out, vec![chunk]);
    }

    #[test]
    fn support_matrix_matches_the_ported_directions() {
        assert!(is_supported_pair("claude", "openai"));
        assert!(is_supported_pair("gemini", "openai"));
        assert!(is_supported_pair("claude", "claude"));
        // Ports still in progress must not be advertised.
        assert_eq!(
            is_supported_pair("openai", "claude"),
            openai_to_claude::IMPLEMENTED
        );
        assert_eq!(
            is_supported_pair("kiro", "claude"),
            kiro_to_claude::IMPLEMENTED
        );
        // openai → gemini is not ported yet: the gateway must fall back.
        assert!(!is_supported_pair("openai", "gemini"));
        assert!(!is_supported_pair("gemini", "claude"));
    }
}
