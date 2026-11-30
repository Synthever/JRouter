//! JS bindings for `open-sse/translator/translatorHot.js`: generated from the signatures in `port.rs` by rust-anything.
//! Regenerate with `rust-anything refresh` after changing them.

use napi_derive::napi;

pub mod js;
pub mod port;
pub mod wire;

#[allow(unused_imports)]
use serde_json::Value;
pub mod utf16;

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

#[allow(dead_code)]
fn run<T>(f: impl FnOnce() -> Result<T, String>) -> napi::Result<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(result) => result.map_err(napi::Error::from_reason),
        Err(payload) => Err(napi::Error::from_reason(format!(
            "Rust panic: {}",
            panic_message(&*payload)
        ))),
    }
}

/// `stripThinkingSuffixHot`.
#[napi(js_name = "stripThinkingSuffixHot")]
pub fn strip_thinking_suffix_hot(model: String) -> napi::Result<String> {
    run(move || {
        let model = crate::js::from_json(&model)?;
        let out = port::strip_thinking_suffix_hot(model)?;
        crate::js::to_json(&out)
    })
}

/// `parseSuffixHot`.
#[napi(js_name = "parseSuffixHot")]
pub fn parse_suffix_hot(model: String) -> napi::Result<String> {
    run(move || {
        let model = crate::js::from_json(&model)?;
        let out = port::parse_suffix_hot(model)?;
        crate::js::to_json(&out)
    })
}

/// `extractThinkingHot`.
#[napi(js_name = "extractThinkingHot")]
pub fn extract_thinking_hot(body: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let out = port::extract_thinking_hot(body)?;
        crate::js::to_json(&out)
    })
}

/// `captureThinkingHot`.
#[napi(js_name = "captureThinkingHot")]
pub fn capture_thinking_hot(body: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let out = port::capture_thinking_hot(body)?;
        crate::js::to_json(&out)
    })
}

/// `applyThinkingHot`.
#[napi(js_name = "applyThinkingHot")]
pub fn apply_thinking_hot(
    target_format: String,
    model: String,
    body: String,
    provider: String,
    intent: String,
    runtime_caps: String,
) -> napi::Result<String> {
    run(move || {
        let target_format = crate::js::from_json(&target_format)?;
        let model = crate::js::from_json(&model)?;
        let body = crate::js::from_json(&body)?;
        let provider = crate::js::from_json(&provider)?;
        let intent = crate::js::from_json(&intent)?;
        let runtime_caps = crate::js::from_json(&runtime_caps)?;
        let out =
            port::apply_thinking_hot(target_format, model, body, provider, intent, runtime_caps)?;
        crate::js::to_json(&out)
    })
}

/// `cleanJSONSchemaForAntigravityHot`.
#[napi(js_name = "cleanJSONSchemaForAntigravityHot")]
pub fn clean_json_schema_for_antigravity_hot(schema: String) -> napi::Result<String> {
    run(move || {
        let schema = crate::js::from_json(&schema)?;
        let out = port::clean_json_schema_for_antigravity_hot(schema)?;
        crate::js::to_json(&out)
    })
}

/// `clearKiroReplayCacheHot`.
#[napi(js_name = "clearKiroReplayCacheHot")]
pub fn clear_kiro_replay_cache_hot() -> napi::Result<String> {
    run(move || {
        let out = port::clear_kiro_replay_cache_hot()?;
        crate::js::to_json(&out)
    })
}

/// `translateRequestHot`.
#[napi(js_name = "translateRequestHot")]
pub fn translate_request_hot(input: String) -> napi::Result<String> {
    run(move || {
        let input = crate::js::from_json(&input)?;
        let out = port::translate_request_hot(input)?;
        crate::js::to_json(&out)
    })
}

// ---- the binary wire ------------------------------------------------------------------------

type WireBuffers = (
    napi::bindgen_prelude::Uint8Array,
    napi::bindgen_prelude::Uint8Array,
    napi::bindgen_prelude::Uint32Array,
);

thread_local! {
    static WIRE: std::cell::RefCell<Option<WireBuffers>> = const { std::cell::RefCell::new(None) };
    static PENDING: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    static SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Registers the argument, result and argument-length buffers `index.cjs` uses.
#[napi(js_name = "rustAnythingWireInit")]
pub fn rust_anything_wire_init(
    input: napi::bindgen_prelude::Uint8Array,
    output: napi::bindgen_prelude::Uint8Array,
    len: napi::bindgen_prelude::Uint32Array,
) {
    WIRE.with(|w| *w.borrow_mut() = Some((input, output, len)));
}

/// Copies a result that did not fit into the (now larger) result buffer.
#[napi(js_name = "rustAnythingWireFlush")]
pub fn rust_anything_wire_flush() -> f64 {
    let bytes = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    WIRE.with(|w| {
        let mut w = w.borrow_mut();
        let Some((_, output, _)) = w.as_mut() else {
            return -1.0;
        };
        // SAFETY: the call is synchronous; JS does not touch `output` until it returns.
        let out = unsafe { output.as_mut() };
        let n = bytes.len().min(out.len());
        out[..n].copy_from_slice(&bytes[..n]);
        n as f64
    })
}

/// Reads the argument bytes (`wLen[0]` of them), runs `f`, and writes its result; a negative
/// return is the size of a result that did not fit, kept for `rustAnythingWireFlush`.
fn wire_io(
    f: impl FnOnce(&mut wire::Reader, &mut wire::Writer) -> Result<(), String>,
) -> napi::Result<f64> {
    WIRE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some((input, output, len)) = guard.as_mut() else {
            return Err(napi::Error::from_reason(
                "rust-anything: the wire buffers are not registered",
            ));
        };
        let len = (len.first().copied().unwrap_or(0) as usize).min(input.len());
        let mut w = wire::Writer(SCRATCH.with(|s| std::mem::take(&mut *s.borrow_mut())));
        w.0.clear();
        let result = run(|| f(&mut wire::Reader::new(&input[..len]), &mut w));
        let keep = |w: wire::Writer| SCRATCH.with(|s| *s.borrow_mut() = w.0);
        match result {
            // A result of another shape than the TS type: JS runs the call through JSON.
            Err(e) if e.reason.starts_with(wire::MISMATCH) => {
                keep(w);
                return Ok(f64::NAN);
            }
            Err(e) => {
                keep(w);
                let mut m = wire::Writer::default();
                m.string16(&e.reason);
                // SAFETY: the call is synchronous; JS does not touch `output` until it returns.
                let out = unsafe { output.as_mut() };
                if m.0.len() > out.len() {
                    return Err(e);
                }
                out[..m.0.len()].copy_from_slice(&m.0);
                return Ok(f64::INFINITY);
            }
            Ok(()) => {}
        }
        // SAFETY: the call is synchronous; JS does not touch `output` until it returns.
        let out = unsafe { output.as_mut() };
        let n = w.0.len();
        if n > out.len() {
            PENDING.with(|p| *p.borrow_mut() = w.0);
            return Ok(-(n as f64));
        }
        out[..n].copy_from_slice(&w.0);
        keep(w);
        Ok(n as f64)
    })
}

static S_STRIP_THINKING_SUFFIX_HOT_0: wire::Schema = wire::Schema::Dyn;
static S_STRIP_THINKING_SUFFIX_HOT_OUT: wire::Schema = wire::Schema::Dyn;

/// `stripThinkingSuffixHot` over the binary wire.
#[napi(js_name = "stripThinkingSuffixHotWire")]
pub fn strip_thinking_suffix_hot_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let model: serde_json::Value = wire::read_value(r, &S_STRIP_THINKING_SUFFIX_HOT_0)?;
        let out = &port::strip_thinking_suffix_hot(model)?;
        wire::write_value(w, out, &S_STRIP_THINKING_SUFFIX_HOT_OUT)?;
        Ok(())
    })
}

static S_PARSE_SUFFIX_HOT_0: wire::Schema = wire::Schema::Dyn;
static S_PARSE_SUFFIX_HOT_OUT: wire::Schema = wire::Schema::Dyn;

/// `parseSuffixHot` over the binary wire.
#[napi(js_name = "parseSuffixHotWire")]
pub fn parse_suffix_hot_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let model: serde_json::Value = wire::read_value(r, &S_PARSE_SUFFIX_HOT_0)?;
        let out = &port::parse_suffix_hot(model)?;
        wire::write_value(w, out, &S_PARSE_SUFFIX_HOT_OUT)?;
        Ok(())
    })
}

static S_EXTRACT_THINKING_HOT_0: wire::Schema = wire::Schema::Dyn;
static S_EXTRACT_THINKING_HOT_OUT: wire::Schema = wire::Schema::Dyn;

/// `extractThinkingHot` over the binary wire.
#[napi(js_name = "extractThinkingHotWire")]
pub fn extract_thinking_hot_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_EXTRACT_THINKING_HOT_0)?;
        let out = &port::extract_thinking_hot(body)?;
        wire::write_value(w, out, &S_EXTRACT_THINKING_HOT_OUT)?;
        Ok(())
    })
}

static S_CAPTURE_THINKING_HOT_0: wire::Schema = wire::Schema::Dyn;
static S_CAPTURE_THINKING_HOT_OUT: wire::Schema = wire::Schema::Dyn;

/// `captureThinkingHot` over the binary wire.
#[napi(js_name = "captureThinkingHotWire")]
pub fn capture_thinking_hot_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_CAPTURE_THINKING_HOT_0)?;
        let out = &port::capture_thinking_hot(body)?;
        wire::write_value(w, out, &S_CAPTURE_THINKING_HOT_OUT)?;
        Ok(())
    })
}

static S_APPLY_THINKING_HOT_0: wire::Schema = wire::Schema::Dyn;
static S_APPLY_THINKING_HOT_1: wire::Schema = wire::Schema::Dyn;
static S_APPLY_THINKING_HOT_2: wire::Schema = wire::Schema::Dyn;
static S_APPLY_THINKING_HOT_OUT: wire::Schema = wire::Schema::Dyn;

/// `applyThinkingHot` over the binary wire.
#[napi(js_name = "applyThinkingHotWire")]
pub fn apply_thinking_hot_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let target_format: serde_json::Value = wire::read_value(r, &S_APPLY_THINKING_HOT_0)?;
        let model: serde_json::Value = wire::read_value(r, &S_APPLY_THINKING_HOT_1)?;
        let body: serde_json::Value = wire::read_value(r, &S_APPLY_THINKING_HOT_2)?;
        let provider: Option<serde_json::Value> = wire::read_dyn_opt(r)?;
        let intent: Option<serde_json::Value> = wire::read_dyn_opt(r)?;
        let runtime_caps: Option<serde_json::Value> = wire::read_dyn_opt(r)?;
        let out =
            &port::apply_thinking_hot(target_format, model, body, provider, intent, runtime_caps)?;
        wire::write_value(w, out, &S_APPLY_THINKING_HOT_OUT)?;
        Ok(())
    })
}

static S_CLEAN_JSON_SCHEMA_FOR_ANTIGRAVITY_HOT_0: wire::Schema = wire::Schema::Dyn;
static S_CLEAN_JSON_SCHEMA_FOR_ANTIGRAVITY_HOT_OUT: wire::Schema = wire::Schema::Dyn;

/// `cleanJSONSchemaForAntigravityHot` over the binary wire.
#[napi(js_name = "cleanJSONSchemaForAntigravityHotWire")]
pub fn clean_json_schema_for_antigravity_hot_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let schema: serde_json::Value =
            wire::read_value(r, &S_CLEAN_JSON_SCHEMA_FOR_ANTIGRAVITY_HOT_0)?;
        let out = &port::clean_json_schema_for_antigravity_hot(schema)?;
        wire::write_value(w, out, &S_CLEAN_JSON_SCHEMA_FOR_ANTIGRAVITY_HOT_OUT)?;
        Ok(())
    })
}

static S_CLEAR_KIRO_REPLAY_CACHE_HOT_OUT: wire::Schema = wire::Schema::Dyn;

/// `clearKiroReplayCacheHot` over the binary wire.
#[napi(js_name = "clearKiroReplayCacheHotWire")]
pub fn clear_kiro_replay_cache_hot_wire() -> napi::Result<f64> {
    wire_io(|_r, w| {
        let out = &port::clear_kiro_replay_cache_hot()?;
        wire::write_value(w, out, &S_CLEAR_KIRO_REPLAY_CACHE_HOT_OUT)?;
        Ok(())
    })
}

static S_TRANSLATE_REQUEST_HOT_0: wire::Schema = wire::Schema::Dyn;
static S_TRANSLATE_REQUEST_HOT_OUT: wire::Schema = wire::Schema::Dyn;

/// `translateRequestHot` over the binary wire.
#[napi(js_name = "translateRequestHotWire")]
pub fn translate_request_hot_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let input: serde_json::Value = wire::read_value(r, &S_TRANSLATE_REQUEST_HOT_0)?;
        let out = &port::translate_request_hot(input)?;
        wire::write_value(w, out, &S_TRANSLATE_REQUEST_HOT_OUT)?;
        Ok(())
    })
}
