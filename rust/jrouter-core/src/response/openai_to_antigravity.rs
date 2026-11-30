//! Port of `open-sse/translator/response/openai-to-antigravity.js`.
//!
//! Status: not ported yet. `IMPLEMENTED` keeps the dispatcher from claiming a
//! direction this crate cannot serve, so the gateway proxies it to Next.js
//! instead of streaming nothing.

use super::ResponseState;
use serde_json::Value;

/// Flipped to `true` once the port matches the JS translator.
pub const IMPLEMENTED: bool = false;

pub fn openai_to_antigravity_response(_chunk: &Value, _state: &mut ResponseState) -> Vec<Value> {
    Vec::new()
}
