# Implementation Plan: Slice B2 — Native `POST /v1/chat/completions` (streaming, OpenAI-format upstreams)

**Spec:** `docs/superpowers/specs/2026-11-30-axum-v1-gateway-design.md` (§ Slice B)
**Branch:** `feat/axum-v1-gateway`

## Why this is worth building (measured, not assumed)

`POST /v1/chat/completions` on `:20139` costs **~20 ms of Node-side work before the
upstream call even starts** (p50 over 40 requests, test instance):

| Request | Status | p50 |
|---|---|---|
| invalid model (parse + auth + policy + model resolve) | 404 | 19.86 ms |
| resolvable model with no connection (full pre-upstream path) | 503 | 19.54 ms |
| malformed body (parse only) | 400 | 14.82 ms |

The gateway's own fixed cost for the same work is ~1.3 ms (`/v1/models` p50 on
`c=1`), so a native path removes roughly 15–18 ms per request. That is a real
slice, unlike the N-API experiment whose marshalling cost cancelled the win.

## Scope of B2 slice 1 (deliberately narrow)

Served natively when **all** of these hold; otherwise the request is proxied to
Next.js exactly as today:

1. API key exists, is active, has no quota and no access restriction.
2. `model` resolves to `provider/model` in `providerConnections`:
   - not a combo (combos keep the Node fallback chain),
   - connection `isActive`, has an `apiKey`, and no `accessToken` (no refresh),
   - provider registry entry has `format === "openai"`.
3. `stream: true` (non-streaming stays proxied in slice 1).
4. The client/upstream pair is supported by `jrouter-core` (request translator +
   `response::is_supported_pair`).

## Work items

1. **Provider transport table** — extend `scripts/sync-rust-tables.mjs` to emit
   `rust/jrouter-gateway/data/transports.json`: per provider `{ baseUrl,
   baseUrls, format, auth, headers }`, plus a drift test in
   `tests/unit/rust-tables-sync.test.js`.
2. **Gateway: routing decision module** (`src/route.rs`) — resolve model →
   provider + connection → transport, returning `Native(plan)` or `Proxy`.
   Unit-tested against an in-memory SQLite built from `src/lib/db/schema.js`
   column shapes.
3. **Gateway: upstream client** — `reqwest` POST with the resolved URL/headers,
   request body translated via `jrouter_core::translate::translate_request_hot`.
4. **Gateway: SSE pipeline** (`src/sse.rs`) — `parse_sse_line` / `format_sse`
   ported from `open-sse/utils/streamHelpers.js`, plus a per-request
   `ResponseState`; chunks go `parse → translate_response → format_sse`.
5. **Gateway: usage reporting** — after the stream ends, POST to
   `/api/internal/gateway-usage` (already implemented, secret-gated) with
   `{ provider, model, connectionId, apiKey, endpoint, tokens, latency }`.
6. **Fallback** — any step 1–4 failure before the upstream call returns
   `Decision::Proxy`; an upstream error response is streamed back unchanged.
7. **Verification** — parity for the SSE framing helpers against a JS recording,
   a local fake upstream (loopback) for the full pipeline, live streaming test on
   `jr-test.rkhyg.xyz`, and a benchmark of native vs proxied chat.

## Out of scope

Non-streaming, combos, OAuth providers (Claude/Gemini/Antigravity/Codex/Kiro),
image/audio/video endpoints, `/v1/messages`.

## Result (2026-11-30)

Delivered: transport table (+ drift test), planner (`route.rs`), upstream client,
SSE framing (`sse.rs`), usage reporting, and the automatic fallback.

**Live proof (test instance):** `tokenrouter/deepseek-v4.1-flash-1017-free` was
served natively — the gateway logged
`serving /v1/chat/completions natively provider=tokenrouter ...`, the client got
the same text as through Node, and the request landed in `usageHistory` through
the internal ingestion endpoint (2037 prompt / 12 completion tokens).

**Fixed-cost comparison (local instant upstream, n=20, same key/model):**

| Path | TTFB p50 | total p50 |
|---|---|---|
| Node `:20139` (full JS chat path) | 66.81 ms | 72.13 ms |
| Gateway `:20140` (native Rust) | **44.68 ms** | **44.83 ms** |

**Against a real provider the difference disappears** — with the actual
`tokenrouter` upstream (≈1 s to first token) the two paths were
indistinguishable (1066 ms vs 1014 ms TTFB, inside upstream noise). That is the
expected shape: the gateway removes ~22–27 ms of fixed cost, which only matters
when the upstream is fast or the request rate is high.

**Safety rule added after measuring:** a non-2xx upstream response is *not*
surfaced by the gateway; it falls back to the proxy so the app keeps owning
account rotation, rate-limit retries, quota strikes and model locks.

`/v1/models` parity re-verified after the change: identical (26 entries,
11,294 B) for anonymous, owner key and invalid key.
