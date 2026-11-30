//! The Rust port of `open-sse/providers/pricing.js`.
//!
//! `matchPattern(pattern, model)` turns a glob (`*` = any run of characters, every
//! other character literal) into an anchored, case-insensitive test. The original
//! rebuilds a `RegExp` on every call, which is why it dominates the profile; the
//! port keeps the same semantics and caches the compiled form per pattern.

#![forbid(unsafe_code)]

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Port of `matchPattern` (`open-sse/providers/pricing.js:409`).
pub fn match_pattern(pattern: Value, model: Value) -> Result<Value, String> {
    let segments = split_pattern(pattern)?;
    let model = js_string(&model);
    Ok(Value::Bool(compiled(&segments).is_match(&model)))
}

/// `pattern.split("*")`, including the TypeError the original raises for a
/// non-string pattern (it calls `.split` on the value as given).
fn split_pattern(pattern: Value) -> Result<Vec<String>, String> {
    match pattern {
        Value::String(s) => Ok(s.split('*').map(str::to_string).collect()),
        Value::Null => {
            Err("TypeError: Cannot read properties of null (reading 'split')".to_string())
        }
        Value::Object(ref o) if is_undefined(o) => {
            Err("TypeError: Cannot read properties of undefined (reading 'split')".to_string())
        }
        _ => Err("TypeError: pattern.split is not a function".to_string()),
    }
}

fn is_undefined(o: &serde_json::Map<String, Value>) -> bool {
    o.len() == 1 && o.get("$undefined") == Some(&Value::Bool(true))
}

static CACHE: OnceLock<Mutex<HashMap<String, Arc<regex::Regex>>>> = OnceLock::new();

/// The regex the original builds for these segments:
/// `"^" + segments.map(escape).join(".*") + "$"` with the `i` flag.
///
/// Rendered in Rust's syntax instead: `\A`/`\z` for the JS anchors (no `m`
/// flag, so they are the whole input) and `[^\n\r\u2028\u2029]*` for `.*`, since
/// JS `.` stops at every line terminator, not just at `\n`.
fn compiled(segments: &[String]) -> Arc<regex::Regex> {
    let key = segments.join("\u{0}");
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(re) = cache.get(&key) {
        return re.clone();
    }
    let any = "[^\\n\\r\\u{2028}\\u{2029}]*";
    let body: Vec<String> = segments.iter().map(|s| regex::escape(s)).collect();
    let source = format!("(?i)\\A{}\\z", body.join(any));
    // Escaped segments cannot produce an invalid pattern; the fallback matches
    // nothing if the engine ever disagrees.
    let re = Arc::new(
        regex::Regex::new(&source)
            .unwrap_or_else(|_| regex::Regex::new("\\A\\z[a\\s\\S]*").expect("literal pattern")),
    );
    // Patterns come from a small static table; the cap only guards a caller
    // that feeds generated strings forever.
    if cache.len() >= 256 {
        cache.clear();
    }
    cache.insert(key, re.clone());
    re
}

/// JS `String(value)`, which is how the regex `.test()` call coerces `model`.
fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        Value::Number(n) => js_number(n),
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                Value::Object(o) if is_undefined(o) => String::new(),
                other => js_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(o) if is_undefined(o) => "undefined".to_string(),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

/// `Number.prototype.toString()`: plain digits up to 1e21 and down to 1e-6,
/// the shortest round-trip exponential form outside that window.
fn js_number(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    let f = n.as_f64().unwrap_or(0.0);
    if !f.is_finite() {
        return if f.is_nan() {
            "NaN".to_string()
        } else if f > 0.0 {
            "Infinity".to_string()
        } else {
            "-Infinity".to_string()
        };
    }
    if f == 0.0 {
        return "0".to_string();
    }
    let magnitude = f.abs();
    if magnitude >= 1e21 || magnitude < 1e-6 {
        let rendered = format!("{f:e}");
        // Rust writes `1e21`/`1e-7`; JS writes `1e+21`/`1e-7`.
        return match rendered.split_once('e') {
            Some((mantissa, exponent)) if !exponent.starts_with('-') => {
                format!("{mantissa}e+{exponent}")
            }
            _ => rendered,
        };
    }
    if f.fract() == 0.0 {
        return format!("{f:.0}");
    }
    format!("{f}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn glob_matches_like_the_original() {
        assert_eq!(
            match_pattern(json!("*claude*"), json!("claude-opus-4.7")).unwrap(),
            json!(true)
        );
        assert_eq!(
            match_pattern(json!("*gpt-5*"), json!("gpt-5.1")).unwrap(),
            json!(true)
        );
        assert_eq!(match_pattern(json!("x"), json!("X")).unwrap(), json!(true));
        assert_eq!(match_pattern(json!("x"), json!("y")).unwrap(), json!(false));
        assert_eq!(match_pattern(json!("*"), json!("")).unwrap(), json!(true));
        assert_eq!(match_pattern(json!(""), json!("")).unwrap(), json!(true));
        assert_eq!(
            match_pattern(json!("a.b"), json!("aXb")).unwrap(),
            json!(false)
        );
    }

    #[test]
    fn coercions_match_the_original() {
        assert_eq!(match_pattern(json!("*"), json!({})).unwrap(), json!(true));
        assert_eq!(
            match_pattern(json!("*"), json!([1, 2])).unwrap(),
            json!(true)
        );
        assert_eq!(
            match_pattern(json!("null"), json!(null)).unwrap(),
            json!(true)
        );
    }

    #[test]
    fn errors_match_the_original() {
        assert_eq!(
            match_pattern(json!(0), json!("x")).unwrap_err(),
            "TypeError: pattern.split is not a function"
        );
        assert_eq!(
            match_pattern(json!(null), json!("x")).unwrap_err(),
            "TypeError: Cannot read properties of null (reading 'split')"
        );
    }
}
