# Implementation Plan: Slice A — Axum `/v1` Gateway + Native `GET /v1/models`

**Spec:** `docs/superpowers/specs/2026-11-30-axum-v1-gateway-design.md`
**Branch:** `feat/axum-v1-gateway`
**Repo:** `/root/to-rust/JRouter` (test env only: `DATA_DIR=/var/lib/9router-test`, Next.js `:20139`, gateway `:20140`, domain `jr-test.rkhyg.xyz`)

## Goal

Serve `GET /v1/models` from a Rust Axum process backed by `jrouter-core` and a
read-only SQLite view, and transparently proxy every other `/v1/*` and
`/v1beta/*` route to the existing Next.js app. Dashboard, DB writes, OAuth and
provider execution stay in Next.js.

## Non-negotiables

1. **Single writer.** The gateway opens SQLite read-only (`query_only=ON`) and
   never issues a mutating statement.
2. **No parity drift on the complex paths.** Requests whose answer depends on
   live provider catalogs (`cursor`, `zed` without `enabledModels`), on
   restricted/user API keys, or on model allow/block policy are proxied to
   Next.js rather than answered natively.
3. **Instant rollback.** Caddy sends `/v1/*` and `/v1beta/*` to `:20140`;
   reverting is one line back to `:20139`.
4. **Static tables are generated, never hand-written.** `scripts/sync-rust-tables.mjs`
   emits `rust/jrouter-gateway/data/catalog.json` from the JS registries.

## Tasks

### Task A1 — Catalog table sync + drift gate
- Extend `scripts/sync-rust-tables.mjs` to emit `rust/jrouter-gateway/data/catalog.json`
  (`providers`, `aliasToId`, `idToAlias`, `providerModels`).
- Add `tests/unit/rust-gateway-catalog-sync.test.js`: re-runs the generator into a
  temp dir and asserts the committed file is byte-identical (drift fails the suite).
- **Verify:** `node --import ./scripts/register-alias.mjs scripts/sync-rust-tables.mjs`
  and the new test.

### Task A2 — `rust/jrouter-gateway` crate
- `config.rs` — env-driven config (`DATA_DIR`, `GATEWAY_DB_PATH`, `GATEWAY_BIND`,
  `GATEWAY_NEXT_UPSTREAM`, `GATEWAY_UPSTREAM_TIMEOUT_SECS`).
- `db.rs` — pooled read-only SQLite (`rusqlite`, `query_only=ON`, busy timeout),
  `kv_scope()` helper.
- `caps.rs` — mtime-cached readers for `model-catalog.json` and
  `model-limits-overrides.json`, producing `RuntimeCapOverrides` for `jrouter-core`.
- `catalog.rs` — port of `buildModelsList(["llm"])` incl. combos (nested seats,
  aggregated capabilities, conservative limits), custom models, aliases,
  disabled models, provider kind filtering, dedupe.
- `auth.rs` — API key extraction (`Authorization: Bearer`, `x-api-key`,
  `x-goog-api-key`, `?key=`), key lookup, and the "defer to Next.js" predicate.
- `proxy.rs` — streaming reverse proxy to the Next.js origin, hop-by-hop header
  filtering, CORS preflight helper.
- `main.rs` — Axum router (`/healthz`, `GET|OPTIONS /v1/models`, fallback proxy).
- **Verify:** `cargo build -p jrouter-gateway`, `cargo test -p jrouter-gateway`,
  `cargo clippy -p jrouter-gateway --all-targets -- -D warnings`.

### Task A3 — Parity oracle
- `scripts/parity-v1-models.mjs`: capture the Next.js `:20139` response and the
  gateway `:20140` response for the same key set (no key, owner key, invalid key),
  diff status codes, `data[].id` sets and the per-entry fields.
- **Verify:** zero diff for the owner key, `401` body equality for an invalid key.

### Task A4 — Deploy to `jr-test.rkhyg.xyz`
- systemd `jrouter-test-gateway.service` (binary from `railway`? no —
  `rust/target/release/jrouter-gateway`, `EnvironmentFile=/root/.config/jrouter-test/env`).
- Caddy: `/v1/*` and `/v1beta/*` → `127.0.0.1:20140`, everything else → `:20139`.
- **Verify:** `curl https://jr-test.rkhyg.xyz/api/health` (Next.js), `/healthz`
  (gateway), `/v1/models` (native), `/v1/chat/completions` (proxied SSE),
  then re-run the live benchmark against `jr.rkhyg.xyz`.

## Out of scope for Slice A

`translateResponse` / `jrouter-core::response`, native `POST /v1/chat/completions`,
usage accounting, OAuth refresh, combo execution. All arrive in Slice B.

## Result (2026-11-30)

- **Parity:** `GET /v1/models` byte-identical between `:20139` and `:20140` for
  anonymous, owner-key and invalid-key requests (25 entries, 10,835 B; `401` body
  110 B identical). Verified with `scripts/parity-v1-models.mjs`.
- **Streaming proxy:** `POST /v1/chat/completions` (SSE, `ag/gemini-3.8-flash-high`)
  returns the same 131-character completion through Next.js, through the gateway,
  and through `https://jr-test.rkhyg.xyz`, arriving in multiple chunks.
- **Local (no TLS, c=1, n=500):** Next.js 47.2 RPS / p50 19.86 ms vs gateway
  762.8 RPS / p50 1.29 ms (16.2x throughput, 15.4x lower p50).
- **Live HTTPS (`jr-test.rkhyg.xyz`, c=4, n=200):** `jr.rkhyg.xyz` 19.6 RPS /
  p50 150.67 ms vs `jr-test.rkhyg.xyz` 591.7 RPS / p50 4.84 ms (30x throughput,
  31x lower p50).
- **Cache invalidation:** payload is cached on `PRAGMA data_version` +
  capability-file mtime; touching the limits file forces exactly one rebuild
  (19.7 ms) and returns to 2 ms afterwards.
- **Single writer preserved:** the gateway opens SQLite read-only
  (`query_only=ON`) and issues no mutating statement; `/var/lib/9router` and
  port `20128` were never touched.

