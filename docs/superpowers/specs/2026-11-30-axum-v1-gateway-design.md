# Design: JRouter Axum `/v1/*` Gateway & Pure-Rust Response Core (Opsi 2 — Milestone 2 + 3)

**Date:** 2026-11-30  
**Target Repo:** `/root/to-rust/JRouter` (isolated test environment: `DATA_DIR=/var/lib/9router-test`, Next.js `127.0.0.1:20139`, domain `https://jr-test.rkhyg.xyz`)  
**Production Guard:** Never touch `/root/workspace/JRouter`, `/var/lib/9router`, or port `20128`.  
**Status:** Proposed for User Approval

---

## 1. Reality Check & Why This Next Step

1. **Measured Milestone 1 findings:**
   - Moving capability resolution to Rust (`staticcapabilities-rs`) boosted `GET /v1/models` on `jr-test.rkhyg.xyz` from `17.5 RPS` to `32.6–43.4 RPS`, yet p50 remains **~26 ms (`c=1`) / ~75 ms (`c=4`)** due to Next.js App Router, JS DB queries, and JSON marshaling.
   - Calling `jrouter-core` via N-API (`translator-rs`) regressed `bench-translator.mjs` (`5,580` vs `29,268` translations / 5s) because marshaling full `messages[]` + `tools[]` payloads across Node↔Rust costs more than V8's in-heap JS objects.
   - Porting `translateResponse` (which runs per SSE chunk) over N-API would repeat that overhead.
2. **Expected change:**
   - Moving `/v1/*` ingress into an **Axum HTTP gateway (`rust/jrouter-gateway` on `127.0.0.1:20140`)** backed directly by **`jrouter-core`** (zero N-API boundary, zero Node GC) cuts `GET /v1/models` from `~26–75 ms` down to `< 5 ms` server-side and unlocks native Rust execution for `translateRequest` + `translateResponse` SSE streaming on `/v1/chat/completions` and `/v1/messages`.

---

## 2. Coexistence Shape & Cutover Slices

### Architecture (Strangler Sidecar Behind Caddy)
```
https://jr-test.rkhyg.xyz (Caddy)
  ├── /v1/*, /v1beta/*  ──▶  rust/jrouter-gateway (Axum, 127.0.0.1:20140)
  │                             ├── Native Rust handlers (ported slices)
  │                             └── HTTP reverse-proxy fallback ──▶ Next.js (127.0.0.1:20139)
  └── /dashboard, /api/*, /login, /_next/*  ──▶ Next.js (127.0.0.1:20139) directly
```

- **Frontend / Dashboard:** 100% untouched (`Next.js :20139`).
- **Instant rollback:** Point Caddy `/v1/*` back to `127.0.0.1:20139` (zero DB migration, zero code change).

### Two Ordered Slices

#### Slice A — Axum Gateway Skeleton + Native `GET /v1/models` (Fast Read-Only Win)
1. **New crate `rust/jrouter-gateway`** (Axum 0.8 + Tokio + `sqlx` SQLite read-only pool + `reqwest` fallback client + `jrouter-core` direct dep).
2. **SQLite Read-Only Pool (`PRAGMA query_only = ON`)** on `/var/lib/9router-test/db/data.sqlite` (single-writer rule: Next.js remains the sole owner of DB writes; gateway caches parsed static registries + refreshes DB snapshot on short TTL / file mtime or SQLite read).
3. **Auth & Policy Parity:** Port `extractClientApiKey`, `isValidApiKey`, `getKeyAccessContext`, `filterModelsListForKey`, and `filterCatalogModels` (`apiKeys`, `combos`, `providerConnections`, `kv` overrides/aliases/disabled/custom models).
4. **Native `GET /v1/models` (+ `OPTIONS /v1/models`):** Uses `jrouter-core::capabilities` directly (zero N-API), matching JSON shape (`id`, `object`, `owned_by`, `capabilities`, `context_length`, `max_completion_tokens`) against the live Next.js `GET /v1/models` parity oracle.
   - Note: Providers with `LIVE_MODEL_RESOLVERS` (`cursor`, `zed` without `enabledModels`) either proxy to `:20139` or reuse cached live models in `kv` / optional async fetcher, guaranteeing parity.
5. **Fallback Proxy:** Any other `/v1/*` or `/v1beta/*` route streams transparently to `127.0.0.1:20139` (including SSE `flush_interval` passthrough).
6. **Deploy & Benchmark:** Systemd unit `jrouter-test-gateway.service` on `:20140`, Caddy `/v1/*` + `/v1beta/*` on `jr-test.rkhyg.xyz` routed to `:20140`, parity diff against Next.js `:20139`, and live `GET /v1/models` benchmark (`jr-test.rkhyg.xyz` vs `jr.rkhyg.xyz`).

#### Slice B — Pure-Rust `jrouter-core::response` (Milestone 2) + Native Hot-Path `POST /v1/chat/completions` & `/v1/messages`
1. **`jrouter-core::response` (Milestone 2, pure Rust `#![forbid(unsafe_code)]`):**
   - Port stateful SSE + non-stream response translators (`initState` + chunk translator + flush):
     - `claude_to_openai`
     - `gemini_to_openai`
     - `openai_to_claude`
     - `openai_to_antigravity`
     - `kiro_to_openai` & `kiro_to_claude`
     - `openai_responses`
   - Verify 100% parity against `tests/translator/` response tests/snapshots.
2. **Native Inference Hot-Path in `jrouter-gateway`:**
   - Handles `POST /v1/chat/completions` and `POST /v1/messages` natively using `jrouter-core::translate_request_hot` + `reqwest` streaming + `jrouter-core::response` SSE stream transformation for standard direct/combo-fallback requests.
   - **Coexistence guards (Phase 4):**
     - **Single Token-Refresh Owner:** Gateway never writes OAuth refresh tokens to SQLite directly; if an OAuth credential is expired/near-expiry or gets `401` upstream, gateway either triggers Next.js internal refresh or proxies that request cleanly to `:20139`.
     - **Unsupported / Complex Features Fallback:** `fusion` combo strategy, RTK/Headroom/Pxpipe compression hooks, MITM overrides, or unported providers (`cursor`, `ollama`, `commandcode`, etc.) automatically fall back to `:20139` before sending upstream.
     - **Usage & Telemetry:** Gateway forwards async usage/pending records to Next.js (or buffers into a serialized writer) so `/dashboard/usage` stays accurate without SQLite lock contention.

---

## 3. Verification & Parity Gates

- **Parity Oracle (Slice A):** Diff `GET /v1/models` JSON output between `http://127.0.0.1:20139/v1/models` (Next.js) and `http://127.0.0.1:20140/v1/models` (Axum) across unrestricted keys, restricted keys, user-role keys, and missing/invalid keys (`401`/`403`).
- **Parity Oracle (Slice B):** Unit/golden tests comparing `jrouter-core::response` chunk-by-chunk outputs against JS response translators, plus live streaming SSE & non-streaming E2E checks on `jr-test.rkhyg.xyz`.
- **Workspace Safety:** `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, and all 3 `rust-anything gate` checks stay green.
