# JRouter Rust gateway — runbook

The Axum gateway (`rust/jrouter-gateway`) serves the deterministic part of the
`/v1` surface and proxies everything else to the Next.js app. Two instances run
on different ports against different data directories; they never share state.

| | test | production |
|---|---|---|
| domain | `jr-test.rkhyg.xyz` | `jr.rkhyg.xyz` |
| gateway | `127.0.0.1:20140` (`jrouter-test-gateway.service`) | `127.0.0.1:20141` (`jrouter-gateway.service`) |
| app | `127.0.0.1:20139` (`jrouter-test.service`) | `127.0.0.1:20128` (PM2 `run.js`) |
| env | `/root/.config/jrouter-test/env` | `/root/.config/jrouter-gateway/env` |
| DB (read-only) | `/var/lib/9router-test/db/data.sqlite` | `/var/lib/9router/db/data.sqlite` |
| Caddy | whole `/v1/*` + `/v1beta/*` | only `/v1/models*` + `/v1/chat/completions` |

The gateway never writes SQLite. Finished requests are POSTed to
`/api/internal/gateway-usage` with `x-gateway-secret` = `GATEWAY_INTERNAL_SECRET`
(app `.env` + gateway env file must match). Without that secret the gateway
keeps chat on the app server on purpose, so usage can never be silently lost.

## Deploy

```bash
scripts/gateway-deploy.sh --target test              # build, pin, unit, caddy, verify
scripts/gateway-deploy.sh --target prod --skip-caddy # binary + unit only
scripts/gateway-deploy.sh --target prod --dry-run    # print unit + caddy block
scripts/gateway-deploy.sh --target prod --verify-only
```

The script pins `/opt/jrouter-gateway/jrouter-gateway-<sha>` and points
`ExecStart` at it, so a later `cargo build` in the working tree cannot change
what the service runs. Backups land in `/root/.config/caddy/Caddyfile.bak.<target>.*`.

For production the Caddy block is rewritten with `flush_interval -1` on the
catch-all as well (streaming endpoints outside `/v1` benefit); that is the only
difference from the pre-gateway block.

## Expectations

- `GET /v1/models` is served from memory, rebuilt when `PRAGMA data_version` or a
  capability file changes. Byte-identical to the app (checked by
  `scripts/parity-v1-models.mjs`).
- `POST /v1/chat/completions` is native only when the planner is certain:
  streaming, explicit `provider/model`, an api-key connection, **exactly one
  active connection**, a ported response pair, no quota/restricted policy, and a
  configured usage sink. Everything else is proxied — rotation, token refresh,
  quota and model locks stay in the app.
- An empty upstream body is a failure, not a success: the app rotates accounts
  and returns a clear error when none is left.

## Verify

```bash
systemctl is-active jrouter-gateway.service
curl -fsS 127.0.0.1:20141/healthz
journalctl -u jrouter-gateway.service -n 50 | grep -E "natively|failed, proxying|paused"
sqlite3 /var/lib/9router/db/data.sqlite "SELECT provider,model,promptTokens,completionTokens FROM usageHistory ORDER BY id DESC LIMIT 3"
```

A native request logs `serving /v1/chat/completions natively`; a proxied one
logs nothing at info level unless it first failed.

## Rollback

- Chat/gateway path: restore the Caddy backup (`/root/.config/caddy/Caddyfile.bak.*`),
  `caddy validate`, `systemctl reload caddy`. `/v1` goes straight to the app.
- Binary: point `ExecStart` at the previous `/opt/jrouter-gateway/jrouter-gateway-<sha>`,
  `systemctl daemon-reload && systemctl restart jrouter-gateway`.

## Troubleshooting

| Symptom | Cause |
|---|---|
| `status=203/EXEC`, restart loop | `ExecStart` path wrong (watch for doubled suffixes when editing by hand) — rerun the deploy script |
| `native chat failed, proxying error=error sending request` on every request | `reqwest` lost its TLS feature (`rustls-tls`); the build still succeeds |
| `native chat failed … 403` repeatedly | upstream WAF rejects the rustls fingerprint — the breaker stops trying after 3 |
| `401 Unauthorized` on `/api/internal/gateway-usage` with the right secret | the route is missing from `PUBLIC_API_PATHS` in `src/dashboardGuard.js` |
| `503 … upstream returned an empty stream` | upstream answered 200 with no body; expected behaviour (rotation runs, then a clear error) |
| native path never taken | provider has several accounts (`MultipleConnections`), OAuth token, non-streaming request, unsupported pair, or no usage sink |
| `npm run build` "succeeds" but `.next/standalone` is missing | build was OOM-killed; rerun through `systemd-run --property=MemoryMax=8G` |
