#!/usr/bin/env bash
# Deploy the Axum /v1 gateway for the test instance (jr-test.rkhyg.xyz).
#
# Idempotent: rebuilds the release binary, installs/refreshes the systemd unit,
# rewrites ONLY the jr-test.rkhyg.xyz site block in the Caddyfile, validates it,
# and reloads Caddy. The production instance (jr.rkhyg.xyz / port 20128) is never
# touched.
set -euo pipefail

REPO=${REPO:-/root/to-rust/JRouter}
DOMAIN=${DOMAIN:-jr-test.rkhyg.xyz}
GATEWAY_PORT=${GATEWAY_PORT:-20140}
APP_PORT=${APP_PORT:-20139}
UNIT=/etc/systemd/system/jrouter-test-gateway.service
CADDYFILE=${CADDYFILE:-/etc/caddy/Caddyfile}

echo "==> building release binary"
( cd "$REPO/rust" && cargo build --release -p jrouter-gateway )

# Pin the running build to a commit: a later `cargo build` in the working tree
# must never change what the service runs without a deploy.
SHA=$(git -C "$REPO" rev-parse --short HEAD)
BIN_DIR=/opt/jrouter-gateway
mkdir -p "$BIN_DIR"
install -m 0755 "$REPO/rust/target/release/jrouter-gateway" "$BIN_DIR/jrouter-gateway-$SHA"
echo "==> pinned build: $BIN_DIR/jrouter-gateway-$SHA"

echo "==> installing unit $UNIT"
cat > "$UNIT" <<EOF
[Unit]
Description=JRouter /v1 Gateway (Axum, Rust) - test instance
After=network-online.target jrouter-test.service
Wants=jrouter-test.service

[Service]
Type=simple
WorkingDirectory=$REPO
EnvironmentFile=/root/.config/jrouter-test/env
Environment=GATEWAY_BIND=127.0.0.1:$GATEWAY_PORT
Environment=GATEWAY_NEXT_UPSTREAM=http://127.0.0.1:$APP_PORT
# Pinned build: commit $SHA (scripts/gateway-deploy.sh copies the binary here).
ExecStart=$BIN_DIR/jrouter-gateway-$SHA
Restart=always
RestartSec=2
StandardOutput=journal
StandardError=journal

[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload
systemctl enable jrouter-test-gateway.service >/dev/null
systemctl restart jrouter-test-gateway.service
sleep 1
systemctl is-active jrouter-test-gateway.service

echo "==> rewriting the $DOMAIN site block"
cp "$CADDYFILE" "/root/.config/caddy/Caddyfile.bak.$(date +%Y%m%d-%H%M%S)" 2>/dev/null || true
python3 - "$CADDYFILE" "$DOMAIN" "$GATEWAY_PORT" "$APP_PORT" <<'PY'
import sys

path, domain, gateway_port, app_port = sys.argv[1:5]
text = open(path).read()
lines = text.split("\n")

start = next((i for i, line in enumerate(lines) if line.strip() == f"{domain} {{"), None)
if start is None:
    sys.exit(f"site block for {domain} not found")

depth = 0
end = None
for i in range(start, len(lines)):
    depth += lines[i].count("{") - lines[i].count("}")
    if depth == 0:
        end = i
        break
if end is None:
    sys.exit("unbalanced braces in the site block")

block = f"""{domain} {{
\tencode zstd gzip
\theader {{
\t\tStrict-Transport-Security "max-age=31536000"
\t\tX-Content-Type-Options "nosniff"
\t\tReferrer-Policy "strict-origin-when-cross-origin"
\t\t-Server
\t}}
\thandle /v1/* {{
\t\treverse_proxy 127.0.0.1:{gateway_port} {{
\t\t\tflush_interval -1
\t\t}}
\t}}
\thandle /v1beta/* {{
\t\treverse_proxy 127.0.0.1:{gateway_port} {{
\t\t\tflush_interval -1
\t\t}}
\t}}
\thandle {{
\t\treverse_proxy 127.0.0.1:{app_port} {{
\t\t\tflush_interval -1
\t\t}}
\t}}
}}"""

out = "\n".join(lines[:start]) + "\n" + block + "\n" + "\n".join(lines[end + 1 :])
open("/tmp/Caddyfile.new", "w").write(out)
print("wrote /tmp/Caddyfile.new")
PY

caddy validate --config /tmp/Caddyfile.new --adapter caddyfile
install -m 0644 /tmp/Caddyfile.new "$CADDYFILE"
systemctl reload caddy

echo "==> health checks"
curl -fsS "https://$DOMAIN/api/health" >/dev/null && echo "app   /api/health  OK"
curl -fsS "http://127.0.0.1:$GATEWAY_PORT/healthz" >/dev/null && echo "gateway /healthz   OK"
curl -fsS "https://$DOMAIN/v1/models" >/dev/null && echo "/v1/models        OK"
