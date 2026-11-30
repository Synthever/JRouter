use jrouter_core::capabilities::{
    LimitsOverride, ModalitiesOverride, RuntimeCapOverrides, resolve_capabilities_with_overrides,
};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// Parsed copy of a JSON file that is dropped whenever its mtime moves.
///
/// Mirrors the JS readers (`open-sse/providers/catalogOverride.js` and
/// `limitOverride.js`): the file on disk is the source of truth, and the hot
/// path costs one `stat` until someone rewrites it.
struct CachedFile {
    path: PathBuf,
    mtime: Option<SystemTime>,
    parsed: Value,
}

impl CachedFile {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            mtime: None,
            parsed: Value::Null,
        }
    }

    fn load(&mut self) -> &Value {
        let mtime = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        match (mtime, self.mtime) {
            (None, _) => {
                self.mtime = None;
                self.parsed = Value::Null;
            }
            (Some(m), Some(prev)) if m == prev => {}
            (Some(m), _) => {
                self.mtime = Some(m);
                self.parsed = fs::read_to_string(&self.path)
                    .ok()
                    .and_then(|raw| serde_json::from_str(&raw).ok())
                    .unwrap_or(Value::Null);
            }
        }
        &self.parsed
    }
}

/// Runtime capability sources living next to the database.
pub struct CapsSources {
    catalog: Mutex<CachedFile>,
    limits: Mutex<CachedFile>,
    /// Capability resolution runs a pattern table per model, so the result is
    /// memoised until one of the two files is rewritten.
    memo: Mutex<CapsMemo>,
}

#[derive(Default)]
struct CapsMemo {
    generation: Option<(Option<SystemTime>, Option<SystemTime>)>,
    entries: HashMap<(String, String), Value>,
}

/// `"zai-org/GLM-4.6V:free"` -> `"glm-4.6v"` (catalog keys drop vendor and tags).
pub fn base_id(model: &str) -> String {
    let without_vendor = model.rsplit('/').next().unwrap_or(model);
    without_vendor
        .split(':')
        .next()
        .unwrap_or(without_vendor)
        .to_lowercase()
}

fn positive_i64(value: Option<&Value>) -> Option<i64> {
    let n = value?.as_f64()?;
    if n <= 0.0 {
        return None;
    }
    Some(n.round() as i64)
}

fn limits_from(value: Option<&Value>) -> Option<LimitsOverride> {
    let obj = value?.as_object()?;
    let limits = LimitsOverride {
        context_window: positive_i64(obj.get("contextWindow")),
        max_output: positive_i64(obj.get("maxOutput")),
    };
    if limits.context_window.is_none() && limits.max_output.is_none() {
        return None;
    }
    Some(limits)
}

impl CapsSources {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            catalog: Mutex::new(CachedFile::new(data_dir.join("model-catalog.json"))),
            limits: Mutex::new(CachedFile::new(data_dir.join("model-limits-overrides.json"))),
            memo: Mutex::new(CapsMemo::default()),
        }
    }

    pub fn generation(&self) -> (Option<SystemTime>, Option<SystemTime>) {
        let stamp = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).ok();
        (
            stamp(&self.catalog.lock().unwrap_or_else(|e| e.into_inner()).path),
            stamp(&self.limits.lock().unwrap_or_else(|e| e.into_inner()).path),
        )
    }

    /// `getCapabilitiesForModel(provider, model)` — memoised until the catalog or
    /// the pin file changes.
    pub fn capabilities(&self, provider: Option<&str>, model: &str) -> Value {
        let key = (
            provider.unwrap_or("").to_string(),
            model.to_string(),
        );
        let generation = self.generation();
        {
            let mut memo = self.memo.lock().unwrap_or_else(|e| e.into_inner());
            if memo.generation != Some(generation) {
                memo.generation = Some(generation);
                memo.entries.clear();
            } else if let Some(hit) = memo.entries.get(&key) {
                return hit.clone();
            }
        }

        let overrides = provider.and_then(|p| self.runtime_overrides(p, model));
        let value = resolve_capabilities_with_overrides(provider, model, overrides.as_ref());

        {
            let mut memo = self.memo.lock().unwrap_or_else(|e| e.into_inner());
            if memo.generation == Some(generation) {
                memo.entries.insert(key, value.clone());
            }
        }
        value
    }

    /// `getCatalogModalities(provider, model)` — keyed `provider:baseId(model)`.
    fn modalities(&self, provider: &str, model: &str) -> Option<ModalitiesOverride> {
        let mut cache = self.catalog.lock().unwrap_or_else(|e| e.into_inner());
        let parsed = cache.load();
        let entry = parsed
            .get("models")?
            .get(format!("{provider}:{}", base_id(model)))?;
        let obj = entry.as_object()?;
        let modalities = ModalitiesOverride {
            vision: obj.get("vision").and_then(Value::as_bool),
            pdf: obj.get("pdf").and_then(Value::as_bool),
            audio_input: obj.get("audioInput").and_then(Value::as_bool).or_else(|| {
                obj.get("audio_input").and_then(Value::as_bool)
            }),
            video_input: obj.get("videoInput").and_then(Value::as_bool).or_else(|| {
                obj.get("video_input").and_then(Value::as_bool)
            }),
        };
        if modalities == ModalitiesOverride::default() {
            return None;
        }
        Some(modalities)
    }

    /// `getCatalogLimits(provider, model)` — exact id first, then the base id.
    fn catalog_limits(&self, provider: &str, model: &str) -> Option<LimitsOverride> {
        let mut cache = self.catalog.lock().unwrap_or_else(|e| e.into_inner());
        let parsed = cache.load();
        let by_provider = parsed.get("providers")?.get(provider)?;
        let entry = by_provider
            .get(model)
            .or_else(|| by_provider.get(base_id(model)));
        limits_from(entry)
    }

    /// `getLimitOverride(provider, model)` — the dashboard's manual pin.
    fn manual_limits(&self, provider: &str, model: &str) -> Option<LimitsOverride> {
        let mut cache = self.limits.lock().unwrap_or_else(|e| e.into_inner());
        let parsed = cache.load();
        let entry = parsed.get("overrides")?.get(provider)?.get(model)?;
        limits_from(Some(entry))
    }

    /// Every runtime override that applies, or `None` when nothing is installed.
    pub fn runtime_overrides(&self, provider: &str, model: &str) -> Option<RuntimeCapOverrides> {
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        let overrides = RuntimeCapOverrides {
            modalities: self.modalities(provider, model),
            catalog_limits: self.catalog_limits(provider, model),
            manual_limits: self.manual_limits(provider, model),
        };
        if overrides.modalities.is_none()
            && overrides.catalog_limits.is_none()
            && overrides.manual_limits.is_none()
        {
            return None;
        }
        Some(overrides)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_id_drops_vendor_and_tag() {
        assert_eq!(base_id("zai-org/GLM-4.6V:free"), "glm-4.6v");
        assert_eq!(base_id("GPT-5.1"), "gpt-5.1");
    }

    #[test]
    fn missing_files_yield_no_overrides() {
        let dir = std::env::temp_dir().join(format!("jr-gw-caps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("tmp");
        let sources = CapsSources::new(&dir);
        assert!(sources.runtime_overrides("antigravity", "gemini-3-pro").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn catalog_and_pin_overrides_are_read_from_disk() {
        let dir = std::env::temp_dir().join(format!("jr-gw-caps2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("tmp");
        std::fs::write(
            dir.join("model-catalog.json"),
            r#"{"models":{"vx:gemini-3-flash":{"vision":true}},
                "providers":{"vx":{"gemini-3-flash":{"contextWindow":1000000,"maxOutput":65536}}}}"#,
        )
        .expect("catalog");
        std::fs::write(
            dir.join("model-limits-overrides.json"),
            r#"{"version":1,"overrides":{"vx":{"gemini-3-flash":{"maxOutput":1234}}}}"#,
        )
        .expect("pins");

        let sources = CapsSources::new(&dir);
        let overrides = sources
            .runtime_overrides("vx", "gemini-3-flash")
            .expect("overrides");
        assert_eq!(overrides.modalities.and_then(|m| m.vision), Some(true));
        assert_eq!(
            overrides.catalog_limits.and_then(|l| l.context_window),
            Some(1_000_000)
        );
        assert_eq!(
            overrides.manual_limits.and_then(|l| l.max_output),
            Some(1_234)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
