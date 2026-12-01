# JRouter Pure-Rust Translator Core (Opsi C — Milestone 1) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a pure-Rust translator core (`rust/jrouter-core`) and thin N-API bridge (`rust/translator-rs`) for `thinkingUnified`, `cleanJSONSchemaForAntigravity`, and hot request-side translators (`openai`/`claude`/`gemini`/`gemini-cli`/`antigravity`/`vertex`/`kiro`), wired into `/root/to-rust/JRouter` and verified live on `https://jr-test.rkhyg.xyz`.

**Architecture:** Consolidate static tables into `rust/jrouter-core` (zero `napi` dependencies, `#![forbid(unsafe_code)]`) inside a Cargo workspace at `rust/Cargo.toml`, expose a single `rust-anything`-managed N-API crate `rust/translator-rs` bound 1:1 to a new JS facade `open-sse/translator/translatorHot.js`, and pass only dynamic runtime deltas (`__9rCatalogSource`, `__9rLimitOverrideSource`, `thoughtSignatures`, Kiro `sessionIdentity`/`continuationId`) across the JS↔Rust boundary in one call per request.

**Tech Stack:** Rust (`edition = "2024"`, `serde`, `serde_json` with `preserve_order` + `float_roundtrip`, `regex`, `sha2`, `uuid`), `napi` / `napi-derive` v3, `rust-anything` v5.0.2, Node.js v26, Vitest v4, Next.js 16.4.6 standalone.

**Spec:** `docs/superpowers/specs/2026-11-30-rust-translator-core-design.md`

## Global Constraints

- Target repo is `/root/to-rust/JRouter` ONLY; never touch `/root/workspace/JRouter`, `/var/lib/9router`, or port `20128`.
- `rust/jrouter-core` MUST have zero `napi` / `napi-derive` dependencies and `#![forbid(unsafe_code)]`.
- No `unwrap()`, `expect()`, or `panic!()` in runtime paths of `jrouter-core` or `translator-rs/src/port.rs`.
- Existing `rust/match-pattern-rs` and `rust/staticcapabilities-rs` must continue to pass `rust-anything gate`.
- `open-sse/providers/capabilitiesData.js` and `open-sse/providers/pricing.js` remain JS-readable (source-contract tests such as `tests/unit/combo-limits-override.test.js` must keep passing).
- Match live JS behavior (`claude-to-kiro.js` intentionally omits top-level `systemPrompt`); verify **0 regressions** relative to `HEAD` (`RUST_ANYTHING_MODE=old`).
- Keep `RUST_ANYTHING_MODE=old` and `rust-anything disable` instant rollback intact.
- Webpack server bundles replace `import.meta.dirname` with `undefined`; any `.node` loader block must fall back to `path.join(process.cwd(), "rust/<crate>/index.cjs")` and `scripts/copy-standalone-assets.mjs` must copy all compiled crates into `.next/standalone/rust/`.

## Review Focus

1. **`applyThinking` in-place `body` mutation:** `chatCore.js` and `tests/translator/thinking-unified.test.js` rely on `applyThinking()` mutating `body` in-place (including deleting stripped keys like `reasoning_effort` or `thinking`) and often ignore the return value — pinned by an explicit in-place add/delete test in Task 7.
2. **Runtime capability & limit overrides (`__9rCatalogSource` / `__9rLimitOverrideSource`):** Dynamic pins (`model-limits-overrides.json`) and synced catalog limits/modalities must override static Rust tables inside `applyThinking` and `openaiToClaudeRequest` — pinned by a runtime-override parity test in Task 7.
3. **Kiro non-JSON return properties (`_kiroUpstreamModel`, `_toolNameMap`):** Callers expect `payload._kiroUpstreamModel` to be non-enumerable (`enumerable: false`) and `payload._toolNameMap` to be a real `Map` instance — pinned by descriptor/instance tests in Task 7.
4. **Kiro replay cache reset (`clearKiroSessionReplayStore`):** When Rust owns `KiroReplayCache`, calling JS `clearKiroSessionReplayStore()` must also clear Rust's cache so tests and sessions do not leak frozen first turns — pinned by a reset-parity test in Task 7.
5. **Antigravity JSON schema cleaning edge cases:** Empty `{}` schemas, `$defs`/`$ref` removal, `anyOf`/`oneOf`/`allOf` flattening, `required` pruning, and non-object/null inputs must match `cleanJSONSchemaForAntigravity` without panicking — pinned by unit tests in Task 3.

---

## File Structure Map

- `rust/Cargo.toml` — Cargo workspace manifest (`members = ["jrouter-core", "translator-rs", "match-pattern-rs", "staticcapabilities-rs"]`).
- `scripts/sync-rust-tables.mjs` — Exports static JS tables (`capabilitiesData.js`, `PROVIDERS`, `codex` levels, `kiroConstants.js`, `defaultThinkingSignature.js`, `appConstants.js`, `claudeCloaking` decoys) into `rust/jrouter-core/data/*.json`.
- `rust/jrouter-core/` — Pure-Rust library (`src/lib.rs`, `src/capabilities.rs`, `src/thinking.rs`, `src/concerns/{mod,tool_call,json,image,kiro_conversation,kiro_replay}.rs`, `src/formats/{mod,openai,gemini,claude,max_tokens}.rs`, `src/request/{mod,openai_to_gemini,openai_to_vertex,openai_to_claude,claude_to_openai,openai_to_kiro,claude_to_kiro}.rs`, `src/session.rs`, `src/translate.rs`, `data/*.json`).
- `open-sse/translator/translatorHot.js` — Single JS facade bound 1:1 to `rust/translator-rs` via `rust-anything`.
- `rust/translator-rs/` — `rust-anything` N-API crate delegating to `jrouter_core`.
- `open-sse/translator/concerns/thinkingUnified.js`, `open-sse/translator/formats/gemini.js`, `open-sse/utils/kiroSessionReplay.js`, `open-sse/translator/index.js` — Thin JS shims delegating to `translatorHot.js` (respecting `RUST_ANYTHING_MODE=old`).
- `scripts/copy-standalone-assets.mjs` — Copies `translator-rs` alongside `match-pattern-rs` and `staticcapabilities-rs` into `.next/standalone/rust/`.

---

### Task 1: Cargo Workspace, `jrouter-core` Crate & Static Table Sync

**Files:**
- Create: `rust/Cargo.toml`
- Create: `scripts/sync-rust-tables.mjs`
- Create: `rust/jrouter-core/Cargo.toml`
- Create: `rust/jrouter-core/src/lib.rs`
- Create: `rust/jrouter-core/src/capabilities.rs`
- Create: `rust/jrouter-core/data/.gitkeep` (populated by sync script)
- Test: `tests/unit/rust-tables-sync.test.js`

**Interfaces:**
- Consumes: `open-sse/providers/capabilitiesData.js`, `open-sse/providers/index.js`, `open-sse/config/providerModels.js`, `open-sse/config/kiroConstants.js`, `open-sse/config/defaultThinkingSignature.js`, `open-sse/config/appConstants.js`, `open-sse/utils/claudeCloaking.js`
- Produces:
  - `jrouter_core::capabilities::{RuntimeCapOverrides, resolve_static_capabilities, resolve_capabilities_with_overrides, match_thinking_pattern, get_thinking_levels, get_provider_thinking_format, preserve_cache_control, cloak_tools_on_oauth, is_gemini4_model}`
  - `jrouter_core::entropy::RequestEntropy` (`now_iso: Option<String>`, `uuid_seed: Option<u64>`, `random_hex: Option<String>`, `next_uuid(&mut self) -> String`, `now_iso(&self) -> String`)

- [ ] **Step 1: Write the failing drift-check test `tests/unit/rust-tables-sync.test.js`**

```js
import { describe, it, expect } from "vitest";
import { readFileSync, existsSync } from "node:fs";
import { DEFAULT_CAPABILITIES, PATTERN_THINKING } from "../../open-sse/providers/capabilitiesData.js";
import { PROVIDERS } from "../../open-sse/providers/index.js";

describe("rust table sync", () => {
  it("keeps jrouter-core embedded data in sync with JS tables", () => {
    const capsPath = new URL("../../rust/jrouter-core/data/capabilities.json", import.meta.url);
    const provPath = new URL("../../rust/jrouter-core/data/providers.json", import.meta.url);
    expect(existsSync(capsPath)).toBe(true);
    expect(existsSync(provPath)).toBe(true);
    const caps = JSON.parse(readFileSync(capsPath, "utf8"));
    const prov = JSON.parse(readFileSync(provPath, "utf8"));
    expect(caps.DEFAULT_CAPABILITIES).toEqual(DEFAULT_CAPABILITIES);
    expect(caps.PATTERN_THINKING).toEqual(PATTERN_THINKING);
    expect(prov.thinkingFormat.openai).toBe(PROVIDERS.openai?.thinkingFormat ?? null);
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cd /root/to-rust/JRouter/tests && npx vitest run unit/rust-tables-sync.test.js`
Expected: FAIL (`expected false to be true` for missing `capabilities.json`)

- [ ] **Step 3: Create `scripts/sync-rust-tables.mjs` and generate `rust/jrouter-core/data/*.json`**

Write `scripts/sync-rust-tables.mjs` exporting:
- `capabilities.json`: `{ DEFAULT_CAPABILITIES, MODEL_CAPABILITIES, PROVIDER_CAPABILITIES, PATTERN_CAPABILITIES, COMMANDCODE_TEXT_ONLY: [...COMMANDCODE_TEXT_ONLY], PATTERN_THINKING }`
- `providers.json`: `{ thinkingFormat: { [id]: p.thinkingFormat ?? null }, preserveCacheControl: { [id]: !!p.quirks?.preserveCacheControl }, cloakToolsOnOAuth: { [id]: !!p.quirks?.cloakToolsOnOAuth }, codexModelThinkingLevels: { [m.id]: m.thinkingLevels } }`
- `constants.json`: `{ DEFAULT_THINKING_AG_SIGNATURE, DEFAULT_THINKING_GEMINI_CLI_SIGNATURE, DEFAULT_THINKING_VERTEX_SIGNATURE, CLAUDE_SYSTEM_PROMPT, CLAUDE_TOOL_SUFFIX, CC_DECOY_TOOLS, CLAUDE_CLI_VERSION, KIRO_CONSTANTS }` (extracting `KIRO_AGENTIC_SYSTEM_PROMPT`, `KIRO_MODEL_MAP`, effort/thinking maps from `open-sse/config/kiroConstants.js`).

Run: `node --input-type=module /root/to-rust/JRouter/scripts/sync-rust-tables.mjs` (or with `--import ./scripts/register-alias.mjs`).

- [ ] **Step 4: Create `rust/Cargo.toml` workspace and `rust/jrouter-core` (`Cargo.toml`, `src/lib.rs`, `src/entropy.rs`, `src/capabilities.rs`)**

- `rust/Cargo.toml`: `resolver = "2"`, `members = ["jrouter-core", "match-pattern-rs", "staticcapabilities-rs"]`.
- `rust/jrouter-core/Cargo.toml`: `crate-type = ["rlib"]`, `edition = "2024"`, deps: `serde = { version = "1", features = ["derive"] }`, `serde_json = { version = "1", features = ["preserve_order", "float_roundtrip", "unbounded_depth"] }`, `regex = "1"`, `sha2 = "0.10"`, `uuid = { version = "1", features = ["v4"] }`. Zero `napi` deps.
- `rust/jrouter-core/src/lib.rs`: `#![forbid(unsafe_code)]`, module declarations.
- `rust/jrouter-core/src/capabilities.rs`: port `staticcapabilities-rs` lookup + add `resolve_capabilities_with_overrides(provider, model, overrides: Option<&RuntimeCapOverrides>)`, `get_thinking_levels(provider, model, caps, override_levels)`, `is_gemini4_model(model)`, and `PROVIDERS` metadata lookups. Include unit tests in `capabilities.rs` for `resolve_capabilities_with_overrides` and `get_thinking_levels`.

- [ ] **Step 5: Run Cargo tests and Vitest sync test**

Run: `cd /root/to-rust/JRouter/rust && cargo test -p jrouter-core && cargo clippy -p jrouter-core --all-targets -- -D warnings`
Run: `cd /root/to-rust/JRouter/tests && npx vitest run unit/rust-tables-sync.test.js`
Expected: PASS

- [ ] **Step 6: Commit**

```bash
git add rust/Cargo.toml rust/jrouter-core scripts/sync-rust-tables.mjs tests/unit/rust-tables-sync.test.js
git commit -m "feat(rust): scaffold jrouter-core workspace and static table sync"
```

---

### Task 2: `jrouter-core::thinking`, `concerns::{tool_call,json,image}`, and `formats::{openai,max_tokens}`

**Files:**
- Create: `rust/jrouter-core/src/thinking.rs`
- Create: `rust/jrouter-core/src/concerns/mod.rs`
- Create: `rust/jrouter-core/src/concerns/tool_call.rs`
- Create: `rust/jrouter-core/src/concerns/json.rs`
- Create: `rust/jrouter-core/src/concerns/image.rs`
- Create: `rust/jrouter-core/src/formats/mod.rs`
- Create: `rust/jrouter-core/src/formats/openai.rs`
- Create: `rust/jrouter-core/src/formats/max_tokens.rs`
- Modify: `rust/jrouter-core/src/lib.rs`

**Interfaces:**
- Consumes: `jrouter_core::capabilities::*`, `jrouter_core::entropy::RequestEntropy`
- Produces:
  - `jrouter_core::thinking::{ThinkingConfig, strip_thinking_suffix, parse_suffix, extract_thinking, capture_thinking, apply_thinking}`
  - `jrouter_core::concerns::tool_call::{ensure_tool_call_ids, fix_missing_tool_responses}`
  - `jrouter_core::concerns::json::safe_parse_json`
  - `jrouter_core::concerns::image::parse_data_uri`
  - `jrouter_core::formats::openai::filter_to_openai_format`
  - `jrouter_core::formats::max_tokens::adjust_max_tokens`

- [ ] **Step 1: Write failing Rust unit tests in `thinking.rs`, `tool_call.rs`, and `openai.rs`**

Cover:
- `parse_suffix`: `"claude-sonnet-4.6(high)"`, `"model(8192)"`, `"model(off)"`, `"model(ultra)"`, `"model(unknown)"`
- `extract_thinking` / `capture_thinking`: `output_config.effort`, `reasoning_effort`, `reasoning.summary` -> `display: "summarized"`, `thinking: { type: "enabled", budget_tokens: 2048 }`, `thinkingConfig` (top-level / `generationConfig` / `request.generationConfig`), `enable_thinking`
- `apply_thinking`: `claude-adaptive` (`display` preservation, `xhigh` clamp), `claude-budget`, `gemini-level` (`minimal` clamp on Gemini 4 + `maxOutputTokens` floor), `gemini-budget`, `zai` (`thinkingEffortSupported` gate), `deepseek`, `openai-responses` (no top-level `reasoning_effort`, `summary: "auto"`), non-reasoning model stripping all thinking fields
- `ensure_tool_call_ids` & `fix_missing_tool_responses`: missing `id` generation + orphaned `tool_calls` getting synthetic `role: "tool"` messages
- `filter_to_openai_format`: `developer -> system`, stripping `thinking` / `redacted_thinking` / `signature` / `cache_control` (respecting `preserve_cache_control`), flattening Claude & Gemini tool definitions, normalizing `tool_choice`.

- [ ] **Step 2: Run Cargo test to verify tests fail (unimplemented)**

Run: `cd /root/to-rust/JRouter/rust && cargo test -p jrouter-core`
Expected: FAIL (compile error / unimplemented)

- [ ] **Step 3: Implement `thinking.rs`, `concerns/{tool_call,json,image}.rs`, and `formats/{openai,max_tokens}.rs`**

Match `open-sse/translator/concerns/{thinking.js,thinkingUnified.js,toolCall.js,json.js,image.js}` and `open-sse/translator/formats/{openai.js,maxTokens.js}` line-for-line in behavior (including exact key removal and `Value::Number` coercion edge cases).

- [ ] **Step 4: Run Cargo tests & clippy**

Run: `cd /root/to-rust/JRouter/rust && cargo test -p jrouter-core && cargo clippy -p jrouter-core --all-targets -- -D warnings`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add rust/jrouter-core/src
git commit -m "feat(rust): port thinkingUnified, toolCall, and OpenAI format concerns"
```

---

### Task 3: `jrouter-core::formats::gemini`, `session`, and `request::{openai_to_gemini, openai_to_vertex}`

**Files:**
- Create: `rust/jrouter-core/src/session.rs`
- Create: `rust/jrouter-core/src/formats/gemini.rs`
- Create: `rust/jrouter-core/src/request/mod.rs`
- Create: `rust/jrouter-core/src/request/openai_to_gemini.rs`
- Create: `rust/jrouter-core/src/request/openai_to_vertex.rs`
- Modify: `rust/jrouter-core/src/lib.rs`, `rust/jrouter-core/src/formats/mod.rs`

**Interfaces:**
- Consumes: `jrouter_core::capabilities::is_gemini4_model`, `jrouter_core::concerns::{json,image}`, `jrouter_core::entropy::RequestEntropy`
- Produces:
  - `jrouter_core::session::{to_numeric_session_id, derive_session_id, extract_client_session_id, resolve_session_id}`
  - `jrouter_core::formats::gemini::{clean_json_schema_for_antigravity, convert_openai_content_to_parts, normalize_gemini_contents, extract_text_content}`
  - `jrouter_core::request::openai_to_gemini::{openai_to_gemini_request, openai_to_gemini_cli_request, openai_to_antigravity_request}`
  - `jrouter_core::request::openai_to_vertex::openai_to_vertex_request`

- [ ] **Step 1: Write failing Rust unit tests in `formats/gemini.rs`, `openai_to_gemini.rs`, and `openai_to_vertex.rs`**

Include **Review Focus #5** tests:
- `clean_json_schema_for_antigravity`: empty `{}` -> `{ type: "object", properties: { reason: ... }, required: ["reason"] }`, nested `anyOf`/`oneOf`/`allOf` flattening, `const` -> `enum`, `prefixItems` -> `items`, `UNSUPPORTED_SCHEMA_CONSTRAINTS` deep removal, `required` pruning against `properties`, non-object/null passthrough without panic.
- `openai_to_gemini_request`: duplicate `tool_call_id` uniquifier (`call_1`, `call_1-2`), Gemini 4 sampling param stripping, `thoughtSignatures` map lookup + fallback to default signature.
- `openai_to_antigravity_request`: CloudCode `{ project, model, userAgent: "antigravity", requestId, request }` envelope (and omission of `requestType` / `safetySettings`), Claude-on-Antigravity variant (`wrapInCloudCodeEnvelopeForClaude`), `VALIDATED` `toolConfig` when tools exist.
- `openai_to_vertex_request`: replaces `thoughtSignature` with `DEFAULT_THINKING_VERTEX_SIGNATURE` and strips `functionCall.id` / `functionResponse.id`.

- [ ] **Step 2: Run Cargo test to verify it fails**

Run: `cd /root/to-rust/JRouter/rust && cargo test -p jrouter-core`
Expected: FAIL

- [ ] **Step 3: Implement `session.rs`, `formats/gemini.rs`, `request/openai_to_gemini.rs`, `request/openai_to_vertex.rs`**

Match `open-sse/utils/sessionManager.js` (deterministic hashing + client session extraction), `open-sse/translator/formats/gemini.js`, `open-sse/translator/request/openai-to-gemini.js`, and `open-sse/translator/request/openai-to-vertex.js` exactly. Note: `openai_to_antigravity_request` delegates Claude-target requests to `openai_to_claude_for_antigravity` (can stub/wire cleanly with Task 4).

- [ ] **Step 4: Run Cargo tests & clippy**

Run: `cd /root/to-rust/JRouter/rust && cargo test -p jrouter-core && cargo clippy -p jrouter-core --all-targets -- -D warnings`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add rust/jrouter-core/src
git commit -m "feat(rust): port Gemini schema cleaner, OpenAI->Gemini/Antigravity/Vertex, and session helpers"
```

---

### Task 4: `jrouter-core::formats::claude` & `request::{openai_to_claude, claude_to_openai}`

**Files:**
- Create: `rust/jrouter-core/src/formats/claude.rs`
- Create: `rust/jrouter-core/src/request/openai_to_claude.rs`
- Create: `rust/jrouter-core/src/request/claude_to_openai.rs`
- Modify: `rust/jrouter-core/src/formats/mod.rs`, `rust/jrouter-core/src/request/mod.rs`, `rust/jrouter-core/src/request/openai_to_gemini.rs` (wire Claude-on-Antigravity)

**Interfaces:**
- Consumes: `jrouter_core::capabilities::resolve_capabilities_with_overrides`, `jrouter_core::formats::max_tokens::adjust_max_tokens`, `jrouter_core::concerns::{json,image}`, `jrouter_core::entropy::RequestEntropy`
- Produces:
  - `jrouter_core::formats::claude::{prepare_claude_request, ensure_trailing_user_turn, cloak_claude_tools}`
  - `jrouter_core::request::openai_to_claude::{openai_to_claude_request, openai_to_claude_for_antigravity}`
  - `jrouter_core::request::claude_to_openai::claude_to_openai_request`

- [ ] **Step 1: Write failing Rust unit tests in `formats/claude.rs`, `openai_to_claude.rs`, and `claude_to_openai.rs`**

Cover:
- `openai_to_claude_request`: `modelCeiling` lookup, `tool_result` separation into standalone `user` turns, `tool_choice` mapping (`required` -> `any`, forced function -> `{ type: "tool", name }`), system prompt extraction.
- `prepare_claude_request` + `ensure_trailing_user_turn`: billing header + `CLAUDE_SYSTEM_PROMPT` injection for Claude Code / OAuth tokens, fake `metadata.user_id` generation using `RequestEntropy`, `cache_control` placement, trailing assistant prefill vs emptied turn fix.
- `cloak_claude_tools`: renames client tools with `_ide` suffix, preserves built-in tools carrying `type`, appends `CC_DECOY_TOOLS`, updates `tool_use` blocks & forced `tool_choice`, and returns `Vec<(String, String)>` entries.
- `claude_to_openai_request`: extracts text/thinking/tool_use/tool_result blocks back to OpenAI messages, system flattening, tool/tool_choice conversion.

- [ ] **Step 2: Run Cargo test to verify it fails**

Run: `cd /root/to-rust/JRouter/rust && cargo test -p jrouter-core`
Expected: FAIL

- [ ] **Step 3: Implement `formats/claude.rs`, `request/openai_to_claude.rs`, `request/claude_to_openai.rs` and connect `openai_to_claude_for_antigravity` in `openai_to_gemini.rs`**

Inspect full `open-sse/translator/formats/claude.js`, `open-sse/translator/request/claude-to-openai.js`, and `open-sse/utils/claudeCloaking.js` before coding so every edge case (cache breakpoints, context window limits, billing hash `cch`, fake user_id JSON format) matches JS exactly.

- [ ] **Step 4: Run Cargo tests & clippy**

Run: `cd /root/to-rust/JRouter/rust && cargo test -p jrouter-core && cargo clippy -p jrouter-core --all-targets -- -D warnings`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add rust/jrouter-core/src
git commit -m "feat(rust): port Claude request/format translators and tool cloaking"
```

---

### Task 5: `jrouter-core::concerns::{kiro_conversation, kiro_replay}` & `request::{openai_to_kiro, claude_to_kiro}`

**Files:**
- Create: `rust/jrouter-core/src/concerns/kiro_conversation.rs`
- Create: `rust/jrouter-core/src/concerns/kiro_replay.rs`
- Create: `rust/jrouter-core/src/request/openai_to_kiro.rs`
- Create: `rust/jrouter-core/src/request/claude_to_kiro.rs`
- Modify: `rust/jrouter-core/src/concerns/mod.rs`, `rust/jrouter-core/src/request/mod.rs`

**Interfaces:**
- Consumes: `jrouter_core::concerns::image::parse_data_uri`, `jrouter_core::entropy::RequestEntropy`
- Produces:
  - `jrouter_core::concerns::kiro_conversation::{normalize_kiro_tool_specs, canonicalize_kiro_conversation, kiro_empty_user_content}`
  - `jrouter_core::concerns::kiro_replay::{KiroReplayCache, KiroReplayInput, KiroReplayOutput}`
  - `jrouter_core::request::openai_to_kiro::openai_to_kiro_request`
  - `jrouter_core::request::claude_to_kiro::claude_to_kiro_request`

- [ ] **Step 1: Write failing Rust unit tests in `kiro_conversation.rs`, `kiro_replay.rs`, `openai_to_kiro.rs`, and `claude_to_kiro.rs`**

Cover:
- `normalize_kiro_tool_specs` (`mcp__a__b` -> `mcp_a_b`, reverse `nameMap`, description truncation/fallback) & `canonicalize_kiro_conversation` (orphaned `tool_result` folding, unpaired `tool_use` second-chance repair, invalid-conversation `valid: false` return).
- `KiroReplayCache`: first-turn freeze, second-turn replay reuse (`history[0]` matches frozen msg0), `clear()` clears stored turns.
- `openai_to_kiro_request` & `claude_to_kiro_request`: omits top-level `systemPrompt` (matching live JS), injects `thinkingBudget` / `KIRO_AGENTIC_SYSTEM_PROMPT` into `contentPrefix`, respects `authMethod` (`api_key`/`idc`/`external_idp` vs OAuth `profileArn`), returns `kiroUpstreamModel` and `toolNameEntries`.

- [ ] **Step 2: Run Cargo test to verify it fails**

Run: `cd /root/to-rust/JRouter/rust && cargo test -p jrouter-core`
Expected: FAIL

- [ ] **Step 3: Implement `kiro_conversation.rs`, `kiro_replay.rs`, `openai_to_kiro.rs`, `claude_to_kiro.rs`**

Read `open-sse/translator/concerns/kiroConversation.js`, `open-sse/utils/kiroSessionReplay.js`, `open-sse/config/kiroConstants.js`, and `open-sse/translator/request/claude-to-kiro.js` in full before implementing to preserve every guard and error taxonomy string.

- [ ] **Step 4: Run Cargo tests & clippy**

Run: `cd /root/to-rust/JRouter/rust && cargo test -p jrouter-core && cargo clippy -p jrouter-core --all-targets -- -D warnings`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add rust/jrouter-core/src
git commit -m "feat(rust): port Kiro conversation canonicalizer, replay cache, and request translators"
```

---

### Task 6: `jrouter-core::translate` Orchestrator & `rust/translator-rs` (`rust-anything` Bridge + Gate)

**Files:**
- Create: `rust/jrouter-core/src/translate.rs`
- Modify: `rust/jrouter-core/src/lib.rs`
- Create: `open-sse/translator/translatorHot.js`
- Create (via `rust-anything bridge`): `rust/translator-rs/*`
- Modify: `rust/Cargo.toml` (add `"translator-rs"` to workspace members)
- Modify: `rust/translator-rs/Cargo.toml`, `rust/translator-rs/src/port.rs`

**Interfaces:**
- Consumes: All `jrouter_core` modules from Tasks 1–5
- Produces:
  - `jrouter_core::translate::{TranslateHotInput, TranslateHotOutput, translate_request_hot}`
  - `open-sse/translator/translatorHot.js` exports: `applyThinkingHot`, `captureThinkingHot`, `extractThinkingHot`, `parseSuffixHot`, `stripThinkingSuffixHot`, `cleanJSONSchemaForAntigravityHot`, `translateRequestHot`, `clearKiroReplayCacheHot`
  - `rust/translator-rs` N-API addon passing `rust-anything gate`

- [ ] **Step 1: Write `jrouter_core::translate::translate_request_hot` unit tests in `rust/jrouter-core/src/translate.rs`**

Cover:
- `stripContentTypes` (`image`, `audio`), `normalizeThinkingConfig`, `ensureToolCallIds`, `fixMissingToolResponses` (skipped when `target_format == "kiro"`), `captureThinking`, `captureSessionId`, direct route (`claude:kiro`) vs 2-hop (`claude -> openai -> gemini`), `applyThinking` (skipped for `claude:kiro` / `openai:kiro`), `filterToOpenAIFormat` (`preserveCacheControl`), `prepareClaudeRequest` + `ensureTrailingUserTurn`, `cloakClaudeTools` (`sk-ant-oat` check), and `openaiIntermediate` population when `capture_openai_intermediate == true`.

- [ ] **Step 2: Implement `jrouter_core::translate::translate_request_hot` and run `cargo test -p jrouter-core`**

Run: `cd /root/to-rust/JRouter/rust && cargo test -p jrouter-core && cargo clippy -p jrouter-core --all-targets -- -D warnings`
Expected: PASS

- [ ] **Step 3: Create JS facade `open-sse/translator/translatorHot.js` and bridge `rust/translator-rs`**

- `open-sse/translator/translatorHot.js` implements the pure JS fallback behavior for all 8 exported functions (calling the underlying JS implementations cleanly and returning plain JSON-serializable objects, e.g., `translateRequestHot(input)` returning `{ body, clientSessionId, toolNameEntries, kiroUpstreamModel, openaiIntermediate }` and `applyThinkingHot(targetFormat, model, body, provider, intent, runtimeCaps)` returning the updated body object).
- Bridge with: `cd /root/to-rust/JRouter && rust-anything bridge . open-sse/translator/translatorHot.js`
- Add `translator-rs` to `rust/Cargo.toml` workspace members and add `jrouter-core = { path = "../jrouter-core" }` to `rust/translator-rs/Cargo.toml`.

- [ ] **Step 4: Implement `rust/translator-rs/src/port.rs`, build input corpus from `tests/translator/` + `scripts/bench-translator.mjs`, and pass `record`/`build`/`diff`/`bench`/`gate`**

- Implement the 8 `pub fn` entrypoints in `rust/translator-rs/src/port.rs` delegating to `jrouter_core` (plus a `OnceLock<Mutex<KiroReplayCache>>` for Kiro replay).
- Write `rust/translator-rs/test-inputs.jsonl` covering all 36 format pairs from `scripts/bench-translator.mjs`, thinking edge cases, Antigravity schema cleaning, Claude cloaking, and Kiro replay turns.
- Run:
  - `cd /root/to-rust/JRouter && cargo fmt --manifest-path rust/translator-rs/Cargo.toml`
  - `rust-anything record rust/translator-rs --inputs rust/translator-rs/test-inputs.jsonl --pin-clock`
  - `rust-anything build rust/translator-rs`
  - `rust-anything diff rust/translator-rs`
  - `rust-anything bench rust/translator-rs`
  - `rust-anything gate rust/translator-rs`
  - `rust-anything enable rust/translator-rs`
  - Re-patch `open-sse/translator/translatorHot.js` loader block with the `process.cwd()` fallback for webpack (`import.meta.dirname ? ... : path.join(p.cwd(), "rust/translator-rs/index.cjs")`), re-run `rust-anything record` + `rust-anything gate rust/translator-rs` (and verify `match-pattern-rs` & `staticcapabilities-rs` gates still pass).

- [ ] **Step 5: Commit**

```bash
git add rust/Cargo.toml rust/jrouter-core rust/translator-rs open-sse/translator/translatorHot.js
git commit -m "feat(rust): bridge translator-rs N-API crate over jrouter-core and pass gate"
```

---

### Task 7: Wire JS Modules & Full Vitest Regression Verification

**Files:**
- Modify: `open-sse/translator/concerns/thinkingUnified.js`
- Modify: `open-sse/translator/formats/gemini.js`
- Modify: `open-sse/utils/kiroSessionReplay.js`
- Modify: `open-sse/translator/index.js`
- Create: `tests/unit/rust-translator-contracts.test.js`

**Interfaces:**
- Consumes: `open-sse/translator/translatorHot.js`
- Produces: Transparent Rust-accelerated `thinkingUnified`, `cleanJSONSchemaForAntigravity`, `clearKiroSessionReplayStore`, and `translateRequest` preserving all JS mutation/Map/non-enumerable invariants.

- [ ] **Step 1: Write failing contract tests in `tests/unit/rust-translator-contracts.test.js` covering Review Focus #1–#4**

Assert:
1. **Review Focus #1 (In-place mutation):** Calling `applyThinking("openai", "gpt-5.1", body)` deletes `body.thinking` and sets `body.reasoning_effort` directly on the passed `body` reference even when the return value is ignored.
2. **Review Focus #2 (Runtime overrides):** Calling `setLimitOverrideSource({ getLimits: () => ({ contextWindow: 123456, maxOutput: 4321 }) })` alters `applyThinking` / `translateRequest` output (e.g., `openaiToClaude` `max_tokens` clamp and Gemini output floor) while `RUST_ANYTHING_MODE=new` is active.
3. **Review Focus #3 (Kiro properties):** `translateRequest(FORMATS.CLAUDE, FORMATS.KIRO, "claude-sonnet-4.5", ...)` sets `Object.getOwnPropertyDescriptor(out, "_kiroUpstreamModel")?.enumerable === false` and `out._toolNameMap instanceof Map` when tool names are sanitized.
4. **Review Focus #4 (Kiro replay cache clear):** Calling `clearKiroSessionReplayStore()` clears frozen replay state across subsequent `translateRequest(..., FORMATS.KIRO, ...)` calls.

- [ ] **Step 2: Run the new contract test (before full wiring) to verify baseline / failure behavior**

Run: `cd /root/to-rust/JRouter/tests && npx vitest run unit/rust-translator-contracts.test.js`

- [ ] **Step 3: Wire `thinkingUnified.js`, `formats/gemini.js`, `kiroSessionReplay.js`, and `translator/index.js` to `translatorHot.js`**

- `thinkingUnified.js`: route `stripThinkingSuffix`, `parseSuffix`, `extractThinking`, `captureThinking`, `applyThinking` through `translatorHot.js` when `RUST_ANYTHING_MODE !== "old"` (syncing returned object keys back onto `body` in-place for `applyThinking`, passing `RuntimeCapContext` if catalog/limit sources exist).
- `formats/gemini.js`: route `cleanJSONSchemaForAntigravity` through `cleanJSONSchemaForAntigravityHot` (syncing mutated schema object in-place if callers ignore return value).
- `kiroSessionReplay.js`: `clearKiroSessionReplayStore()` clears JS `sessionStartStore` AND calls `clearKiroReplayCacheHot()`.
- `translator/index.js`: for hot format pairs `{ openai, claude, gemini, gemini-cli, antigravity, vertex, kiro }` where `sourceFormat !== targetFormat`, resolve `RuntimeCapContext`, `thoughtSignatures` (for Gemini/Antigravity/Vertex targets), and Kiro `sessionIdentity`/`continuationId`, call `translateRequestHot`, restore `_toolNameMap` (`Map`), non-enumerable `_kiroUpstreamModel`, `credentials._clientSessionId`, and invoke `reqLogger?.logOpenAIRequest?.(out.openaiIntermediate)`. Keep `RUST_ANYTHING_MODE=old` and non-hot pairs on the original JS path.

- [ ] **Step 4: Run `rust-anything` gates, contract tests, translator suite, and full `old` vs `new` Vitest regression diff**

Run:
- `cd /root/to-rust/JRouter/tests && RUST_ANYTHING_MODE=new npx vitest run unit/rust-translator-contracts.test.js`
- `cd /root/to-rust/JRouter/tests && RUST_ANYTHING_MODE=new npx vitest run translator/`
- Compare full `npx vitest run --reporter=json` output under `RUST_ANYTHING_MODE=old` vs `RUST_ANYTHING_MODE=new` (confirm **0 new failures**; all `HEAD` passes remain passing).
- Re-run `rust-anything gate` on `rust/match-pattern-rs`, `rust/staticcapabilities-rs`, and `rust/translator-rs`.

- [ ] **Step 5: Commit**

```bash
git add open-sse/translator/concerns/thinkingUnified.js open-sse/translator/formats/gemini.js open-sse/utils/kiroSessionReplay.js open-sse/translator/index.js tests/unit/rust-translator-contracts.test.js
git commit -m "feat(translator): wire hot request translation and thinkingUnified to Rust core"
```

---

### Task 8: Standalone Next.js Build, `jr-test.rkhyg.xyz` Deployment & Benchmark

**Files:**
- Modify: `scripts/copy-standalone-assets.mjs`

**Interfaces:**
- Consumes: `rust/{match-pattern-rs,staticcapabilities-rs,translator-rs}` compiled `.node` addons
- Produces: Updated `.next/standalone` bundle running on `jrouter-test.service` (`https://jr-test.rkhyg.xyz`)

- [ ] **Step 1: Add `"translator-rs"` to `scripts/copy-standalone-assets.mjs`**

Update the crate array in `scripts/copy-standalone-assets.mjs` from `["match-pattern-rs", "staticcapabilities-rs"]` to `["match-pattern-rs", "staticcapabilities-rs", "translator-rs"]`.

- [ ] **Step 2: Run in-process benchmark (`old` vs `new`)**

Run:
- `cd /root/to-rust/JRouter && RUST_ANYTHING_MODE=old node --import ./scripts/register-alias.mjs scripts/bench-translator.mjs 5`
- `cd /root/to-rust/JRouter && RUST_ANYTHING_MODE=new node --import ./scripts/register-alias.mjs scripts/bench-translator.mjs 5`
Expected: `RUST_ANYTHING_MODE=new` significantly exceeds the previous `~813 iterations / 5s` baseline.

- [ ] **Step 3: Rebuild standalone Next.js and restart `jrouter-test.service`**

Run:
- `cd /root/to-rust/JRouter && DATA_DIR=/var/lib/9router-test npm run build`
- `ls -la /root/to-rust/JRouter/.next/standalone/rust/translator-rs`
- `systemctl restart jrouter-test.service && sleep 3 && systemctl status jrouter-test.service --no-pager -n 15`

- [ ] **Step 4: Verify live `https://jr-test.rkhyg.xyz` & neighbour `jr.rkhyg.xyz`**

Run live checks (matching `edge-hosting-synth-agent` hygiene):
- `https://jr-test.rkhyg.xyz/api/health` -> `200`
- `https://jr-test.rkhyg.xyz/login` -> `200`
- `https://jr-test.rkhyg.xyz/v1/models` (with `jr-test` API key) -> `200` (`25` models, `10,835` bytes) + measure RPS/p50
- `https://jr.rkhyg.xyz/api/health` -> `200` (neighbour untouched)

- [ ] **Step 5: Commit**

```bash
git add scripts/copy-standalone-assets.mjs
git commit -m "build(standalone): include translator-rs native addon in standalone output"
```
