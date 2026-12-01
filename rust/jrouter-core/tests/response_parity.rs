//! Parity oracle for the response translators.
//!
//! `scripts/record-response-fixtures.mjs` replays provider-shaped chunk
//! sequences through the JavaScript `translateResponse` with `Date.now` pinned
//! and writes `tests/fixtures/response-translation.json`. This test replays the
//! same sequences through the Rust dispatcher and diffs the emitted chunks, so a
//! port cannot silently drift from the behaviour the JS app ships.
//!
//! Cases whose direction is not implemented yet are skipped (and counted), so
//! the gate stays meaningful while ports land.

use jrouter_core::response::{ResponseState, is_supported_pair, translate_response};
use serde_json::Value;

const FIXTURE: &str = include_str!("../../../tests/fixtures/response-translation.json");

fn json_diffs(expected: &Value, actual: &Value, path: &str, out: &mut Vec<String>) {
    if out.len() >= 8 {
        return;
    }
    match (expected, actual) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, value) in a {
                match b.get(key) {
                    Some(other) => json_diffs(value, other, &format!("{path}.{key}"), out),
                    None => out.push(format!("{path}.{key}: expected {value}, missing in rust")),
                }
            }
            for key in b.keys() {
                if !a.contains_key(key) {
                    out.push(format!("{path}.{key}: rust emitted {:?}, js has none", b[key]));
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                out.push(format!("{path}.length: expected {}, got {}", a.len(), b.len()));
            }
            for (i, value) in a.iter().enumerate() {
                if let Some(other) = b.get(i) {
                    json_diffs(value, other, &format!("{path}[{i}]"), out);
                }
            }
        }
        (a, b) if a != b => out.push(format!("{path}: expected {a}, got {b}")),
        _ => {}
    }
}

#[test]
fn rust_response_translators_match_the_js_recording() {
    let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture parses");
    let pinned_ms = fixture["pinnedNowMs"]
        .as_i64()
        .expect("pinnedNowMs is recorded");
    let cases = fixture["cases"].as_array().expect("cases array");

    let mut checked = 0usize;
    let mut skipped: Vec<String> = Vec::new();

    for case in cases {
        let name = case["name"].as_str().unwrap_or("case");
        let upstream = case["upstream"].as_str().unwrap_or("");
        let client = case["client"].as_str().unwrap_or("");
        if !is_supported_pair(upstream, client) {
            skipped.push(name.to_string());
            continue;
        }

        let mut state = ResponseState {
            now_secs: Some(pinned_ms / 1000),
            now_ms: Some(pinned_ms),
            ..Default::default()
        };
        let mut actual: Vec<Value> = Vec::new();
        for event in case["events"].as_array().expect("events") {
            actual.extend(translate_response(upstream, client, event, &mut state));
            // The recorder also replays the null flush after every event.
            actual.extend(translate_response(
                upstream,
                client,
                &Value::Null,
                &mut state,
            ));
        }

        let expected = &case["expected"];
        let mut diffs = Vec::new();
        json_diffs(expected, &Value::Array(actual.clone()), "$", &mut diffs);
        assert!(
            diffs.is_empty(),
            "case {name:?} ({upstream}->{client}) diverges from the JS recording:\n  {}",
            diffs.join("\n  ")
        );
        checked += 1;
    }

    assert!(checked > 0, "no case was actually compared");
    println!(
        "parity ok: {checked} case(s) matched, {} skipped (not ported yet): {:?}",
        skipped.len(),
        skipped
    );
}
