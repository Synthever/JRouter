//! Port of `open-sse/translator/response/openai-responses.js` (both directions).
//!
//! Status: not ported yet. See `IMPLEMENTED`.

use super::ResponseState;
use serde_json::Value;

/// Flipped to `true` once the port matches the JS translator.
pub const IMPLEMENTED: bool = false;

/// OpenAI chunk → Responses API event.
pub fn openai_to_responses_response(_chunk: &Value, _state: &mut ResponseState) -> Vec<Value> {
    Vec::new()
}

/// Responses API event → OpenAI chunk.
pub fn openai_responses_to_openai_response(
    _chunk: &Value,
    _state: &mut ResponseState,
) -> Vec<Value> {
    Vec::new()
}
