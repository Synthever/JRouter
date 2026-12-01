use crate::capabilities::{
    RuntimeCapOverrides, get_provider_thinking_format, get_thinking_levels,
    resolve_capabilities_with_overrides,
};
use crate::concerns::json::{js_finite_number, js_truthy};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::OnceLock;

pub const EFFORT_LEVELS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ThinkingConfig {
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

impl ThinkingConfig {
    pub fn none() -> Self {
        Self {
            mode: "none".to_string(),
            ..Default::default()
        }
    }

    pub fn auto() -> Self {
        Self {
            mode: "auto".to_string(),
            ..Default::default()
        }
    }

    pub fn level(level: impl Into<String>) -> Self {
        Self {
            mode: "level".to_string(),
            level: Some(level.into()),
            ..Default::default()
        }
    }

    pub fn budget(budget: i64) -> Self {
        Self {
            mode: "budget".to_string(),
            budget: Some(budget),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedSuffix {
    pub clean_model: String,
    #[serde(rename = "override")]
    pub override_cfg: Option<ThinkingConfig>,
}

static SUFFIX_CAPTURE_RE: OnceLock<Option<Regex>> = OnceLock::new();

fn suffix_capture_re() -> Option<&'static Regex> {
    SUFFIX_CAPTURE_RE
        .get_or_init(|| Regex::new(r"\A(.*)\(([^()]+)\)\s*\z").ok())
        .as_ref()
}

pub fn effort_to_budget(effort: &str) -> Option<i64> {
    if effort.is_empty() {
        return None;
    }
    match effort.to_lowercase().as_str() {
        "none" => Some(0),
        "minimal" => Some(512),
        "low" => Some(1024),
        "medium" => Some(8192),
        "high" => Some(24576),
        "xhigh" => Some(32768),
        "max" => Some(128000),
        _ => None,
    }
}

pub fn effort_to_thinking_level(effort: &str) -> String {
    let e = effort.trim().to_lowercase();
    if e == "none" || e == "off" {
        return "minimal".to_string();
    }
    if e == "xhigh" || e == "max" {
        return "high".to_string();
    }
    e
}

pub fn budget_to_level(budget: i64) -> Option<&'static str> {
    if budget <= 0 {
        return None;
    }
    if budget <= 768 {
        return Some("minimal");
    }
    if budget <= 4096 {
        return Some("low");
    }
    if budget <= 16384 {
        return Some("medium");
    }
    if budget <= 28672 {
        return Some("high");
    }
    if budget <= 80384 {
        return Some("xhigh");
    }
    Some("max")
}

pub fn budget_to_effort(budget: i64) -> Option<&'static str> {
    if budget <= 0 {
        return None;
    }
    if budget <= 2048 {
        return Some("low");
    }
    if budget <= 16384 {
        return Some("medium");
    }
    Some("high")
}

/// Strip a trailing thinking suffix `"model(value)"` -> `"model"` (no-op when absent).
pub fn strip_thinking_suffix(model: &str) -> String {
    let Some(re) = suffix_capture_re() else {
        return model.to_string();
    };
    match re.captures(model).and_then(|c| c.get(1)) {
        Some(m) => m.as_str().trim().to_string(),
        None => model.to_string(),
    }
}

/// Parse model-name suffix `"model(value)"` -> `ParsedSuffix { clean_model, override_cfg }`.
pub fn parse_suffix(model: &str) -> ParsedSuffix {
    let Some(re) = suffix_capture_re() else {
        return ParsedSuffix {
            clean_model: model.to_string(),
            override_cfg: None,
        };
    };
    let Some(caps) = re.captures(model) else {
        return ParsedSuffix {
            clean_model: model.to_string(),
            override_cfg: None,
        };
    };
    let clean_model = caps
        .get(1)
        .map(|m| m.as_str().trim().to_string())
        .unwrap_or_else(|| model.to_string());
    let raw = caps
        .get(2)
        .map(|m| m.as_str().trim().to_lowercase())
        .unwrap_or_default();

    let override_cfg = if raw == "none" || raw == "off" {
        Some(ThinkingConfig::none())
    } else if raw == "auto" {
        Some(ThinkingConfig::auto())
    } else if raw == "ultra" {
        Some(ThinkingConfig::level(raw))
    } else if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        raw.parse::<i64>().ok().map(ThinkingConfig::budget)
    } else if effort_to_budget(&raw).is_some() {
        Some(ThinkingConfig::level(raw))
    } else {
        None
    };

    ParsedSuffix {
        clean_model,
        override_cfg,
    }
}

fn parse_effort_str(raw: &str) -> ThinkingConfig {
    let e = raw.to_lowercase();
    if e == "none" || e == "off" {
        ThinkingConfig::none()
    } else if e == "auto" {
        ThinkingConfig::auto()
    } else {
        ThinkingConfig::level(e)
    }
}

/// Extract unified thinking intent from a request body (`extractThinking`).
pub fn extract_thinking(body: &Value) -> Option<ThinkingConfig> {
    let body_obj = body.as_object()?;

    if let Some(oc) = body_obj
        .get("output_config")
        .and_then(|o| o.get("effort"))
        .and_then(Value::as_str)
        && !oc.is_empty()
    {
        return Some(parse_effort_str(oc));
    }

    let effort_val = match body_obj.get("reasoning_effort") {
        Some(v) if !v.is_null() => Some(v),
        _ => body_obj
            .get("reasoning")
            .and_then(Value::as_object)
            .and_then(|r| r.get("effort")),
    };
    if let Some(effort) = effort_val.and_then(Value::as_str)
        && !effort.is_empty()
    {
        return Some(parse_effort_str(effort));
    }

    if let Some(t) = body_obj.get("thinking").and_then(Value::as_object) {
        let t_type = t.get("type").and_then(Value::as_str);
        if t_type == Some("disabled") {
            return Some(ThinkingConfig::none());
        }
        if matches!(t_type, Some("adaptive" | "enabled")) {
            if let Some(budget) = t.get("budget_tokens").and_then(js_finite_number)
                && budget > 0.0
            {
                return Some(ThinkingConfig::budget(budget as i64));
            }
            return Some(ThinkingConfig::auto());
        }
    }

    let tc = [
        body_obj.get("thinkingConfig"),
        body_obj
            .get("generationConfig")
            .and_then(|g| g.get("thinkingConfig")),
        body_obj
            .get("request")
            .and_then(|r| r.get("generationConfig"))
            .and_then(|g| g.get("thinkingConfig")),
    ]
    .into_iter()
    .flatten()
    .find(|v| js_truthy(v));

    if let Some(tc_obj) = tc.and_then(Value::as_object) {
        if let Some(lvl) = tc_obj.get("thinkingLevel").and_then(Value::as_str) {
            return Some(ThinkingConfig::level(lvl.to_lowercase()));
        }
        if let Some(tb) = tc_obj.get("thinkingBudget").and_then(js_finite_number) {
            if tb == 0.0 {
                return Some(ThinkingConfig::none());
            }
            if tb < 0.0 {
                return Some(ThinkingConfig::auto());
            }
            return Some(ThinkingConfig::budget(tb as i64));
        }
    }

    if let Some(enable) = body_obj.get("enable_thinking").and_then(Value::as_bool) {
        if !enable {
            return Some(ThinkingConfig::none());
        }
        if let Some(tb) = body_obj.get("thinking_budget").and_then(js_finite_number)
            && tb > 0.0
        {
            return Some(ThinkingConfig::budget(tb as i64));
        }
        return Some(ThinkingConfig::auto());
    }

    None
}

fn openai_thinking_display(body: &Value) -> Option<String> {
    if let Some(reasoning) = body.get("reasoning")
        && (reasoning.is_object() || reasoning.is_array())
    {
        let summary = reasoning.get("summary").and_then(Value::as_str);
        return match summary {
            Some(s) if !s.is_empty() && s != "none" => Some("summarized".to_string()),
            _ => None,
        };
    }
    if body.get("reasoning_effort").is_some_and(Value::is_string) {
        return Some("summarized".to_string());
    }
    None
}

/// Capture thinking intent from a body before format translation strips it (`captureThinking`).
pub fn capture_thinking(body: &Value) -> Option<ThinkingConfig> {
    let mut cfg = extract_thinking(body)?;
    if cfg.mode == "none" {
        return Some(cfg);
    }
    if let Some(display) = openai_thinking_display(body) {
        cfg.display = Some(display);
    }
    Some(cfg)
}

fn is_native_only_format(fmt: &str) -> bool {
    matches!(
        fmt,
        "gemini-level" | "gemini-budget" | "claude-budget" | "claude-adaptive" | "kiro"
    )
}

fn format_to_native(target_format: &str) -> &'static str {
    match target_format {
        "openai" | "openai-responses" | "openai-response" | "codex" => "openai",
        "claude" => "claude-budget",
        "gemini" | "gemini-cli" | "vertex" | "antigravity" => "gemini-budget",
        "kiro" => "kiro",
        "commandcode" => "commandcode",
        _ => "openai",
    }
}

fn resolve_format(target_format: &str, provider: Option<&str>, caps: &Value) -> String {
    if target_format == "commandcode" {
        return "commandcode".to_string();
    }
    if let Some(provider_fmt) = get_provider_thinking_format(provider) {
        return provider_fmt.to_string();
    }
    let caps_fmt = caps.get("thinkingFormat").and_then(Value::as_str);
    if target_format == "antigravity" {
        if caps_fmt == Some("claude-adaptive") {
            return "gemini-level".to_string();
        }
        if caps_fmt == Some("claude-budget") {
            return "gemini-budget".to_string();
        }
    }
    let is_openai_wire = target_format == "openai" || target_format == "openai-responses";
    if let Some(cf) = caps_fmt
        && !(is_openai_wire && is_native_only_format(cf))
    {
        if provider == Some("muse") && target_format == "openai-responses" {
            return "openai-responses".to_string();
        }
        return cf.to_string();
    }
    format_to_native(target_format).to_string()
}

fn to_budget(cfg: &ThinkingConfig, range: Option<&Value>) -> Option<i64> {
    let mut budget = match cfg.mode.as_str() {
        "budget" => cfg.budget?,
        "level" => effort_to_budget(cfg.level.as_deref().unwrap_or(""))?,
        "auto" => return Some(-1),
        _ => return None,
    };
    if let Some(r) = range.and_then(Value::as_object) {
        if let Some(min_v) = r.get("min").and_then(js_finite_number)
            && (budget as f64) < min_v
        {
            budget = min_v as i64;
        }
        if let Some(max_v) = r.get("max").and_then(js_finite_number)
            && (budget as f64) > max_v
        {
            budget = max_v as i64;
        }
    }
    Some(budget)
}

fn to_level(cfg: &ThinkingConfig) -> Option<String> {
    match cfg.mode.as_str() {
        "level" => cfg.level.clone(),
        "budget" => {
            let b = cfg.budget.unwrap_or(0);
            Some(budget_to_level(b).unwrap_or("medium").to_string())
        }
        "auto" => Some("auto".to_string()),
        _ => None,
    }
}

fn normalize_openai_level(level: &str, supported_levels: Option<&[String]>) -> String {
    if level != "max" && level != "ultra" {
        return level.to_string();
    }
    if supported_levels.is_some_and(|lvls| lvls.iter().any(|l| l == level)) {
        return level.to_string();
    }
    if level == "ultra" && supported_levels.is_some_and(|lvls| lvls.iter().any(|l| l == "max")) {
        return "max".to_string();
    }
    "xhigh".to_string()
}

fn to_gemini_thinking_level(cfg: &ThinkingConfig, supported_levels: Option<&[String]>) -> String {
    let raw = if cfg.mode == "auto" {
        "high".to_string()
    } else {
        to_level(cfg)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "high".to_string())
            .to_lowercase()
    };
    let level = if raw == "ultra" {
        "max".to_string()
    } else {
        raw
    };
    if let Some(lvls) = supported_levels
        && !lvls.is_empty()
    {
        if lvls.iter().any(|l| l == &level) {
            return level;
        }
        if level == "max" && lvls.iter().any(|l| l == "xhigh") {
            return "xhigh".to_string();
        }
        if (level == "max" || level == "xhigh") && lvls.iter().any(|l| l == "high") {
            return "high".to_string();
        }
    }
    effort_to_thinking_level(&level)
}

fn to_kimi_reasoning_effort(cfg: &ThinkingConfig) -> Option<String> {
    let level = to_level(cfg)?;
    match level.as_str() {
        "auto" => Some("high".to_string()),
        "minimal" => Some("low".to_string()),
        "xhigh" => Some("max".to_string()),
        "low" | "medium" | "high" | "max" => Some(level),
        _ => None,
    }
}

fn gemini_level_output_floor(level: &str) -> i64 {
    match level {
        "minimal" => 4096,
        "low" => 8192,
        "medium" => 16384,
        _ => 65535,
    }
}

fn gemini_budget_output_floor(budget: i64) -> i64 {
    if budget == -1 {
        return 32768;
    }
    if budget <= 1024 {
        return 8192;
    }
    if budget <= 8192 {
        return 16384;
    }
    if budget <= 24576 {
        return 32768;
    }
    65535
}

fn ensure_gemini_generation_config(body: &mut Value) -> Option<&mut Map<String, Value>> {
    let body_obj = body.as_object_mut()?;
    if body_obj.get("request").is_some_and(Value::is_object) {
        let req_obj = body_obj.get_mut("request")?.as_object_mut()?;
        if !req_obj
            .get("generationConfig")
            .is_some_and(Value::is_object)
        {
            req_obj.insert("generationConfig".to_string(), Value::Object(Map::new()));
        }
        return req_obj
            .get_mut("generationConfig")
            .and_then(Value::as_object_mut);
    }
    if !body_obj
        .get("generationConfig")
        .is_some_and(Value::is_object)
    {
        body_obj.insert("generationConfig".to_string(), Value::Object(Map::new()));
    }
    body_obj
        .get_mut("generationConfig")
        .and_then(Value::as_object_mut)
}

fn set_gemini_thinking(body: &mut Value, tc: Value) {
    if let Some(gc) = ensure_gemini_generation_config(body) {
        gc.insert("thinkingConfig".to_string(), tc);
    }
}

fn ensure_gemini_output_floor(body: &mut Value, floor: i64, caps: &Value) {
    let cap = caps
        .get("maxOutput")
        .and_then(js_finite_number)
        .map(|n| n as i64)
        .unwrap_or(floor);
    let target = floor.min(cap);
    if let Some(gc) = ensure_gemini_generation_config(body) {
        let current = gc.get("maxOutputTokens").and_then(js_finite_number);
        if current.is_none_or(|c| c < (target as f64)) {
            gc.insert("maxOutputTokens".to_string(), Value::from(target));
        }
    }
}

fn strip_all(body: &mut Value) {
    let Some(obj) = body.as_object_mut() else {
        return;
    };
    obj.remove("thinking");
    obj.remove("reasoning_effort");
    obj.remove("reasoning");
    obj.remove("thinkingConfig");
    obj.remove("enable_thinking");
    obj.remove("thinking_budget");
    obj.remove("output_config");

    if let Some(gc) = obj
        .get_mut("generationConfig")
        .and_then(Value::as_object_mut)
    {
        gc.remove("thinkingConfig");
    }
    if let Some(req) = obj.get_mut("request").and_then(Value::as_object_mut)
        && let Some(gc) = req
            .get_mut("generationConfig")
            .and_then(Value::as_object_mut)
    {
        gc.remove("thinkingConfig");
    }
    if let Some(params) = obj.get_mut("params").and_then(Value::as_object_mut) {
        params.remove("reasoning_effort");
        params.remove("thinking");
    }
}

fn apply_format(
    fmt: &str,
    body: &mut Value,
    cfg: &ThinkingConfig,
    caps: &Value,
    supported_levels: Option<&[String]>,
    display: Option<&str>,
) {
    let none = cfg.mode == "none";
    let can_disable = caps.get("thinkingCanDisable").and_then(Value::as_bool) != Some(false);
    let eff = if none && !can_disable {
        ThinkingConfig::level("minimal")
    } else {
        cfg.clone()
    };
    let thinking_range = caps.get("thinkingRange");

    let Some(body_obj) = body.as_object_mut() else {
        return;
    };

    match fmt {
        "openai" => {
            if none && can_disable {
                body_obj.insert(
                    "reasoning_effort".to_string(),
                    Value::String("none".to_string()),
                );
                return;
            }
            if let Some(level) = to_level(&eff) {
                let norm = normalize_openai_level(&level, supported_levels);
                body_obj.insert("reasoning_effort".to_string(), Value::String(norm));
            }
        }
        "openai-responses" => {
            if none && can_disable {
                body_obj.remove("reasoning");
                return;
            }
            if let Some(level) = to_level(&eff) {
                let norm = normalize_openai_level(&level, supported_levels);
                let mut reasoning = match body_obj.get("reasoning").and_then(Value::as_object) {
                    Some(existing) => existing.clone(),
                    None => Map::new(),
                };
                reasoning.insert("effort".to_string(), Value::String(norm));
                if !reasoning.get("summary").is_some_and(js_truthy) {
                    reasoning.insert("summary".to_string(), Value::String("auto".to_string()));
                }
                body_obj.insert("reasoning".to_string(), Value::Object(reasoning));
            }
            body_obj.remove("reasoning_effort");
        }
        "claude-adaptive" => {
            if none && can_disable {
                let mut t = Map::new();
                t.insert("type".to_string(), Value::String("disabled".to_string()));
                body_obj.insert("thinking".to_string(), Value::Object(t));
                return;
            }
            if can_disable {
                let mut t = Map::new();
                t.insert("type".to_string(), Value::String("adaptive".to_string()));
                if let Some(d) = display {
                    t.insert("display".to_string(), Value::String(d.to_string()));
                }
                body_obj.insert("thinking".to_string(), Value::Object(t));
            } else {
                body_obj.remove("thinking");
            }
            if let Some(level) = to_level(&eff) {
                let has_xhigh =
                    supported_levels.is_some_and(|lvls| lvls.iter().any(|l| l == "xhigh"));
                let mapped = match level.as_str() {
                    "auto" => "high",
                    "minimal" => "low",
                    "xhigh" if !has_xhigh => "high",
                    other => other,
                };
                let mut oc = Map::new();
                oc.insert("effort".to_string(), Value::String(mapped.to_string()));
                body_obj.insert("output_config".to_string(), Value::Object(oc));
            }
        }
        "claude-budget" => {
            if none && can_disable {
                let mut t = Map::new();
                t.insert("type".to_string(), Value::String("disabled".to_string()));
                body_obj.insert("thinking".to_string(), Value::Object(t));
                return;
            }
            let budget = to_budget(&eff, thinking_range);
            let mut t = Map::new();
            t.insert("type".to_string(), Value::String("enabled".to_string()));
            if budget != Some(-1) {
                let bt = match budget {
                    Some(v) if v != 0 => v,
                    _ => 8192,
                };
                t.insert("budget_tokens".to_string(), Value::from(bt));
            }
            if let Some(d) = display {
                t.insert("display".to_string(), Value::String(d.to_string()));
            }
            body_obj.insert("thinking".to_string(), Value::Object(t));
        }
        "gemini-level" => {
            let mut level = if none {
                "minimal".to_string()
            } else {
                to_gemini_thinking_level(&eff, supported_levels)
            };
            if let Some(lvls) = supported_levels
                && !lvls.is_empty()
                && let Some(lowest) = lvls.iter().find(|l| l.as_str() != "none")
                && !lvls.iter().any(|l| l == &level)
            {
                level = lowest.clone();
            }
            let mut tc = Map::new();
            tc.insert("thinkingLevel".to_string(), Value::String(level.clone()));
            tc.insert(
                "includeThoughts".to_string(),
                Value::Bool(level != "minimal"),
            );
            set_gemini_thinking(body, Value::Object(tc));
            let floor = gemini_level_output_floor(&level);
            ensure_gemini_output_floor(body, floor, caps);
        }
        "gemini-budget" => {
            if none && can_disable {
                let mut tc = Map::new();
                tc.insert("thinkingBudget".to_string(), Value::from(0));
                tc.insert("includeThoughts".to_string(), Value::Bool(false));
                set_gemini_thinking(body, Value::Object(tc));
                return;
            }
            let budget = to_budget(&eff, thinking_range).unwrap_or(-1);
            let mut tc = Map::new();
            tc.insert("thinkingBudget".to_string(), Value::from(budget));
            tc.insert("includeThoughts".to_string(), Value::Bool(true));
            set_gemini_thinking(body, Value::Object(tc));
            ensure_gemini_output_floor(body, gemini_budget_output_floor(budget), caps);
        }
        "zai" => {
            if none && can_disable {
                body_obj.insert("enable_thinking".to_string(), Value::Bool(false));
                body_obj.remove("thinking");
                return;
            }
            let mut t = Map::new();
            t.insert("type".to_string(), Value::String("enabled".to_string()));
            body_obj.insert("thinking".to_string(), Value::Object(t));
            if caps.get("thinkingEffortSupported").and_then(Value::as_bool) == Some(true) {
                let zai_lvl = to_level(&eff);
                let mapped = match zai_lvl.as_deref() {
                    Some("low" | "minimal") => "low",
                    Some("high" | "medium") => "high",
                    _ => "max",
                };
                body_obj.insert(
                    "reasoning_effort".to_string(),
                    Value::String(mapped.to_string()),
                );
            }
        }
        "qwen" => {
            if none && can_disable {
                body_obj.insert("enable_thinking".to_string(), Value::Bool(false));
                return;
            }
            body_obj.insert("enable_thinking".to_string(), Value::Bool(true));
            if let Some(budget) = to_budget(&eff, thinking_range)
                && budget > 0
            {
                body_obj.insert("thinking_budget".to_string(), Value::from(budget));
            }
        }
        "deepseek" => {
            if none && can_disable {
                let mut t = Map::new();
                t.insert("type".to_string(), Value::String("disabled".to_string()));
                body_obj.insert("thinking".to_string(), Value::Object(t));
                return;
            }
            let mut t = Map::new();
            t.insert("type".to_string(), Value::String("enabled".to_string()));
            body_obj.insert("thinking".to_string(), Value::Object(t));
            let level = to_level(&eff);
            let want = if matches!(level.as_deref(), Some("xhigh" | "max")) {
                "max"
            } else {
                "high"
            };
            let final_effort = if want == "max"
                && supported_levels.is_some_and(|lvls| !lvls.iter().any(|l| l == "max"))
            {
                "high"
            } else {
                want
            };
            body_obj.insert(
                "reasoning_effort".to_string(),
                Value::String(final_effort.to_string()),
            );
        }
        "kimi" => {
            if none && can_disable {
                let mut t = Map::new();
                t.insert("type".to_string(), Value::String("disabled".to_string()));
                body_obj.insert("thinking".to_string(), Value::Object(t));
                return;
            }
            if let Some(effort) = to_kimi_reasoning_effort(&eff) {
                body_obj.insert("reasoning_effort".to_string(), Value::String(effort));
            }
        }
        "minimax" => {
            let mut t = Map::new();
            t.insert(
                "type".to_string(),
                Value::String(
                    if none && can_disable {
                        "disabled"
                    } else {
                        "adaptive"
                    }
                    .to_string(),
                ),
            );
            body_obj.insert("thinking".to_string(), Value::Object(t));
        }
        "hunyuan" => {
            if none && can_disable {
                let mut t = Map::new();
                t.insert("type".to_string(), Value::String("disabled".to_string()));
                body_obj.insert("thinking".to_string(), Value::Object(t));
                return;
            }
            let budget = to_budget(&eff, thinking_range);
            let mut t = Map::new();
            t.insert("type".to_string(), Value::String("enabled".to_string()));
            if budget != Some(-1) {
                let bt = match budget {
                    Some(v) if v != 0 => v,
                    _ => 8192,
                };
                t.insert("budget_tokens".to_string(), Value::from(bt));
            }
            body_obj.insert("thinking".to_string(), Value::Object(t));
        }
        "step" => {
            if none && can_disable {
                return;
            }
            if let Some(level) = to_level(&eff) {
                let mapped = if level == "xhigh" || level == "max" {
                    "high"
                } else {
                    level.as_str()
                };
                body_obj.insert(
                    "reasoning_effort".to_string(),
                    Value::String(mapped.to_string()),
                );
            }
        }
        "nous" => {
            if none && can_disable {
                return;
            }
            let level = if eff.mode == "auto" {
                Some("medium".to_string())
            } else {
                to_level(&eff)
            };
            let mut r = Map::new();
            r.insert("enabled".to_string(), Value::Bool(true));
            if let Some(l) = level {
                r.insert("effort".to_string(), Value::String(l));
            }
            body_obj.insert("reasoning".to_string(), Value::Object(r));
        }
        "tokenrouter" => {
            if none || eff.mode == "auto" {
                return;
            }
            if let Some(level) = to_level(&eff) {
                body_obj.insert("reasoning_effort".to_string(), Value::String(level));
            }
        }
        "kiro" => {}
        "commandcode" => {
            if !body_obj.get("params").is_some_and(Value::is_object) {
                body_obj.insert("params".to_string(), Value::Object(Map::new()));
            }
            if let Some(params) = body_obj.get_mut("params").and_then(Value::as_object_mut) {
                if none && can_disable {
                    params.remove("reasoning_effort");
                    return;
                }
                if let Some(level) = to_level(&eff) {
                    params.insert("reasoning_effort".to_string(), Value::String(level));
                }
            }
        }
        _ => {}
    }
}

/// Public entry: normalize thinking for the resolved target format (`applyThinking`).
pub fn apply_thinking(
    target_format: &str,
    model: &str,
    body: &mut Value,
    provider: Option<&str>,
    intent: Option<&ThinkingConfig>,
) {
    apply_thinking_with_overrides(target_format, model, body, provider, intent, None, None);
}

/// Public entry with runtime capability & thinking-level overrides.
pub fn apply_thinking_with_overrides(
    target_format: &str,
    model: &str,
    body: &mut Value,
    provider: Option<&str>,
    intent: Option<&ThinkingConfig>,
    overrides: Option<&RuntimeCapOverrides>,
    override_levels: Option<&[String]>,
) {
    if !body.is_object() {
        return;
    }

    let parsed = parse_suffix(model);
    let cfg = parsed
        .override_cfg
        .or_else(|| intent.cloned())
        .or_else(|| extract_thinking(body));
    let caps = resolve_capabilities_with_overrides(provider, &parsed.clean_model, overrides);

    if caps.get("reasoning").and_then(Value::as_bool) != Some(true) {
        strip_all(body);
        return;
    }

    let Some(cfg) = cfg else {
        return;
    };

    let fmt = resolve_format(target_format, provider, &caps);
    let supported_levels =
        get_thinking_levels(provider, &parsed.clean_model, &caps, override_levels);
    let display = body
        .get("thinking")
        .and_then(|t| t.get("display"))
        .and_then(Value::as_str)
        .filter(|d| !d.is_empty())
        .map(str::to_string)
        .or_else(|| {
            intent
                .and_then(|i| i.display.clone())
                .filter(|d| !d.is_empty())
        });

    strip_all(body);
    apply_format(
        &fmt,
        body,
        &cfg,
        &caps,
        supported_levels.as_deref(),
        display.as_deref(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_suffix_and_strip_cover_all_variants() {
        assert_eq!(
            parse_suffix("claude-sonnet-4.6(high)"),
            ParsedSuffix {
                clean_model: "claude-sonnet-4.6".to_string(),
                override_cfg: Some(ThinkingConfig::level("high")),
            }
        );
        assert_eq!(
            parse_suffix("model(8192)"),
            ParsedSuffix {
                clean_model: "model".to_string(),
                override_cfg: Some(ThinkingConfig::budget(8192)),
            }
        );
        assert_eq!(
            parse_suffix("model(off)"),
            ParsedSuffix {
                clean_model: "model".to_string(),
                override_cfg: Some(ThinkingConfig::none()),
            }
        );
        assert_eq!(
            parse_suffix("model(ultra)"),
            ParsedSuffix {
                clean_model: "model".to_string(),
                override_cfg: Some(ThinkingConfig::level("ultra")),
            }
        );
        assert_eq!(
            parse_suffix("model(unknown)"),
            ParsedSuffix {
                clean_model: "model".to_string(),
                override_cfg: None,
            }
        );
        assert_eq!(
            parse_suffix("claude-opus-4.7"),
            ParsedSuffix {
                clean_model: "claude-opus-4.7".to_string(),
                override_cfg: None,
            }
        );
        assert_eq!(
            strip_thinking_suffix("claude-sonnet-4.6(high)"),
            "claude-sonnet-4.6"
        );
        assert_eq!(strip_thinking_suffix("claude-opus-4.7"), "claude-opus-4.7");
    }

    #[test]
    fn extract_and_capture_thinking_handle_all_shapes() {
        assert_eq!(
            extract_thinking(&json!({ "output_config": { "effort": "high" } })),
            Some(ThinkingConfig::level("high"))
        );
        assert_eq!(
            extract_thinking(&json!({ "reasoning_effort": "medium" })),
            Some(ThinkingConfig::level("medium"))
        );
        assert_eq!(
            extract_thinking(&json!({
                "thinking": { "type": "enabled" },
                "reasoning_effort": "high"
            })),
            Some(ThinkingConfig::level("high"))
        );
        assert_eq!(
            capture_thinking(&json!({ "reasoning": { "effort": "high", "summary": "auto" } })),
            Some(ThinkingConfig {
                mode: "level".to_string(),
                level: Some("high".to_string()),
                display: Some("summarized".to_string()),
                ..Default::default()
            })
        );
        assert_eq!(
            capture_thinking(&json!({ "reasoning": { "effort": "high", "summary": "none" } })),
            Some(ThinkingConfig::level("high"))
        );
        assert_eq!(
            capture_thinking(&json!({ "reasoning_effort": "none" })),
            Some(ThinkingConfig::none())
        );
        assert_eq!(
            extract_thinking(&json!({ "thinking": { "type": "enabled", "budget_tokens": 2048 } })),
            Some(ThinkingConfig::budget(2048))
        );
        assert_eq!(
            extract_thinking(&json!({ "thinkingConfig": { "thinkingBudget": 0 } })),
            Some(ThinkingConfig::none())
        );
        assert_eq!(
            extract_thinking(
                &json!({ "generationConfig": { "thinkingConfig": { "thinkingLevel": "HIGH" } } })
            ),
            Some(ThinkingConfig::level("high"))
        );
        assert_eq!(
            extract_thinking(
                &json!({ "request": { "generationConfig": { "thinkingConfig": { "thinkingBudget": -1 } } } })
            ),
            Some(ThinkingConfig::auto())
        );
        assert_eq!(
            extract_thinking(&json!({ "enable_thinking": true, "thinking_budget": 4096 })),
            Some(ThinkingConfig::budget(4096))
        );
        assert_eq!(
            extract_thinking(&json!({ "enable_thinking": false })),
            Some(ThinkingConfig::none())
        );
    }

    #[test]
    fn apply_thinking_covers_all_provider_formats() {
        // claude-adaptive: display preservation + xhigh clamp on 4.6
        let mut body = json!({
            "thinking": { "type": "enabled", "budget_tokens": 2048, "display": "omitted" },
            "reasoning_effort": "xhigh"
        });
        apply_thinking(
            "claude",
            "claude-sonnet-4.6",
            &mut body,
            Some("claude"),
            None,
        );
        assert_eq!(
            body["thinking"],
            json!({ "type": "adaptive", "display": "omitted" })
        );
        assert_eq!(body["output_config"], json!({ "effort": "high" }));
        assert!(body.get("reasoning_effort").is_none());

        // claude-adaptive with captured intent display
        let mut body = json!({ "reasoning_effort": "high" });
        let intent = capture_thinking(&body);
        apply_thinking(
            "claude",
            "claude-opus-4.7",
            &mut body,
            Some("claude"),
            intent.as_ref(),
        );
        assert_eq!(
            body["thinking"],
            json!({ "type": "adaptive", "display": "summarized" })
        );
        assert_eq!(body["output_config"], json!({ "effort": "high" }));

        // claude-budget
        let mut body = json!({ "reasoning_effort": "high" });
        apply_thinking(
            "claude",
            "claude-haiku-4.5",
            &mut body,
            Some("claude"),
            None,
        );
        assert_eq!(
            body["thinking"],
            json!({ "type": "enabled", "budget_tokens": 24576 })
        );

        // gemini-level: minimal clamp on Gemini 4 + maxOutputTokens floor
        let mut body = json!({ "reasoning_effort": "none" });
        apply_thinking(
            "gemini",
            "gemini-4-hydrogen",
            &mut body,
            Some("gemini"),
            None,
        );
        assert_eq!(
            body["generationConfig"]["thinkingConfig"],
            json!({ "thinkingLevel": "low", "includeThoughts": true })
        );
        assert_eq!(body["generationConfig"]["maxOutputTokens"], json!(8192));

        // gemini-budget
        let mut body = json!({
            "request": { "generationConfig": { "maxOutputTokens": 1024 } },
            "reasoning_effort": "high"
        });
        apply_thinking(
            "gemini-cli",
            "gemini-2.5-pro",
            &mut body,
            Some("gemini-cli"),
            None,
        );
        assert_eq!(
            body["request"]["generationConfig"]["thinkingConfig"],
            json!({ "thinkingBudget": 24576, "includeThoughts": true })
        );
        assert_eq!(
            body["request"]["generationConfig"]["maxOutputTokens"],
            json!(32768)
        );

        // zai: thinkingEffortSupported gate
        let mut body_53 = json!({ "reasoning_effort": "medium" });
        apply_thinking("openai", "glm-5.3", &mut body_53, Some("glm-cn"), None);
        assert_eq!(body_53["thinking"], json!({ "type": "enabled" }));
        assert_eq!(body_53["reasoning_effort"], json!("high"));

        let mut body_47 = json!({ "reasoning_effort": "low" });
        apply_thinking("openai", "glm-4.7", &mut body_47, Some("glm-cn"), None);
        assert_eq!(body_47["thinking"], json!({ "type": "enabled" }));
        assert!(body_47.get("reasoning_effort").is_none());

        // deepseek
        let mut body_ds = json!({ "reasoning_effort": "low" });
        apply_thinking(
            "openai",
            "deepseek-v4-pro",
            &mut body_ds,
            Some("deepseek"),
            None,
        );
        assert_eq!(body_ds["thinking"], json!({ "type": "enabled" }));
        assert_eq!(body_ds["reasoning_effort"], json!("high"));

        // openai-responses (muse): no top-level reasoning_effort, summary: "auto"
        let mut body_muse = json!({ "reasoning_effort": "high" });
        apply_thinking(
            "openai-responses",
            "muse-spark-1.3-contributor-free",
            &mut body_muse,
            Some("muse"),
            None,
        );
        assert!(body_muse.get("reasoning_effort").is_none());
        assert_eq!(
            body_muse["reasoning"],
            json!({ "effort": "high", "summary": "auto" })
        );

        // non-reasoning model strips all thinking fields
        let mut body_nr = json!({
            "thinking": { "type": "enabled", "budget_tokens": 2048 },
            "reasoning_effort": "high",
            "reasoning": { "effort": "high" },
            "thinkingConfig": { "thinkingBudget": 1024 },
            "enable_thinking": true,
            "thinking_budget": 1024,
            "output_config": { "effort": "high" },
            "generationConfig": { "thinkingConfig": { "thinkingLevel": "high" }, "temperature": 0.5 },
            "request": { "generationConfig": { "thinkingConfig": { "thinkingBudget": 1024 } } },
            "params": { "reasoning_effort": "high", "thinking": { "type": "enabled" }, "other": 1 }
        });
        apply_thinking("openai", "gpt-4o", &mut body_nr, Some("openai"), None);
        assert!(body_nr.get("thinking").is_none());
        assert!(body_nr.get("reasoning_effort").is_none());
        assert!(body_nr.get("reasoning").is_none());
        assert!(body_nr.get("thinkingConfig").is_none());
        assert!(body_nr.get("enable_thinking").is_none());
        assert!(body_nr.get("thinking_budget").is_none());
        assert!(body_nr.get("output_config").is_none());
        assert!(body_nr["generationConfig"].get("thinkingConfig").is_none());
        assert_eq!(body_nr["generationConfig"]["temperature"], json!(0.5));
        assert!(
            body_nr["request"]["generationConfig"]
                .get("thinkingConfig")
                .is_none()
        );
        assert!(body_nr["params"].get("reasoning_effort").is_none());
        assert!(body_nr["params"].get("thinking").is_none());
        assert_eq!(body_nr["params"]["other"], json!(1));
    }

    #[test]
    fn apply_thinking_handles_additional_edge_cases() {
        // Codex openai-responses keeps top-level reasoning_effort + ultra support
        let mut codex_body = json!({ "reasoning": { "effort": "ultra" } });
        apply_thinking(
            "openai-responses",
            "gpt-5.6-sol",
            &mut codex_body,
            Some("codex"),
            None,
        );
        assert_eq!(codex_body["reasoning_effort"], json!("ultra"));
        assert!(codex_body.get("reasoning").is_none());

        // SiliconFlow aggregator forces openai reasoning_effort for GLM-5
        let mut sf_body = json!({ "reasoning_effort": "high" });
        apply_thinking(
            "openai",
            "zai-org/GLM-5",
            &mut sf_body,
            Some("siliconflow"),
            None,
        );
        assert_eq!(sf_body["reasoning_effort"], json!("high"));
        assert!(sf_body.get("enable_thinking").is_none());

        // Gemini 3.x over custom OpenAI-compatible provider uses reasoning_effort, not generationConfig
        let mut custom_gem = json!({ "reasoning_effort": "medium" });
        apply_thinking(
            "openai",
            "gemini-3.5-flash-lite",
            &mut custom_gem,
            Some("my-custom-gemini-openai"),
            None,
        );
        assert_eq!(custom_gem["reasoning_effort"], json!("medium"));
        assert!(custom_gem.get("generationConfig").is_none());

        // CommandCode writes params.reasoning_effort
        let mut cmc_body = json!({
            "params": { "model": "deepseek/deepseek-v4.1-flash", "messages": [] },
            "reasoning_effort": "low"
        });
        apply_thinking(
            "commandcode",
            "deepseek/deepseek-v4.1-flash",
            &mut cmc_body,
            Some("commandcode"),
            None,
        );
        assert_eq!(cmc_body["params"]["reasoning_effort"], json!("low"));
        assert!(cmc_body.get("reasoning_effort").is_none());

        // Fable 5.1 (thinkingCanDisable: false) omits thinking switch
        let mut fable = json!({ "reasoning_effort": "high" });
        apply_thinking(
            "claude",
            "claude-fable-5-1",
            &mut fable,
            Some("claude"),
            None,
        );
        assert_eq!(fable["output_config"], json!({ "effort": "high" }));
        assert!(fable.get("thinking").is_none());
    }
}
