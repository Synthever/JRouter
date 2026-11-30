//! SSE framing for the native chat path.
//!
//! Port of the pieces of `open-sse/utils/streamHelpers.js` the gateway needs:
//! `parseSSELine` and `formatSSE` (including the usage trimming that keeps a
//! `usage: null` or `perf_metrics: null` field off the wire).

use serde_json::{Value, json};

/// Parse one SSE line into a JSON payload (or the `[DONE]` sentinel).
pub fn parse_sse_line(line: &str, format: Option<&str>) -> Option<Value> {
    if line.is_empty() {
        return None;
    }
    if format == Some("ollama") {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            return None;
        }
        return serde_json::from_str(trimmed).ok();
    }
    // The JS checks `line.charCodeAt(0) !== 100`: the line must start with 'd'.
    if !line.starts_with('d') {
        return None;
    }
    let data = line.get(5..).unwrap_or("").trim();
    if data == "[DONE]" {
        return Some(json!({ "done": true }));
    }
    serde_json::from_str(data).ok()
}

/// Drop `usage: null`, `usage.perf_metrics: null`, and the same inside `response`.
pub fn clean_usage_payload(payload: &Value) -> Value {
    if !payload.is_object() {
        return payload.clone();
    }
    let mut cleaned = payload.clone();
    let Some(map) = cleaned.as_object_mut() else {
        return cleaned;
    };

    if let Some(usage) = map.get("usage") {
        if usage.is_null() {
            map.remove("usage");
        } else if usage.is_object() && usage.get("perf_metrics").is_some_and(Value::is_null) {
            let mut trimmed = usage.clone();
            if let Some(trimmed_map) = trimmed.as_object_mut() {
                trimmed_map.remove("perf_metrics");
            }
            map.insert("usage".to_string(), trimmed);
        }
    }

    if let Some(response) = map.get("response")
        && response.is_object()
    {
        let cleaned_response = clean_usage_payload(response);
        if cleaned_response != *response {
            map.insert("response".to_string(), cleaned_response);
        }
    }

    cleaned
}

fn frame_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Format one payload as an SSE frame for the client's format.
pub fn format_sse(data: &Value, client_format: &str) -> String {
    if data.is_null() {
        return "data: null\n\n".to_string();
    }
    if data.get("done").and_then(Value::as_bool).unwrap_or(false) {
        return "data: [DONE]\n\n".to_string();
    }

    // OpenAI Responses envelope: { event, data }
    if let (Some(event), Some(payload)) = (data.get("event"), data.get("data"))
        && !event.is_null()
        && !payload.is_null()
    {
        let cleaned = clean_usage_payload(payload);
        return format!(
            "event: {}\ndata: {}\n\n",
            frame_value(event),
            frame_value(&cleaned)
        );
    }

    let cleaned = clean_usage_payload(data);

    if client_format == "claude"
        && let Some(event_type) = cleaned.get("type")
        && !event_type.is_null()
    {
        return format!(
            "event: {}\ndata: {}\n\n",
            frame_value(event_type),
            frame_value(&cleaned)
        );
    }

    format!("data: {}\n\n", frame_value(&cleaned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_requires_the_data_prefix() {
        assert_eq!(
            parse_sse_line("data: {\"a\":1}", None),
            Some(json!({ "a": 1 }))
        );
        assert_eq!(
            parse_sse_line("data: [DONE]", None),
            Some(json!({ "done": true }))
        );
        assert_eq!(parse_sse_line("event: message_start", None), None);
        assert_eq!(parse_sse_line("", None), None);
        assert_eq!(parse_sse_line("data: not json", None), None);
    }

    #[test]
    fn null_and_done_frames_match_the_js() {
        assert_eq!(format_sse(&Value::Null, "openai"), "data: null\n\n");
        assert_eq!(
            format_sse(&json!({ "done": true }), "openai"),
            "data: [DONE]\n\n"
        );
    }

    #[test]
    fn claude_frames_carry_the_event_name() {
        assert_eq!(
            format_sse(&json!({ "type": "content_block_delta" }), "claude"),
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\"}\n\n"
        );
        assert_eq!(
            format_sse(&json!({ "type": "content_block_delta" }), "openai"),
            "data: {\"type\":\"content_block_delta\"}\n\n"
        );
    }

    #[test]
    fn responses_envelopes_are_split() {
        assert_eq!(
            format_sse(
                &json!({ "event": "response.output_text.delta", "data": { "delta": "hi" } }),
                "openai"
            ),
            "event: response.output_text.delta\ndata: {\"delta\":\"hi\"}\n\n"
        );
    }

    #[test]
    fn usage_cleanup_drops_null_and_perf_metrics() {
        assert!(
            clean_usage_payload(&json!({ "usage": null }))
                .get("usage")
                .is_none()
        );
        assert_eq!(
            clean_usage_payload(&json!({ "usage": { "total_tokens": 5, "perf_metrics": null } }))
                ["usage"],
            json!({ "total_tokens": 5 })
        );
        assert_eq!(
            clean_usage_payload(&json!({ "response": { "usage": { "perf_metrics": null, "n": 1 } } }))
                ["response"]["usage"],
            json!({ "n": 1 })
        );
    }
}
