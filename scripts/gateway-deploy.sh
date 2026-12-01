#!/usr/bin/env bash
# Deploy the Axum /v1 gateway.
#
#   scripts/gateway-deploy.sh --target test     # jr-test.rkhyg.xyz  (gateway :20140)
#   scripts/gateway-deploy.sh --target prod     # jr.rkhyg.xyz       (gateway :20141)
#
# Flags: --skip-build (reuse rust/target/release), --skip-caddy, --verify-only,
#        --dry-run (print the unit and the Caddy block, change nothing).
#
# Idempotent: build -> pin the binary to the commit -> (re)write the unit ->
# rewrite ONLY that target's Caddy site block -> validate -> reload -> verify.
set -euo pipefail

REPO=${REPO:-/root/to-rust/JRouter}
TARGET=test
SKIP_BUILD=0
SKIP_CADDY=0
VERIFY_ONLY=0
DRY_RUN=0

while [ $# -gt 0 ]; do
  case "$1" in
    --target) TARGET=${2:?--target needs test|prod}; shift 2 ;;
    --skip-build) SKIP_BUILD=1; shift ;;
    --skip-caddy) SKIP_CADDY=1; shift ;;
    --verify-only) VERIFY_ONLY=1; shift ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

CADDYFILE=${CADDYFILE:-/etc/caddy/Caddyfile}
BIN_DIR=/opt/jrouter-gateway

case "$TARGET" in
  test)
    DOMAIN=${DOMAIN:-jr-test.rkhyg.xyz}
    GATEWAY_PORT=${GATEWAY_PORT:-20140}
    APP_PORT=${APP_PORT:-20139}
    UNIT=/etc/systemd/system/jrouter-test-gateway.service
    UNIT_NAME=jrouter-test-gateway.service
    ENV_FILE=${ENV_FILE:-/root/.config/jrouter-test/env}
    KEY_DB=${KEY_DB:-/var/lib/9router-test/db/data.sqlite}
    DESCRIPTION="JRouter /v1 Gateway (Axum, Rust) - test instance"
    CADDY_STYLE=all_v1
    ;;
  prod)
    DOMAIN=${DOMAIN:-jr.rkhyg.xyz}
    GATEWAY_PORT=${GATEWAY_PORT:-20141}
    APP_PORT=${APP_PORT:-20128}
    UNIT=/etc/systemd/system/jrouter-gateway.service
    UNIT_NAME=jrouter-gateway.service
    ENV_FILE=${ENV_FILE:-/root/.config/jrouter-gateway/env}
    KEY_DB=${KEY_DB:-/var/lib/9router/db/data.sqlite}
    DESCRIPTION="JRouter /v1 Gateway (Axum, Rust) - production, read-only DB"
    CADDY_STYLE=served_paths
    ;;
  *) echo "unknown target: $TARGET (expected test|prod)" >&2; exit 2 ;;
esac

unit_text() {
  local sha=$1
  echo "[Unit]"
  echo "Description=$DESCRIPTION"
  echo "After=network-online.target"
  echo "Wants=network-online.target"
  echo
  echo "[Service]"
  echo "Type=simple"
  echo "WorkingDirectory=$REPO"
  echo "EnvironmentFile=$ENV_FILE"
  if [ "$TARGET" = "test" ]; then
    # The test unit keeps its bind/upstream in the unit; production keeps them
    # in the env file so a port change never rewrites the unit.
    echo "Environment=GATEWAY_BIND=127.0.0.1:$GATEWAY_PORT"
    echo "Environment=GATEWAY_NEXT_UPSTREAM=http://127.0.0.1:$APP_PORT"
  fi
  echo "# Pinned build: commit $sha (scripts/gateway-deploy.sh copies the binary here)."
  echo "ExecStart=$BIN_DIR/jrouter-gateway-$sha"
  echo "Restart=always"
  echo "RestartSec=2"
  echo "StandardOutput=journal"
  echo "StandardError=journal"
  echo
  echo "[Install]"
  echo "WantedBy=multi-user.target"
}

caddy_block() {
  python3 "$REPO/scripts/caddy-site-block.py" "$CADDY_STYLE" "$DOMAIN" "$GATEWAY_PORT" "$APP_PORT"
}

replace_site_block() {
  # Replaces only that domain's block; the rest of the Caddyfile is untouched.
  python3 - "$CADDYFILE" "$DOMAIN" <<'PY'
import sys

path, domain = sys.argv[1:3]
block = open("/tmp/Caddyfile.block").read().rstrip("\n")
lines = open(path).read().split("\n")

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

out = "\n".join(lines[:start]) + "\n" + block + "\n" + "\n".join(lines[end + 1:])
open("/tmp/Caddyfile.new", "w").write(out)
print("wrote /tmp/Caddyfile.new")
PY
}

verify() {
  echo "==> health checks ($DOMAIN)"
  curl -fsS "http://127.0.0.1:$GATEWAY_PORT/healthz" >/dev/null && echo "  gateway /healthz      OK"
  curl -fsS "https://$DOMAIN/api/health" >/dev/null && echo "  app     /api/health   OK"
  curl -fsS "https://$DOMAIN/v1/models" >/dev/null && echo "  /v1/models            OK"
  if [ -f "$KEY_DB" ]; then
    local key
    key=$(sqlite3 "$KEY_DB" "SELECT key FROM apiKeys ORDER BY createdAt LIMIT 1" 2>/dev/null || true)
    if [ -n "${key:-}" ]; then
      node "$REPO/scripts/parity-v1-models.mjs" \
        --gateway "http://127.0.0.1:$GATEWAY_PORT" \
        --upstream "http://127.0.0.1:$APP_PORT" \
        --key "$key" --invalid-key "sk-nope-invalid" | sed 's/^/  /'
    fi
  fi
}

SHA=$(git -C "$REPO" rev-parse --short HEAD)

if [ "$VERIFY_ONLY" = "1" ]; then
  verify
  exit 0
fi

if [ "$DRY_RUN" = "1" ]; then
  echo "--- unit ($UNIT) ---"
  unit_text "$SHA"
  echo "--- caddy block for $DOMAIN ---"
  caddy_block
  exit 0
fi

if [ "$SKIP_BUILD" = "0" ]; then
  echo "==> building release binary"
  ( cd "$REPO/rust" && cargo build --release -p jrouter-gateway )
fi

mkdir -p "$BIN_DIR"
install -m 0755 "$REPO/rust/target/release/jrouter-gateway" "$BIN_DIR/jrouter-gateway-$SHA"
echo "==> pinned build: $BIN_DIR/jrouter-gateway-$SHA"

echo "==> installing unit $UNIT"
unit_text "$SHA" > "$UNIT"
systemctl daemon-reload
systemctl enable "$UNIT_NAME" >/dev/null
systemctl restart "$UNIT_NAME"
sleep 1
systemctl is-active "$UNIT_NAME"

if [ "$SKIP_CADDY" = "0" ]; then
  echo "==> rewriting the $DOMAIN site block"
  mkdir -p /root/.config/caddy
  cp "$CADDYFILE" "/root/.config/caddy/Caddyfile.bak.${TARGET}.$(date +%Y%m%d-%H%M%S)" 2>/dev/null || true
  caddy_block > /tmp/Caddyfile.block
  replace_site_block
  caddy validate --config /tmp/Caddyfile.new --adapter caddyfile
  install -m 0644 /tmp/Caddyfile.new "$CADDYFILE"
  systemctl reload caddy
fi

verify
