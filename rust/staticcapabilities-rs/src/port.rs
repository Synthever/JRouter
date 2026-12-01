//! Coarse-grained Rust port of `open-sse/providers/staticCapabilities.js`.
//!
//! Pre-compiles the entire `PATTERN_CAPABILITIES` (~100 globs) and
//! `PATTERN_THINKING` (~30 globs) tables into `RegexSet`s inside a single
//! `OnceLock`, and pre-merges every capability entry with `DEFAULT_CAPABILITIES`
//! so each lookup executes in a single pass with zero per-pattern N-API crossings.

#![forbid(unsafe_code)]

use regex::{Regex, RegexSet};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

static DATA_JSON: &str = include_str!("data.json");

#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
struct RawData {
    default_capabilities: Map<String, Value>,
    model_capabilities: HashMap<String, Map<String, Value>>,
    provider_capabilities: HashMap<String, HashMap<String, Map<String, Value>>>,
    pattern_capabilities: Vec<RawPatternCap>,
    commandcode_text_only: Vec<String>,
    pattern_thinking: Vec<RawPatternThinking>,
}

#[derive(Deserialize)]
struct RawPatternCap {
    caps: Map<String, Value>,
    pattern: String,
}

#[derive(Deserialize)]
struct RawPatternThinking {
    levels: Vec<Value>,
    pattern: String,
    provider: Option<String>,
}

struct ThinkingEntry {
    levels: Value,
    provider: Option<String>,
}

struct Tables {
    default_caps: Value,
    commandcode_fallback: Value,
    model_caps: HashMap<String, Value>,
    provider_caps: HashMap<String, HashMap<String, Value>>,
    pattern_caps: Vec<Value>,
    pattern_caps_set: RegexSet,
    commandcode_text_only: HashSet<String>,
    commandcode_text_only_bases: HashSet<String>,
    thinking_entries: Vec<ThinkingEntry>,
    thinking_set: RegexSet,
    not_vision_re: Regex,
    vision_name_re: Regex,
}

static TABLES: OnceLock<Tables> = OnceLock::new();

fn glob_to_regex(pattern: &str) -> String {
    let any = "[^\\n\\r\\u{2028}\\u{2029}]*";
    let body: Vec<String> = pattern.split('*').map(regex::escape).collect();
    format!("(?i)\\A{}\\z", body.join(any))
}

fn merge_caps(default_map: &Map<String, Value>, delta: &Map<String, Value>) -> Value {
    let mut merged = default_map.clone();
    for (k, v) in delta {
        merged.insert(k.clone(), v.clone());
    }
    Value::Object(merged)
}

fn build_tables() -> Tables {
    let raw: RawData = serde_json::from_str(DATA_JSON).unwrap_or(RawData {
        default_capabilities: Map::new(),
        model_capabilities: HashMap::new(),
        provider_capabilities: HashMap::new(),
        pattern_capabilities: Vec::new(),
        commandcode_text_only: Vec::new(),
        pattern_thinking: Vec::new(),
    });

    let default_caps = Value::Object(raw.default_capabilities.clone());

    let mut cmc_fb = Map::new();
    cmc_fb.insert("reasoning".to_string(), Value::Bool(true));
    cmc_fb.insert(
        "thinkingFormat".to_string(),
        Value::String("commandcode".to_string()),
    );
    cmc_fb.insert("thinkingEffortSupported".to_string(), Value::Bool(true));
    cmc_fb.insert("vision".to_string(), Value::Bool(true));
    cmc_fb.insert("contextWindow".to_string(), Value::from(1_000_000));
    cmc_fb.insert("maxOutput".to_string(), Value::from(384_000));
    let commandcode_fallback = merge_caps(&raw.default_capabilities, &cmc_fb);

    let model_caps = raw
        .model_capabilities
        .into_iter()
        .map(|(k, v)| (k, merge_caps(&raw.default_capabilities, &v)))
        .collect();

    let provider_caps = raw
        .provider_capabilities
        .into_iter()
        .map(|(prov, models)| {
            let mapped = models
                .into_iter()
                .map(|(m, v)| (m, merge_caps(&raw.default_capabilities, &v)))
                .collect();
            (prov, mapped)
        })
        .collect();

    let cap_regexes: Vec<String> = raw
        .pattern_capabilities
        .iter()
        .map(|entry| glob_to_regex(&entry.pattern))
        .collect();
    let pattern_caps: Vec<Value> = raw
        .pattern_capabilities
        .into_iter()
        .map(|entry| merge_caps(&raw.default_capabilities, &entry.caps))
        .collect();
    let pattern_caps_set = RegexSet::new(&cap_regexes).unwrap_or_else(|_| RegexSet::empty());

    let mut commandcode_text_only = HashSet::new();
    let mut commandcode_text_only_bases = HashSet::new();
    for id in raw.commandcode_text_only {
        let lower = id.to_lowercase();
        let base = lower
            .rsplit_once('/')
            .map(|(_, b)| b.to_string())
            .unwrap_or_else(|| lower.clone());
        commandcode_text_only_bases.insert(base);
        commandcode_text_only.insert(lower);
    }

    let think_regexes: Vec<String> = raw
        .pattern_thinking
        .iter()
        .map(|entry| glob_to_regex(&entry.pattern))
        .collect();
    let thinking_entries = raw
        .pattern_thinking
        .into_iter()
        .map(|entry| ThinkingEntry {
            levels: Value::Array(entry.levels),
            provider: entry.provider,
        })
        .collect();
    let thinking_set = RegexSet::new(&think_regexes).unwrap_or_else(|_| RegexSet::empty());

    let sep = "[-_/:.]";
    let not_vision_src = [
        format!("(^|{sep})(image|img)({sep}|$)"),
        "stable-image".to_string(),
        "gen[0-9]_image".to_string(),
        "nanobanana".to_string(),
        "imagine".to_string(),
        "t2v".to_string(),
        "i2v".to_string(),
        "flux".to_string(),
        "dall".to_string(),
        "sdxl".to_string(),
        "diffusion".to_string(),
        "embed".to_string(),
        "rerank".to_string(),
        "guard".to_string(),
        "moderation".to_string(),
        "tts".to_string(),
        "stt".to_string(),
        "whisper".to_string(),
        "voice".to_string(),
        "speech".to_string(),
        "audio".to_string(),
    ]
    .join("|");
    let not_vision_re = Regex::new(&format!("(?i){not_vision_src}"))
        .unwrap_or_else(|_| Regex::new("a^").expect("valid"));

    let vision_name_src = [
        format!("(^|{sep})(vision|vl|vlm|multimodal|omni|visual)({sep}|$)"),
        format!("[0-9]\\.[0-9]+v({sep}|$)"),
        format!("(^|{sep})glm-[0-9]+v({sep}|$)"),
        "(^|[-_/:.])(llava|pixtral|internvl|cogvlm|minicpm-v|moondream|idefics|fuyu)".to_string(),
    ]
    .join("|");
    let vision_name_re = Regex::new(&format!("(?i){vision_name_src}"))
        .unwrap_or_else(|_| Regex::new("a^").expect("valid"));

    Tables {
        default_caps,
        commandcode_fallback,
        model_caps,
        provider_caps,
        pattern_caps,
        pattern_caps_set,
        commandcode_text_only,
        commandcode_text_only_bases,
        thinking_entries,
        thinking_set,
        not_vision_re,
        vision_name_re,
    }
}

fn tables() -> &'static Tables {
    TABLES.get_or_init(build_tables)
}

fn is_undefined_marker(v: &Value) -> bool {
    matches!(v, Value::Object(o) if o.len() == 1 && o.get("$undefined") == Some(&Value::Bool(true)))
}

fn marker_float(v: &Value) -> Option<f64> {
    let Value::Object(o) = v else {
        return None;
    };
    if o.len() != 1 {
        return None;
    }
    match o.get("$float").and_then(Value::as_str) {
        Some("NaN") => Some(f64::NAN),
        Some("Infinity") => Some(f64::INFINITY),
        Some("-Infinity") => Some(f64::NEG_INFINITY),
        Some("-0") => Some(-0.0),
        _ => None,
    }
}

fn is_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) => true,
        Value::Object(_) => {
            if is_undefined_marker(v) {
                return false;
            }
            if let Some(f) = marker_float(v) {
                return f != 0.0 && !f.is_nan();
            }
            true
        }
    }
}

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

fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        Value::Number(n) => js_number(n),
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other if is_undefined_marker(other) => String::new(),
                other => js_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => {
            if is_undefined_marker(v) {
                return "undefined".to_string();
            }
            if let Some(f) = marker_float(v) {
                if f.is_nan() {
                    return "NaN".to_string();
                }
                if f == 0.0 {
                    return "0".to_string();
                }
                return if f > 0.0 {
                    "Infinity".to_string()
                } else {
                    "-Infinity".to_string()
                };
            }
            "[object Object]".to_string()
        }
    }
}

fn wrap_result(caps: Value, is_provider_override: bool) -> Value {
    let mut out = Map::new();
    out.insert("caps".to_string(), caps);
    out.insert(
        "isProviderOverride".to_string(),
        Value::Bool(is_provider_override),
    );
    Value::Object(out)
}

fn is_commandcode_text_only(t: &Tables, model_str: &str) -> bool {
    let key = model_str.to_lowercase();
    if t.commandcode_text_only.contains(&key) {
        return true;
    }
    for base in &t.commandcode_text_only_bases {
        if key == *base || key.ends_with(&format!("/{base}")) {
            return true;
        }
    }
    false
}

fn looks_like_vision_model(t: &Tables, model_str: &str) -> bool {
    if model_str.is_empty() {
        return false;
    }
    let id = model_str.to_lowercase();
    if t.not_vision_re.is_match(&id) {
        return false;
    }
    t.vision_name_re.is_match(&id)
}

/// Port of `resolveStaticCapabilities` (`open-sse/providers/staticCapabilities.js:26`).
pub fn resolve_static_capabilities(provider: Value, model: Value) -> Result<Value, String> {
    let t = tables();

    if !is_truthy(&model) {
        return Ok(wrap_result(t.default_caps.clone(), true));
    }

    let (model_key, base_key) = match &model {
        Value::String(s) => {
            let base = s.rsplit_once('/').map(|(_, b)| b).unwrap_or(s.as_str());
            (s.clone(), base.to_string())
        }
        Value::Array(items) => {
            let has_slash_elem = items.iter().any(|x| x.as_str() == Some("/"));
            if has_slash_elem {
                return Err("TypeError: model.split is not a function".to_string());
            }
            let s = js_string(&model);
            (s.clone(), s)
        }
        _ => return Err("TypeError: model.includes is not a function".to_string()),
    };

    let prov_truthy = is_truthy(&provider);
    let prov_key = if prov_truthy {
        Some(js_string(&provider))
    } else {
        None
    };

    if matches!(prov_key.as_deref(), Some("commandcode" | "cmc")) {
        if let Some(cmc_caps) = t.provider_caps.get("commandcode")
            && let Some(caps) = cmc_caps.get(&model_key).or_else(|| cmc_caps.get(&base_key))
        {
            return Ok(wrap_result(caps.clone(), true));
        }
        let mut caps = t.commandcode_fallback.clone();
        if let Value::Object(ref mut m) = caps {
            m.insert(
                "vision".to_string(),
                Value::Bool(!is_commandcode_text_only(t, &model_key)),
            );
        }
        return Ok(wrap_result(caps, true));
    }

    if let Some(ref p) = prov_key
        && let Some(prov_map) = t.provider_caps.get(p.as_str())
        && let Some(caps) = prov_map.get(&model_key).or_else(|| prov_map.get(&base_key))
    {
        return Ok(wrap_result(caps.clone(), true));
    }

    let matched = if let Some(caps) = t.model_caps.get(&base_key) {
        caps.clone()
    } else if let Some(caps) = t.model_caps.get(&model_key) {
        caps.clone()
    } else {
        let m_base = t.pattern_caps_set.matches(&base_key);
        let m_full = t.pattern_caps_set.matches(&model_key);
        let idx_base = m_base.iter().next();
        let idx_full = m_full.iter().next();
        let winner = match (idx_base, idx_full) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        match winner.and_then(|i| t.pattern_caps.get(i)) {
            Some(caps) => caps.clone(),
            None => t.default_caps.clone(),
        }
    };

    let mut caps = matched;
    if let Value::Object(ref mut m) = caps
        && m.get("vision").and_then(Value::as_bool) != Some(true)
        && looks_like_vision_model(t, &model_key)
    {
        m.insert("vision".to_string(), Value::Bool(true));
    }
    Ok(wrap_result(caps, false))
}

/// Port of `matchThinkingPattern` (`open-sse/providers/staticCapabilities.js:84`).
pub fn match_thinking_pattern(provider: Value, model: Value) -> Result<Value, String> {
    let t = tables();
    let model_str = js_string(&model);
    let prov_str = match &provider {
        Value::String(s) => Some(s.as_str()),
        _ => None,
    };
    let prov_falsy = !is_truthy(&provider);

    for idx in t.thinking_set.matches(&model_str) {
        if let Some(entry) = t.thinking_entries.get(idx) {
            let matches_provider = match &entry.provider {
                None => true,
                Some(req) => !prov_falsy && prov_str == Some(req.as_str()),
            };
            if matches_provider {
                return Ok(entry.levels.clone());
            }
        }
    }

    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_exact_and_pattern_capabilities() {
        let res =
            resolve_static_capabilities(json!("kiro"), json!("anthropic/claude-opus-5")).unwrap();
        assert_eq!(res["isProviderOverride"], json!(false));
        assert_eq!(res["caps"]["contextWindow"], json!(1_000_000));
        assert_eq!(res["caps"]["thinkingFormat"], json!("claude-adaptive"));

        let cmc =
            resolve_static_capabilities(json!("commandcode"), json!("deepseek/deepseek-v4-pro"))
                .unwrap();
        assert_eq!(cmc["isProviderOverride"], json!(true));
        assert_eq!(cmc["caps"]["vision"], json!(false));
    }

    #[test]
    fn resolves_vision_heuristic_and_thinking_patterns() {
        let v = resolve_static_capabilities(json!(null), json!("custom-vision-v1")).unwrap();
        assert_eq!(v["caps"]["vision"], json!(true));

        let g4 = match_thinking_pattern(json!("gemini"), json!("gemini-4-hydrogen")).unwrap();
        assert_eq!(g4, json!(["low", "medium", "high", "xhigh"]));

        let cb = match_thinking_pattern(json!("codebuddy-cn"), json!("glm-5.2")).unwrap();
        assert_eq!(cb, json!(["high", "xhigh"]));
    }

    #[test]
    fn matches_js_error_on_non_string_model() {
        let err = resolve_static_capabilities(json!(null), json!(true)).unwrap_err();
        assert_eq!(err, "TypeError: model.includes is not a function");
    }
}
