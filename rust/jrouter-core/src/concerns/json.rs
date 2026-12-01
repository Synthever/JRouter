use serde_json::Value;

pub(crate) fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && f.is_finite()),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

pub(crate) fn js_finite_number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::Null => Some(0.0),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Some(0.0)
            } else {
                trimmed.parse::<f64>().ok().filter(|f| f.is_finite())
            }
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                Some(0.0)
            } else if arr.len() == 1 {
                js_finite_number(&arr[0])
            } else {
                None
            }
        }
        Value::Object(_) => None,
    }
}

/// Port of `safeParseJSON` (`open-sse/translator/concerns/json.js`).
/// Non-string values are returned as-is; invalid JSON strings return `fallback`.
pub fn safe_parse_json(input: &Value, fallback: Value) -> Value {
    match input {
        Value::String(s) => safe_parse_json_str(s, fallback),
        other => other.clone(),
    }
}

/// Parse a JSON string, returning `fallback` on parse failure.
pub fn safe_parse_json_str(input: &str, fallback: Value) -> Value {
    match serde_json::from_str::<Value>(input) {
        Ok(v) => v,
        Err(_) => fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn safe_parse_json_handles_strings_objects_and_invalid_json() {
        assert_eq!(
            safe_parse_json(&json!(r#"{"a":1}"#), json!({})),
            json!({ "a": 1 })
        );
        assert_eq!(safe_parse_json(&json!("not json"), json!({})), json!({}));
        assert_eq!(
            safe_parse_json(&json!({ "already": "object" }), json!({})),
            json!({ "already": "object" })
        );
        assert_eq!(safe_parse_json(&Value::Null, json!({})), Value::Null);
    }
}
