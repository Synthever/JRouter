# Design: JRouter Pure-Rust Translator Core (Opsi C — Milestone 1)

**Date:** 2026-11-30  
**Target Repo:** `/root/to-rust/JRouter` (deployed for testing at `https://jr-test.rkhyg.xyz`, isolated from production `/root/workspace/JRouter`)  
**Status:** Ready for User Approval (Builder Check Completed)

---

## 1. Intent & Why

After moving static model capability and thinking-pattern resolution into `rust/staticcapabilities-rs`, live `GET /v1/models` on `https://jr-test.rkhyg.xyz` improved from `17.5 RPS` (`p50 51.86 ms`) to `40.2 RPS` (`p50 23.32 ms`) — a **2.3x** HTTPS speedup — and in-process `bench-translator.mjs` improved **~3.8x**.

Re-profiling `node --import ./scripts/register-alias.mjs scripts/bench-translator.mjs 8` shows **`translateRequest` (`open-sse/translator/index.js:68`) still consumes ~82% of CPU time**:
- `openaiToGeminiBase` + `cleanJSONSchemaForAntigravity` + variants (`openaiToGeminiRequest`, `openaiToGeminiCLIRequest`, `openaiToAntigravityRequest`, `openaiToVertexRequest`): **~25%**
- `applyThinking` + JS↔Rust N-API crossing back into `staticcapabilities-rs`: **~20%**
- `openaiToKiroRequest` + `claudeToKiroRequest` + `canonicalizeKiroConversation` + `applyKiroSessionReplay`: **~16%**
- `openaiToClaudeRequest` + `prepareClaudeRequest`: **~7%**
- `captureSessionId` + `resolveSessionIdentity`: **~5%**

To push `/v1/chat/completions` request-processing latency down further without touching the Next.js dashboard UI or rewriting 300+ JS files at once, Opsi C builds a **pure-Rust core crate (`jrouter-core`)** wrapped by a thin **N-API adapter (`rust/translator-rs`)** inside the existing Next.js standalone server, while keeping the core crate dependency-free from Node/N-API so it can later be mounted directly into a standalone Axum `/v1/*` gateway.

---

## 2. Multi-Milestone Decomposition

Opsi C is broken into independent milestones (each with its own design/plan/verification):
- **Milestone 1 (this spec):** Pure-Rust `jrouter-core` + `rust/translator-rs` N-API bindings for `thinkingUnified`, request normalization concerns, and the hot request-side translators (Gemini/Vertex/Antigravity, Claude, Kiro).
- **Milestone 2 (future spec):** Streaming/response translation (`translateResponse`, `initState`, SSE chunk parsers) in `jrouter-core`.
- **Milestone 3 (future spec):** Optional split gateway service (Axum + Tokio serving `/v1/*`, `/v1beta/*`, `/codex/*` directly while Next.js serves `/dashboard` and `/api/*`).

---

## 3. Goals, Non-Goals, and Anti-Goals

### Goals
1. **Pure-Rust Core (`rust/jrouter-core`)**: Zero `napi` / `napi-derive` dependencies in `jrouter-core`; exposes clean Rust structs/functions callable by both N-API and a future Axum server.
2. **Coarse-Grained Boundary (1 crossing per `translateRequest` / `applyThinking`)**: Eliminate JS↔Rust↔JS↔Rust roundtrips by embedding static capability & thinking-pattern lookup directly inside `jrouter-core`, accepting optional pre-resolved runtime overrides when dynamic catalog/pin entries exist.
3. **100% Parity with Live JS Behavior**: Match the live JS translator behavior on all active `tests/translator/` and `tests/unit/` tests with **zero regressions** relative to `HEAD` (`RUST_ANYTHING_MODE=old`).
4. **Reversible & Standalone-Safe**: Keep `RUST_ANYTHING_MODE=old` / `rust-anything disable` instant rollback and ensure `scripts/copy-standalone-assets.mjs` ships compiled `.node` addons into `.next/standalone/rust/`.

### Non-Goals
- Porting `translateResponse` (SSE streaming) or `open-sse/executors/*` HTTP transport in Milestone 1.
- Porting low-frequency request translators (`openai-responses.js`, `openai-to-commandcode.js`, `openai-to-cursor.js`, `openai-to-ollama.js`, `antigravity-to-openai.js`, `gemini-to-openai.js`) in Milestone 1 — they remain in JS and still benefit from Rust `applyThinking` and `staticcapabilities-rs`.
- Fixing pre-existing upstream test drift unrelated to the Rust port (specifically, 9 tests in `tests/translator/claude-kiro-direct.test.js` that still assert top-level `out.systemPrompt` even though `claude-to-kiro.js` intentionally removed it to avoid Kiro `400 REQUEST_BODY_INVALID`).
- Modifying Next.js UI pages, SQLite schemas, OAuth flows, or production `/root/workspace/JRouter` / `/var/lib/9router`.

### Anti-Goals
- Re-introducing top-level `systemPrompt` in Kiro payloads just to satisfy stale assertions (would break live CodeWhisperer/Kiro with `400 REQUEST_BODY_INVALID`).
- Breaking runtime catalog overlays (`model-catalog.json`) or manual context/output pins (`model-limits-overrides.json`).
- Breaking JS caller expectations on mutation/non-JSON properties (`applyThinking` in-place mutation on `body`, `result._toolNameMap` as a real JS `Map`, non-enumerable `result._kiroUpstreamModel`, `credentials._clientSessionId` mutation).
- Allowing `rust-anything gate` or `tests/unit/combo-limits-override.test.js` source-contract checks to break.

---

## 4. Approaches Considered

| Approach | Summary | Trade-offs | Decision |
| --- | --- | --- | --- |
| **Opsi A: Pure N-API Port** | Port hot functions directly inside `rust/*-rs` N-API crates tied to `serde_json::Value` wire bindings. | Fast to start, but business logic stays coupled to `rust-anything` N-API shapes if we later split `/v1/*` into Axum. | Rejected |
| **Opsi B: Immediate Axum `/v1/*` Split** | Move `/v1/*` HTTP server, executors (~10k LOC), OAuth refresh, combos, and usage DB to Axum right now. | Maximum peak throughput, but high regression risk and huge scope before translators are even verified in Rust. | Rejected |
| **Opsi C: Hybrid Pure-Rust Core + N-API First** | Build pure-Rust `jrouter-core` + thin N-API wrapper `translator-rs` now; verify against existing Vitest/golden suite and live `jr-test.rkhyg.xyz`. | Immediate request-path speedup with low risk and zero throwaway code when/if Milestone 3 mounts `jrouter-core` in Axum. | **Selected** |

---

## 5. Architecture & Module Design

### 5.1 Cargo Workspace & `rust-anything` Facade Mapping *(Builder-Clarified Call)*
To satisfy both **pure-Rust core reuse** and **`rust-anything`'s 1-crate-per-1-JS-unit contract**:

1. **Cargo Workspace (`/root/to-rust/JRouter/rust/Cargo.toml`)**:
   - **`rust/jrouter-core`** (`rlib`, `#![forbid(unsafe_code)]`, zero `napi` deps):
     - `capabilities`: Consolidated static capability & thinking-pattern matcher + embedded static `PROVIDERS` metadata (`thinkingFormat`, `quirks.preserveCacheControl`, `quirks.cloakToolsOnOAuth`) + `codex` model `thinkingLevels`. Accepts optional `RuntimeCapOverrides`.
     - `thinking`: `strip_thinking_suffix`, `parse_suffix`, `extract_thinking`, `capture_thinking`, `apply_thinking` + `concerns/thinking.js` constants.
     - `concerns`: `tool_call` (`ensure_tool_call_ids`, `fix_missing_tool_responses`), `json` (`safe_parse_json`), `image` (`parse_data_uri`), `kiro_conversation` (`canonicalize_kiro_conversation`, `normalize_kiro_tool_specs`, `kiro_empty_user_content`), `kiro_replay` (pure LRU+TTL replay store behind a trait/struct).
     - `formats`: `openai` (`filter_to_openai_format`), `gemini` (`clean_json_schema_for_antigravity`, `convert_openai_content_to_parts`, `normalize_gemini_contents`, `extract_text_content`), `claude` (`prepare_claude_request`, `ensure_trailing_user_turn`, `adjust_max_tokens`, `cloak_claude_tools`).
     - `request`: `openai_to_gemini` (Base, standard Gemini, Gemini CLI, Antigravity CloudCode wrapper for Gemini/Claude, Vertex), `openai_to_claude` (incl. Antigravity variant), `claude_to_openai`, `openai_to_kiro`, `claude_to_kiro`.
     - `session`: `to_numeric_session_id`, `derive_session_id`, and pure identity helpers.
   - **`rust/translator-rs`** (`cdylib`, `napi-rs`, bound via `rust-anything`):
     - Bound **1:1** to a single JS facade module **`open-sse/translator/translatorHot.js`** (`"unit": "open-sse/translator/translatorHot.js"`), exporting:
       - `applyThinkingHot`
       - `captureThinkingHot`
       - `extractThinkingHot`
       - `parseSuffixHot`
       - `stripThinkingSuffixHot`
       - `cleanJSONSchemaForAntigravityHot`
       - `translateRequestHot`
       - `clearKiroReplayCacheHot`
     - Existing JS modules (`open-sse/translator/index.js`, `concerns/thinkingUnified.js`, `formats/gemini.js`, `utils/kiroSessionReplay.js`) delegate to `translatorHot.js`.
     - **Design call on direct exports:** Individual translator exports (`openaiToClaudeRequest`, `claudeToOpenAIRequest`, `openaiToKiroRequest`, `claudeToKiroRequest`, `prepareClaudeRequest`, `filterToOpenAIFormat`, `canonicalizeKiroConversation`) remain available as JS functions for direct unit-test callers in Milestone 1 unless routed through `translateRequest()` / `translatorHot.js`, except `applyThinking`, `captureThinking`, `extractThinking`, `parseSuffix`, `stripThinkingSuffix`, and `cleanJSONSchemaForAntigravity`, which delegate directly to `translatorHot.js` so direct callers also get the Rust path.
   - **`rust/staticcapabilities-rs`** & **`rust/match-pattern-rs`**: Kept intact and passing `rust-anything gate`.

### 5.2 JS ↔ Rust Data, Runtime State, Mutation & Determinism Boundaries *(Builder-Clarified Calls)*

1. **Runtime Capability & Catalog Overrides (`RuntimeCapContext`)**:
   - Before calling `applyThinkingHot` or `translateRequestHot`, `translatorHot.js` checks whether `globalThis.__9rCatalogSource` or `globalThis.__9rLimitOverrideSource` is installed.
   - If neither is installed (most unit tests), `runtimeCaps` is `null` and Rust resolves everything from its embedded `OnceLock` tables in one pass.
   - If installed and an entry exists for `(provider, cleanModel)`, JS passes only the resolved override fields (`modalities`, `catalogLimits`, `manualLimits`) inside `runtimeCtx` so Rust applies them in the exact JS precedence order.
2. **Thought Signatures (`thoughtSignatureStore.js`)**:
   - For Gemini/Gemini-CLI/Antigravity/Vertex targets, JS scans assistant `tool_calls` IDs and extracts any matching cached signatures via `getGeminiThoughtSignatureSync(callId, sessionId, model)` into `runtimeCtx.thoughtSignatures` (`Record<string, string>`). Rust never touches SQLite.
3. **Kiro Session Replay & `sessionManager.js` Ownership *(Design Call)***:
   - `open-sse/utils/sessionManager.js` (`assistantSessionStore`, `continuationStore`, `clearSessionStore()`) remains the single source of truth in JS because it is shared with Antigravity, Codex, Claude cloaking, and tested directly in `tests/unit/session-manager.test.js`. JS resolves `sessionIdentity` + `continuationId` once before calling `translateRequestHot` for Kiro targets.
   - `kiroSessionReplay` (`sessionStartStore` LRU+TTL cache, used only by `openai-to-kiro.js` and `claude-to-kiro.js`) lives inside `jrouter-core::concerns::kiro_replay` (wrapped by an in-Rust `OnceLock<Mutex<KiroReplayCache>>` in `translator-rs`) so Kiro message conversion, replay freezing, and `canonicalizeKiroConversation` run in **one crossing without JS deep-cloning**. `open-sse/utils/kiroSessionReplay.js` exports `clearKiroSessionReplayStore()`, which clears both the JS store (used when `RUST_ANYTHING_MODE=old`) and calls `clearKiroReplayCacheHot()` in Rust.
4. **Mutation & Non-JSON Return Contract *(Design Call)***:
   - **`applyThinking(targetFormat, model, body, provider, intent)`**: Must mutate `body` **in-place** and return `body` (required by `chatCore.js` and `thinking-unified.test.js`). The JS wrapper diffs/syncs the returned JSON object keys back onto the original `body` object (updating modified keys and deleting stripped keys).
   - **`translateRequest(...)`**: When `sourceFormat !== targetFormat` and routed through `translateRequestHot`, JS returns the translated object directly and restores:
     - `result._toolNameMap = new Map(out.toolNameEntries)` when non-empty (needed by `translateResponse` and deleted by `/api/translator/translate`).
     - Non-enumerable `Object.defineProperty(result, "_kiroUpstreamModel", { value: out.kiroUpstreamModel, enumerable: false })` for Kiro payloads (tested by `tests/unit/system-inject.test.js`).
     - `if (credentials && out.clientSessionId) credentials._clientSessionId = out.clientSessionId`.
     - If `reqLogger?.logOpenAIRequest` is provided on a 2-hop request, Rust returns `openaiIntermediate` alongside `body` so JS invokes `reqLogger.logOpenAIRequest(out.openaiIntermediate)`.
   - When `sourceFormat === targetFormat` (passthrough), JS retains its existing in-place `stripContentTypes` / `normalizeThinkingConfig` / `ensureToolCallIds` / `fixMissingToolResponses` + Rust `applyThinking` + `filterToOpenAIFormat`/`prepareClaudeRequest` behavior.
5. **Pair Routing Inside `open-sse/translator/index.js`**:
   - Covered in `translateRequestHot` (1 crossing for the full request pipeline): any `(sourceFormat, targetFormat)` pair within `{ openai, claude, gemini, gemini-cli, antigravity, vertex, kiro }` (including direct `claude:kiro` and `openai:antigravity`/`claude:antigravity`).
   - All other pairs (`openai-responses`, `commandcode`, `cursor`, `ollama`, `gemini:openai`, `antigravity:openai`) fall through to the existing JS step in `index.js` while still using Rust `applyThinkingHot`.
6. **Determinism / Clock & UUID Injection *(Design Call)***:
   - `jrouter-core` takes `entropy: Option<RequestEntropy>` (`now_iso: Option<String>`, `uuid_seed: Option<u64>`, `random_hex: Option<String>`).
   - In production (`entropy: None`), `jrouter-core` generates real timestamps (`std::time::SystemTime` formatted as UTC ISO-8601) and random UUIDs/hex (`uuid` / `getrandom`) internally with zero JS overhead.
   - During `rust-anything record` / `diff` and deterministic unit tests, `translatorHot.js` can pass deterministic `RequestEntropy` (e.g., seeded from `Date.now()` / `Math.random()` when `rust-anything --pin-clock` or deterministic test mode is active) so `rust-anything diff` verifies exact JSON equality without flaky timestamp/UUID mismatches.

### 5.3 Standalone Build & Static Table Sync
- Add `scripts/sync-rust-tables.mjs` to export `DEFAULT_CAPABILITIES`, `MODEL_CAPABILITIES`, `PROVIDER_CAPABILITIES`, `PATTERN_CAPABILITIES`, `COMMANDCODE_TEXT_ONLY`, `PATTERN_THINKING`, `PROVIDERS` metadata (`thinkingFormat`, `quirks`), `KIRO_*` constants, and `codex` `thinkingLevels` into `rust/jrouter-core/data/*.json`, plus a Vitest drift-check test verifying JS and Rust embedded JSON stay in sync.
- Update `scripts/copy-standalone-assets.mjs` to copy `rust/translator-rs/index.cjs` and `translator_rs.node` into `.next/standalone/rust/translator-rs/`, keeping the `process.cwd()` fallback when `import.meta.dirname` is `undefined` under webpack.

---

## 6. Verification Plan & Success Criteria

1. **Rust Gate (`rust-anything`)**:
   - `cargo test --workspace` passes with `#![forbid(unsafe_code)]` in `jrouter-core`.
   - `rust-anything record`, `diff`, `bench`, and `gate` pass on `rust/translator-rs` (plus existing `match-pattern-rs` and `staticcapabilities-rs`).
2. **Regression & Translator Test Gate (`tests/`)**:
   - All `tests/translator/*.test.js` suites pass with zero new failures compared to `HEAD` under `RUST_ANYTHING_MODE=old`.
   - Full `vitest run` baseline comparison: fix or supplement the host-path check (`tests/__baseline__/verify-no-regression.mjs` currently splits on `/app/`) by comparing full Vitest `--reporter=json` output on `HEAD` (`RUST_ANYTHING_MODE=old`) vs Milestone 1 (`RUST_ANYTHING_MODE=new`) and confirming **0 regressions** (any pre-existing `HEAD` failure such as the 9 stale `claude-kiro-direct.test.js` assertions is documented explicitly, never newly broken).
3. **Performance & Live Deployment (`https://jr-test.rkhyg.xyz`)**:
   - `scripts/bench-translator.mjs` improves substantially over the current ~813 iterations / 5s baseline (target: >= 1.5x–2.5x additional speedup on top of `staticcapabilities-rs`).
   - Standalone Next.js rebuilds cleanly, `jrouter-test.service` restarts cleanly on `127.0.0.1:20139`, and live `POST https://jr-test.rkhyg.xyz/api/translator/translate` + `GET /v1/models` pass end-to-end checks.

---

## 7. Left to the Builder (Implementation Details)
- Exact internal Rust module organization and typed vs `serde_json::Value` intermediate representations inside `jrouter-core` (preserving JS key-order / `preserve_order`, float formatting, and exact error behavior).
- Choice of JSON string vs `rust-anything` binary wire encoding for `translator-rs` N-API calls, validated via `rust-anything bench` on large multi-turn payloads.
- Exact `rust/translator-rs/test-inputs.jsonl` corpus construction from `tests/translator/` fixtures and `scripts/bench-translator.mjs` payloads.
