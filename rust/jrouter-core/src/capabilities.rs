use regex::{Regex, RegexSet};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

static CAPS_JSON: &str = include_str!("../data/capabilities.json");
static PROVIDERS_JSON: &str = include_str!("../data/providers.json");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StaticCapResult {
    pub caps: Value,
    pub is_provider_override: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ModalitiesOverride {
    pub vision: Option<bool>,
    pub pdf: Option<bool>,
    pub audio_input: Option<bool>,
    pub video_input: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct LimitsOverride {
    pub context_window: Option<i64>,
    pub max_output: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct RuntimeCapOverrides {
    pub modalities: Option<ModalitiesOverride>,
    pub catalog_limits: Option<LimitsOverride>,
    pub manual_limits: Option<LimitsOverride>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", default)]
struct RawCapsData {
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
    levels: Vec<String>,
    pattern: String,
    provider: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawProvidersData {
    thinking_format: HashMap<String, Option<String>>,
    preserve_cache_control: HashMap<String, bool>,
    #[serde(rename = "cloakToolsOnOAuth")]
    cloak_tools_on_oauth: HashMap<String, bool>,
    codex_model_thinking_levels: HashMap<String, Vec<String>>,
}

struct ThinkingEntry {
    levels: Vec<String>,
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
    not_vision_re: Option<Regex>,
    vision_name_re: Option<Regex>,
    gemini4_re: Option<Regex>,
    suffix_re: Option<Regex>,
    kiro_gpt56_re: Option<Regex>,
    kiro_claude_ver_re: Option<Regex>,
    provider_thinking_format: HashMap<String, String>,
    preserve_cache_control: HashSet<String>,
    cloak_tools_on_oauth: HashSet<String>,
    codex_model_thinking_levels: HashMap<String, Vec<String>>,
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
    let raw: RawCapsData = serde_json::from_str(CAPS_JSON).unwrap_or_default();
    let prov_raw: RawProvidersData = serde_json::from_str(PROVIDERS_JSON).unwrap_or_default();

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
            levels: entry.levels,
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
    let not_vision_re = Regex::new(&format!("(?i){not_vision_src}")).ok();

    let vision_name_src = [
        format!("(^|{sep})(vision|vl|vlm|multimodal|omni|visual)({sep}|$)"),
        format!("[0-9]\\.[0-9]+v({sep}|$)"),
        format!("(^|{sep})glm-[0-9]+v({sep}|$)"),
        "(^|[-_/:.])(llava|pixtral|internvl|cogvlm|minicpm-v|moondream|idefics|fuyu)".to_string(),
    ]
    .join("|");
    let vision_name_re = Regex::new(&format!("(?i){vision_name_src}")).ok();

    let gemini4_re = Regex::new(r"(?i)(?:^|/)gemini-4(?:$|[-.])").ok();
    let suffix_re = Regex::new(r"\([^()]+\)\s*$").ok();
    let kiro_gpt56_re = Regex::new(r"(?:^|[/.])gpt[/.]5[/.]6(?:[/.]|$)").ok();
    let kiro_claude_ver_re =
        Regex::new(r"(?:^|[/.])claude(?:[/.][a-z]+)*[/.](\d+)(?:[/.](\d+))?(?:[/.]|$)").ok();

    let provider_thinking_format = prov_raw
        .thinking_format
        .into_iter()
        .filter_map(|(k, v)| v.map(|fmt| (k, fmt)))
        .collect();
    let preserve_cache_control = prov_raw
        .preserve_cache_control
        .into_iter()
        .filter_map(|(k, v)| if v { Some(k) } else { None })
        .collect();
    let cloak_tools_on_oauth = prov_raw
        .cloak_tools_on_oauth
        .into_iter()
        .filter_map(|(k, v)| if v { Some(k) } else { None })
        .collect();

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
        gemini4_re,
        suffix_re,
        kiro_gpt56_re,
        kiro_claude_ver_re,
        provider_thinking_format,
        preserve_cache_control,
        cloak_tools_on_oauth,
        codex_model_thinking_levels: prov_raw.codex_model_thinking_levels,
    }
}

fn tables() -> &'static Tables {
    TABLES.get_or_init(build_tables)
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
    if t.not_vision_re.as_ref().is_some_and(|r| r.is_match(&id)) {
        return false;
    }
    t.vision_name_re.as_ref().is_some_and(|r| r.is_match(&id))
}

/// Port of `resolveStaticCapabilities` (`open-sse/providers/staticCapabilities.js`).
pub fn resolve_static_capabilities(provider: Option<&str>, model: &str) -> StaticCapResult {
    let t = tables();
    if model.is_empty() {
        return StaticCapResult {
            caps: t.default_caps.clone(),
            is_provider_override: true,
        };
    }

    let base_key = model.rsplit_once('/').map(|(_, b)| b).unwrap_or(model);
    let prov = provider.filter(|p| !p.is_empty());

    if matches!(prov, Some("commandcode" | "cmc")) {
        if let Some(cmc_caps) = t.provider_caps.get("commandcode")
            && let Some(caps) = cmc_caps.get(model).or_else(|| cmc_caps.get(base_key))
        {
            return StaticCapResult {
                caps: caps.clone(),
                is_provider_override: true,
            };
        }
        let mut caps = t.commandcode_fallback.clone();
        if let Value::Object(ref mut m) = caps {
            m.insert(
                "vision".to_string(),
                Value::Bool(!is_commandcode_text_only(t, model)),
            );
        }
        return StaticCapResult {
            caps,
            is_provider_override: true,
        };
    }

    if let Some(p) = prov
        && let Some(prov_map) = t.provider_caps.get(p)
        && let Some(caps) = prov_map.get(model).or_else(|| prov_map.get(base_key))
    {
        return StaticCapResult {
            caps: caps.clone(),
            is_provider_override: true,
        };
    }

    let matched = if let Some(caps) = t.model_caps.get(base_key) {
        caps.clone()
    } else if let Some(caps) = t.model_caps.get(model) {
        caps.clone()
    } else {
        let m_base = t.pattern_caps_set.matches(base_key);
        let m_full = t.pattern_caps_set.matches(model);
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
        && looks_like_vision_model(t, model)
    {
        m.insert("vision".to_string(), Value::Bool(true));
    }
    StaticCapResult {
        caps,
        is_provider_override: false,
    }
}

fn apply_limits_to_map(m: &mut Map<String, Value>, limits: &LimitsOverride) {
    if let Some(cw) = limits.context_window
        && cw > 0
    {
        m.insert("contextWindow".to_string(), Value::from(cw));
    }
    if let Some(mo) = limits.max_output
        && mo > 0
    {
        m.insert("maxOutput".to_string(), Value::from(mo));
    }
}

/// Port of `getCapabilitiesForModel` (`open-sse/providers/capabilities.js`) with optional
/// runtime catalog & manual-pin overrides.
pub fn resolve_capabilities_with_overrides(
    provider: Option<&str>,
    model: &str,
    overrides: Option<&RuntimeCapOverrides>,
) -> Value {
    let mut caps = if model.is_empty() {
        tables().default_caps.clone()
    } else {
        let res = resolve_static_capabilities(provider, model);
        let mut c = res.caps;
        if !res.is_provider_override
            && let Some(ov) = overrides
            && let Value::Object(ref mut m) = c
        {
            if let Some(mod_ov) = &ov.modalities {
                if mod_ov.vision == Some(true) {
                    m.insert("vision".to_string(), Value::Bool(true));
                }
                if mod_ov.pdf == Some(true) {
                    m.insert("pdf".to_string(), Value::Bool(true));
                }
                if mod_ov.audio_input == Some(true) {
                    m.insert("audioInput".to_string(), Value::Bool(true));
                }
                if mod_ov.video_input == Some(true) {
                    m.insert("videoInput".to_string(), Value::Bool(true));
                }
            }
            if let Some(cat_lim) = &ov.catalog_limits {
                apply_limits_to_map(m, cat_lim);
            }
        }
        c
    };

    if let Some(ov) = overrides
        && let Some(pin) = &ov.manual_limits
        && let Value::Object(ref mut m) = caps
    {
        apply_limits_to_map(m, pin);
    }

    caps
}

/// Port of `matchThinkingPattern` (`open-sse/providers/staticCapabilities.js`).
pub fn match_thinking_pattern(provider: Option<&str>, model: &str) -> Option<Vec<String>> {
    let t = tables();
    let prov = provider.filter(|p| !p.is_empty());

    for idx in t.thinking_set.matches(model) {
        if let Some(entry) = t.thinking_entries.get(idx) {
            let matches_provider = match &entry.provider {
                None => true,
                Some(req) => prov == Some(req.as_str()),
            };
            if matches_provider {
                return Some(entry.levels.clone());
            }
        }
    }

    None
}

/// Port of `resolveKiroEffortPath` (`open-sse/config/kiroConstants.js`).
pub fn resolve_kiro_effort_path(model: &str) -> Option<&'static str> {
    if model.is_empty() {
        return None;
    }
    let t = tables();
    let normalized = model.to_lowercase().replace('-', ".");
    if t.kiro_gpt56_re
        .as_ref()
        .is_some_and(|r| r.is_match(&normalized))
    {
        return Some("reasoning");
    }
    if !normalized.contains("claude") {
        return None;
    }
    let caps = t
        .kiro_claude_ver_re
        .as_ref()
        .and_then(|r| r.captures(&normalized))?;
    let major: u64 = caps.get(1)?.as_str().parse().ok()?;
    let minor: Option<u64> = caps.get(2).and_then(|m| m.as_str().parse().ok());
    let date_suffix_minor = minor.is_some_and(|m| m >= 1000);
    if major < 4 || (major == 4 && (minor.is_none_or(|m| m <= 5) || date_suffix_minor)) {
        None
    } else {
        Some("output_config")
    }
}

fn format_levels(thinking_format: Option<&str>) -> Vec<String> {
    let slice: &[&str] = match thinking_format {
        Some("openai") => &["none", "minimal", "low", "medium", "high", "xhigh"],
        Some("claude-adaptive" | "claude-budget" | "commandcode" | "river") => {
            &["none", "low", "medium", "high", "xhigh", "max"]
        }
        Some("gemini-level") => &["minimal", "low", "medium", "high"],
        Some("zai" | "minimax") => &["none", "thinking"],
        Some("kimi") => &["none", "low", "medium", "high", "max"],
        Some("deepseek") => &["none", "high", "max"],
        _ => &["none", "low", "medium", "high"],
    };
    slice.iter().map(|s| (*s).to_string()).collect()
}

/// Port of `getThinkingLevels` (`open-sse/providers/thinkingLevels.js`).
pub fn get_thinking_levels(
    provider: Option<&str>,
    model: &str,
    caps: &Value,
    override_levels: Option<&[String]>,
) -> Option<Vec<String>> {
    let t = tables();
    let norm_prov = match provider.filter(|p| !p.is_empty()) {
        Some("ag") => Some("antigravity"),
        other => other,
    };

    if norm_prov == Some("kiro") && resolve_kiro_effort_path(model).is_none() {
        return None;
    }

    if caps.get("reasoning").and_then(Value::as_bool) != Some(true) {
        return None;
    }

    let base_id = match &t.suffix_re {
        Some(re) => re.replace(model, "").into_owned(),
        None => model.to_string(),
    };

    let model_levels = if let Some(ov) = override_levels {
        Some(ov.to_vec())
    } else if norm_prov == Some("codex") {
        t.codex_model_thinking_levels.get(&base_id).cloned()
    } else {
        None
    };

    let mut levels = model_levels
        .or_else(|| match_thinking_pattern(norm_prov, model))
        .unwrap_or_else(|| format_levels(caps.get("thinkingFormat").and_then(Value::as_str)));

    if caps.get("thinkingCanDisable").and_then(Value::as_bool) == Some(false) {
        levels.retain(|l| l != "none");
    }

    Some(levels)
}

pub fn get_provider_thinking_format(provider: Option<&str>) -> Option<&'static str> {
    let prov = provider.filter(|p| !p.is_empty())?;
    tables()
        .provider_thinking_format
        .get(prov)
        .map(String::as_str)
}

pub fn preserve_cache_control(provider: Option<&str>) -> bool {
    provider
        .filter(|p| !p.is_empty())
        .is_some_and(|p| tables().preserve_cache_control.contains(p))
}

pub fn cloak_tools_on_oauth(provider: Option<&str>) -> bool {
    provider
        .filter(|p| !p.is_empty())
        .is_some_and(|p| tables().cloak_tools_on_oauth.contains(p))
}

/// Port of `isGemini4Model` (`open-sse/providers/capabilities.js`).
pub fn is_gemini4_model(model: &str) -> bool {
    tables()
        .gemini4_re
        .as_ref()
        .is_some_and(|r| r.is_match(model))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_static_exact_pattern_and_provider_override() {
        let res = resolve_static_capabilities(Some("kiro"), "anthropic/claude-opus-5");
        assert!(!res.is_provider_override);
        assert_eq!(res.caps["contextWindow"], json!(1_000_000));
        assert_eq!(res.caps["thinkingFormat"], json!("claude-adaptive"));

        let cmc = resolve_static_capabilities(Some("commandcode"), "deepseek/deepseek-v4-pro");
        assert!(cmc.is_provider_override);
        assert_eq!(cmc.caps["vision"], json!(false));

        let v = resolve_static_capabilities(None, "custom-vision-v1");
        assert_eq!(v.caps["vision"], json!(true));
    }

    #[test]
    fn resolve_capabilities_with_overrides_respects_precedence() {
        // Non-provider-override model gets modalities + catalog_limits + manual_limits
        let overrides = RuntimeCapOverrides {
            modalities: Some(ModalitiesOverride {
                vision: Some(true),
                pdf: Some(false), // false must not turn off or override
                audio_input: None,
                video_input: None,
            }),
            catalog_limits: Some(LimitsOverride {
                context_window: Some(500_000),
                max_output: Some(32_000),
            }),
            manual_limits: Some(LimitsOverride {
                context_window: Some(123_456),
                max_output: Some(0), // <= 0 ignored
            }),
        };
        let caps =
            resolve_capabilities_with_overrides(Some("openai"), "gpt-3.5-turbo", Some(&overrides));
        assert_eq!(caps["vision"], json!(true));
        assert_eq!(caps["pdf"], json!(false));
        assert_eq!(caps["contextWindow"], json!(123_456));
        assert_eq!(caps["maxOutput"], json!(32_000));

        // Provider override short-circuits catalog modalities/limits, but manual_limits still apply
        let prov_caps = resolve_capabilities_with_overrides(
            Some("codex"),
            "gpt-5.6-sol",
            Some(&RuntimeCapOverrides {
                modalities: Some(ModalitiesOverride {
                    pdf: Some(true),
                    ..Default::default()
                }),
                catalog_limits: Some(LimitsOverride {
                    context_window: Some(999_999),
                    max_output: Some(999_999),
                }),
                manual_limits: Some(LimitsOverride {
                    context_window: None,
                    max_output: Some(4_321),
                }),
            }),
        );
        assert_eq!(prov_caps["pdf"], json!(false));
        assert_eq!(prov_caps["contextWindow"], json!(372_000));
        assert_eq!(prov_caps["maxOutput"], json!(4_321));
    }

    #[test]
    fn get_thinking_levels_matches_js_rules() {
        // Legacy Kiro models return None
        let kiro_45_caps =
            resolve_capabilities_with_overrides(Some("kiro"), "claude-sonnet-4.5", None);
        assert_eq!(
            get_thinking_levels(Some("kiro"), "claude-sonnet-4.5", &kiro_45_caps, None),
            None
        );
        let kiro_glm_caps = resolve_capabilities_with_overrides(Some("kiro"), "glm-5", None);
        assert_eq!(
            get_thinking_levels(Some("kiro"), "glm-5", &kiro_glm_caps, None),
            None
        );

        // Supported Kiro Claude 5 & 4.6 & GPT-5.6
        let kiro_c5_caps =
            resolve_capabilities_with_overrides(Some("kiro"), "claude-sonnet-5", None);
        assert_eq!(
            get_thinking_levels(Some("kiro"), "claude-sonnet-5", &kiro_c5_caps, None),
            Some(
                ["none", "low", "medium", "high", "xhigh", "max"]
                    .map(String::from)
                    .to_vec()
            )
        );
        let kiro_46_caps =
            resolve_capabilities_with_overrides(Some("kiro"), "claude-opus-4.6", None);
        assert_eq!(
            get_thinking_levels(Some("kiro"), "claude-opus-4.6", &kiro_46_caps, None),
            Some(
                ["none", "low", "medium", "high", "max"]
                    .map(String::from)
                    .to_vec()
            )
        );
        let kiro_gpt_caps = resolve_capabilities_with_overrides(Some("kiro"), "gpt-5.6-sol", None);
        assert_eq!(
            get_thinking_levels(Some("kiro"), "gpt-5.6-sol", &kiro_gpt_caps, None),
            Some(
                ["none", "minimal", "low", "medium", "high", "xhigh"]
                    .map(String::from)
                    .to_vec()
            )
        );

        // Codex gpt-6-sol uses codexModelThinkingLevels from providers.json; gpt-5.6-sol uses PATTERN_THINKING
        let cx_sol_caps = resolve_capabilities_with_overrides(Some("codex"), "gpt-5.6-sol", None);
        assert_eq!(
            get_thinking_levels(Some("codex"), "gpt-5.6-sol", &cx_sol_caps, None),
            Some(
                [
                    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"
                ]
                .map(String::from)
                .to_vec()
            )
        );
        let cx_g6_caps = resolve_capabilities_with_overrides(Some("codex"), "gpt-6-sol", None);
        assert_eq!(
            get_thinking_levels(Some("codex"), "gpt-6-sol", &cx_g6_caps, None),
            Some(
                ["low", "medium", "high", "xhigh", "max"]
                    .map(String::from)
                    .to_vec()
            )
        );
        let cx_g6a_caps = resolve_capabilities_with_overrides(Some("codex"), "gpt-6-astra", None);
        assert_eq!(
            get_thinking_levels(Some("codex"), "gpt-6-astra", &cx_g6a_caps, None),
            Some(
                ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
                    .map(String::from)
                    .to_vec()
            )
        );

        // Antigravity "ag" alias + thinkingCanDisable:false filter
        let ag_c55_caps =
            resolve_capabilities_with_overrides(Some("antigravity"), "claude-sonnet-5-5", None);
        assert_eq!(
            get_thinking_levels(Some("ag"), "claude-sonnet-5-5", &ag_c55_caps, None),
            Some(["low", "medium", "high", "max"].map(String::from).to_vec())
        );

        // Override levels take precedence (while still filtering "none" when thinkingCanDisable == false)
        let g4_caps =
            resolve_capabilities_with_overrides(Some("gemini"), "gemini-4-hydrogen", None);
        assert_eq!(
            get_thinking_levels(
                Some("gemini"),
                "gemini-4-hydrogen",
                &g4_caps,
                Some(&["none".into(), "low".into(), "xhigh".into()])
            ),
            Some(vec!["low".to_string(), "xhigh".to_string()])
        );
    }

    #[test]
    fn provider_metadata_and_gemini4_helpers() {
        assert_eq!(
            get_provider_thinking_format(Some("openrouter")),
            Some("openai")
        );
        assert_eq!(get_provider_thinking_format(Some("openai")), None);
        assert!(preserve_cache_control(Some("alicode")));
        assert!(!preserve_cache_control(Some("openai")));
        assert!(cloak_tools_on_oauth(Some("claude")));
        assert!(!cloak_tools_on_oauth(Some("openai")));

        assert!(is_gemini4_model("gemini-4-hydrogen"));
        assert!(is_gemini4_model("google/gemini-4"));
        assert!(is_gemini4_model("gemini-4.0-pro"));
        assert!(!is_gemini4_model("gemini-3.8-pro"));
        assert!(!is_gemini4_model("gemini-40"));
    }
}
