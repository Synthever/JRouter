//! Thin N-API port adapter for `open-sse/translator/translatorHot.js`, delegating to
//! `jrouter_core`.

#![forbid(unsafe_code)]

use crate::js::is_undefined;
use jrouter_core::capabilities::RuntimeCapOverrides;
use jrouter_core::formats::gemini::clean_json_schema_for_antigravity;
use jrouter_core::thinking::{
    ThinkingConfig, apply_thinking_with_overrides, capture_thinking, extract_thinking,
    parse_suffix, strip_thinking_suffix,
};
use jrouter_core::translate::{
    TranslateHotInput, clear_translate_kiro_replay_cache, is_hot_pair,
    translate_request_hot as core_translate_request_hot,
};
use serde_json::{Value, json};

fn is_falsy(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::Number(n) => n.as_f64().is_none_or(|f| f == 0.0 || f.is_nan()),
        Value::String(s) => s.is_empty(),
        Value::Array(_) => false,
        Value::Object(_) => is_undefined(v),
    }
}

fn strip_undefined_markers(val: &mut Value) {
    match val {
        Value::Array(arr) => {
            for item in arr {
                strip_undefined_markers(item);
            }
        }
        Value::Object(_) if is_undefined(val) => {
            *val = Value::Null;
        }
        Value::Object(map) => {
            let undef_keys: Vec<String> = map
                .iter()
                .filter_map(|(k, v)| {
                    if is_undefined(v) {
                        Some(k.clone())
                    } else {
                        None
                    }
                })
                .collect();
            for k in undef_keys {
                map.remove(&k);
            }
            for v in map.values_mut() {
                strip_undefined_markers(v);
            }
        }
        _ => {}
    }
}

fn js_string_for_model(v: &Value) -> Result<String, String> {
    if is_falsy(v) {
        return Ok(String::new());
    }
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Array(items) => {
            if items.iter().any(|x| x.as_str() == Some("/")) {
                return Err("TypeError: model.split is not a function".to_string());
            }
            let joined: Vec<String> = items
                .iter()
                .map(|x| match x {
                    Value::Null => String::new(),
                    o if is_undefined(o) => String::new(),
                    Value::String(s) => s.clone(),
                    Value::Bool(b) => b.to_string(),
                    Value::Number(n) => n.to_string(),
                    Value::Array(_) => String::new(),
                    Value::Object(_) => "[object Object]".to_string(),
                })
                .collect();
            Ok(joined.join(","))
        }
        _ => Err("TypeError: model.includes is not a function".to_string()),
    }
}

/// Port of `stripThinkingSuffixHot` (`open-sse/translator/translatorHot.js`).
pub fn strip_thinking_suffix_hot(model: Value) -> Result<Value, String> {
    let Value::String(s) = model else {
        return Ok(model);
    };
    Ok(Value::String(strip_thinking_suffix(&s)))
}

/// Port of `parseSuffixHot` (`open-sse/translator/translatorHot.js`).
pub fn parse_suffix_hot(model: Value) -> Result<Value, String> {
    let Value::String(s) = model else {
        return Ok(json!({ "cleanModel": model, "override": Value::Null }));
    };
    serde_json::to_value(parse_suffix(&s)).map_err(|e| e.to_string())
}

/// Port of `extractThinkingHot` (`open-sse/translator/translatorHot.js`).
pub fn extract_thinking_hot(body: Value) -> Result<Value, String> {
    match extract_thinking(&body) {
        Some(cfg) => serde_json::to_value(cfg).map_err(|e| e.to_string()),
        None => Ok(Value::Null),
    }
}

/// Port of `captureThinkingHot` (`open-sse/translator/translatorHot.js`).
pub fn capture_thinking_hot(body: Value) -> Result<Value, String> {
    match capture_thinking(&body) {
        Some(cfg) => serde_json::to_value(cfg).map_err(|e| e.to_string()),
        None => Ok(Value::Null),
    }
}

/// Port of `applyThinkingHot` (`open-sse/translator/translatorHot.js`).
pub fn apply_thinking_hot(
    target_format: Value,
    model: Value,
    mut body: Value,
    provider: Option<Value>,
    intent: Option<Value>,
    runtime_caps: Option<Value>,
) -> Result<Value, String> {
    if is_undefined(&body) || (!body.is_object() && !body.is_array()) {
        return Ok(body);
    }

    let model_str = js_string_for_model(&model)?;
    if !body.is_object() {
        return Ok(body);
    }

    let tf_str = match &target_format {
        Value::String(s) => s.as_str(),
        _ => "",
    };
    let prov_str = provider.as_ref().and_then(Value::as_str);

    let intent_cfg: Option<ThinkingConfig> = intent
        .filter(|v| v.is_object() && !is_undefined(v))
        .and_then(|mut v| {
            strip_undefined_markers(&mut v);
            serde_json::from_value(v).ok()
        });

    let caps_ov: Option<RuntimeCapOverrides> = runtime_caps
        .filter(|v| v.is_object() && !is_undefined(v))
        .and_then(|mut v| {
            strip_undefined_markers(&mut v);
            serde_json::from_value(v).ok()
        });

    strip_undefined_markers(&mut body);

    apply_thinking_with_overrides(
        tf_str,
        &model_str,
        &mut body,
        prov_str,
        intent_cfg.as_ref(),
        caps_ov.as_ref(),
        None,
    );
    Ok(body)
}

/// Port of `cleanJSONSchemaForAntigravityHot` (`open-sse/translator/translatorHot.js`).
pub fn clean_json_schema_for_antigravity_hot(mut schema: Value) -> Result<Value, String> {
    if is_undefined(&schema) || !schema.is_object() {
        return Ok(schema);
    }
    strip_undefined_markers(&mut schema);
    clean_json_schema_for_antigravity(&mut schema);
    Ok(schema)
}

/// Port of `clearKiroReplayCacheHot` (`open-sse/translator/translatorHot.js`).
pub fn clear_kiro_replay_cache_hot() -> Result<Value, String> {
    clear_translate_kiro_replay_cache();
    Ok(Value::Bool(true))
}

/// Port of `translateRequestHot` (`open-sse/translator/translatorHot.js`).
pub fn translate_request_hot(mut input: Value) -> Result<Value, String> {
    if is_undefined(&input) || !input.is_object() {
        return Ok(Value::Null);
    }
    let src = input
        .get("sourceFormat")
        .and_then(Value::as_str)
        .unwrap_or("");
    let tgt = input
        .get("targetFormat")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !is_hot_pair(src, tgt) {
        return Ok(Value::Null);
    }

    strip_undefined_markers(&mut input);
    let parsed: TranslateHotInput =
        serde_json::from_value(input).map_err(|e| format!("TypeError: {e}"))?;

    match core_translate_request_hot(parsed) {
        Some(out) => serde_json::to_value(out).map_err(|e| e.to_string()),
        None => Ok(Value::Null),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn thinking_and_schema_entrypoints_work() {
        assert_eq!(
            strip_thinking_suffix_hot(json!("claude-opus-4.7(high)")).ok(),
            Some(json!("claude-opus-4.7"))
        );
        assert_eq!(strip_thinking_suffix_hot(json!(42)).ok(), Some(json!(42)));

        let parsed = parse_suffix_hot(json!("gpt-5(8192)")).ok();
        assert_eq!(
            parsed,
            Some(json!({
                "cleanModel": "gpt-5",
                "override": { "mode": "budget", "budget": 8192 }
            }))
        );

        let extracted = extract_thinking_hot(json!({ "reasoning_effort": "high" })).ok();
        assert_eq!(extracted, Some(json!({ "mode": "level", "level": "high" })));

        let captured =
            capture_thinking_hot(json!({ "reasoning": { "effort": "high", "summary": "auto" } }))
                .ok();
        assert_eq!(
            captured,
            Some(json!({ "mode": "level", "level": "high", "display": "summarized" }))
        );

        let applied = apply_thinking_hot(
            json!("claude"),
            json!("claude-opus-4.7"),
            json!({ "reasoning_effort": "high" }),
            Some(json!("claude")),
            None,
            None,
        )
        .ok();
        assert_eq!(
            applied,
            Some(json!({
                "thinking": { "type": "adaptive" },
                "output_config": { "effort": "high" }
            }))
        );

        let cleaned = clean_json_schema_for_antigravity_hot(json!({})).ok();
        assert_eq!(
            cleaned.as_ref().and_then(|v| v.get("required")),
            Some(&json!(["reason"]))
        );
    }

    #[test]
    fn translate_and_kiro_replay_cache_clear_work() {
        let cleared = clear_kiro_replay_cache_hot().ok();
        assert_eq!(cleared, Some(json!(true)));

        let non_hot = translate_request_hot(json!({
            "sourceFormat": "gemini",
            "targetFormat": "claude",
            "model": "claude-sonnet-4.5",
            "body": { "contents": [] }
        }))
        .ok();
        assert_eq!(non_hot, Some(Value::Null));

        let out = translate_request_hot(json!({
            "sourceFormat": "openai",
            "targetFormat": "claude",
            "model": "claude-opus-4-6",
            "provider": "anthropic",
            "body": {
                "messages": [{ "role": "user", "content": "hello" }],
                "reasoning_effort": "high"
            }
        }))
        .ok();
        let body = out.as_ref().and_then(|v| v.get("body"));
        assert_eq!(
            body.and_then(|b| b.get("output_config")),
            Some(&json!({ "effort": "high" }))
        );
    }

    #[test]
    fn undefined_markers_are_stripped_from_apply_thinking_and_schema_inputs() {
        let applied = apply_thinking_hot(
            json!("gemini"),
            json!("gemini-2.5-pro"),
            json!({
                "request": { "$undefined": true },
                "reasoning_effort": "high"
            }),
            Some(json!("gemini")),
            None,
            None,
        )
        .expect("apply_thinking_hot");
        assert!(applied.get("request").is_none());
        assert_eq!(
            applied["generationConfig"]["thinkingConfig"]["thinkingBudget"],
            json!(24576)
        );

        let cleaned = clean_json_schema_for_antigravity_hot(json!({
            "type": "object",
            "anyOf": { "$undefined": true },
            "properties": {
                "a": { "type": "string", "minLength": { "$undefined": true } }
            },
            "required": ["a"]
        }))
        .expect("clean_json_schema_for_antigravity_hot");
        assert!(cleaned.get("anyOf").is_none());
        assert_eq!(cleaned["properties"]["a"]["type"], json!("string"));
    }
}
