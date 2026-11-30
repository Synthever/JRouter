use crate::concerns::json::{js_finite_number, js_truthy};
use serde_json::Value;

pub const DEFAULT_MAX_TOKENS: i64 = 64_000;
pub const DEFAULT_MIN_TOKENS: i64 = 32_000;

/// Port of `adjustMaxTokens` (`open-sse/translator/formats/maxTokens.js`).
pub fn adjust_max_tokens(body: &Value, ceiling: Option<i64>) -> i64 {
    let ceiling = ceiling.unwrap_or(DEFAULT_MAX_TOKENS);
    let mut max_tokens = body
        .get("max_tokens")
        .filter(|v| js_truthy(v))
        .and_then(js_finite_number)
        .map(|n| n as i64)
        .unwrap_or(DEFAULT_MAX_TOKENS);

    if let Some(tools) = body.get("tools").and_then(Value::as_array)
        && !tools.is_empty()
        && max_tokens < DEFAULT_MIN_TOKENS
    {
        max_tokens = DEFAULT_MIN_TOKENS;
    }

    if let Some(bt) = body
        .get("thinking")
        .and_then(|t| t.get("budget_tokens"))
        .filter(|v| js_truthy(v))
        .and_then(js_finite_number)
        .map(|n| n as i64)
        && max_tokens <= bt
    {
        max_tokens = bt.saturating_add(1024);
    }

    if max_tokens > ceiling {
        max_tokens = ceiling;
    }

    max_tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn adjust_max_tokens_matches_js_rules() {
        assert_eq!(adjust_max_tokens(&json!({}), None), 64_000);
        assert_eq!(adjust_max_tokens(&json!({ "max_tokens": 0 }), None), 64_000);
        assert_eq!(
            adjust_max_tokens(&json!({ "max_tokens": 4096 }), None),
            4096
        );
        assert_eq!(
            adjust_max_tokens(
                &json!({ "max_tokens": 4096, "tools": [{ "name": "t" }] }),
                None
            ),
            32_000
        );
        assert_eq!(
            adjust_max_tokens(
                &json!({ "max_tokens": 8192, "thinking": { "budget_tokens": 16000 } }),
                None
            ),
            17_024
        );
        assert_eq!(
            adjust_max_tokens(
                &json!({ "max_tokens": 128_000, "thinking": { "budget_tokens": 64_000 } }),
                Some(128_000)
            ),
            128_000
        );
        assert_eq!(
            adjust_max_tokens(&json!({ "max_tokens": 100_000 }), None),
            64_000
        );
    }
}
