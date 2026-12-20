#!/usr/bin/env bash
# scripts/demo-video/lib.sh — shared setup for the demo recording.
# Sourced by scripts/make-demo-video.sh (and ad-hoc calibration runs).

DEMO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$DEMO_DIR/../.." && pwd)"
WORK="${WORK:-/tmp/zniff-demo-run}"
DATA_DIR="$WORK/data"
MOCK_PORT="${MOCK_PORT:-19876}"
TCP_PORT="${TCP_PORT:-19877}"
PROXY_PORT="${PROXY_PORT:-18878}"
WIN_W=1280
WIN_H=720
export WIN_X=116
export WIN_Y=120
PROXY="http://127.0.0.1:$PROXY_PORT"
MOCK="http://127.0.0.1:$MOCK_PORT"
DRV="$WORK/driver"

mkdir -p "$WORK"

demo_build_driver() {
    if [ ! -x "$DRV" ] || [ "$DEMO_DIR/driver.swift" -nt "$DRV" ]; then
        echo "==> Compiling input driver..."
        swiftc -O "$DEMO_DIR/driver.swift" -o "$DRV"
    fi
}

demo_find_binary() {
    if [ -n "${ZNIFF_BIN:-}" ] && [ -x "$ZNIFF_BIN" ]; then
        return
    fi
    local target
    target="$(cargo metadata --manifest-path "$REPO_ROOT/Cargo.toml" --format-version 1 --no-deps 2>/dev/null |
        python3 -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')"
    if [ "${DEMO_SKIP_BUILD:-0}" != "1" ]; then
        echo "==> Building zniff (debug)..."
        cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p zniff >&2
    fi
    ZNIFF_BIN="$target/debug/zniff"
}

demo_start_mock() {
    local png="$WORK/logo.png"
    sips -s format png -Z 128 "$REPO_ROOT/icons/zniff.icns" --out "$png" >/dev/null 2>&1 || true
    python3 "$DEMO_DIR/mock_server.py" "$MOCK_PORT" "$png" "$TCP_PORT" &
    MOCK_PID=$!
    for _ in {1..40}; do
        if curl -s -o /dev/null "$MOCK/api/v1/cart" && nc -z 127.0.0.1 "$TCP_PORT" 2>/dev/null; then
            return
        fi
        sleep 0.1
    done
}

demo_write_config() {
    rm -rf "$DATA_DIR"
    mkdir -p "$DATA_DIR/hooks"

    cat <<'EOF' >"$DATA_DIR/mock-promo.json"
{
  "campaign": "spring-2026",
  "code": "ZNIFF15",
  "discountPercent": 15,
  "mappedBy": "map-local"
}
EOF

    cat <<'EOF' >"$DATA_DIR/hooks/order-inspector.tsx"
import type { PreviewHookContext } from "zniff/hook";
import { Section, Badge, KeyValue, Callout } from "zniff/hook";

export function onPreview(ctx: PreviewHookContext) {
  if (ctx.side !== "response") return null;
  const data = (ctx.json<Record<string, unknown>>() ?? {}) as Record<string, unknown>;
  const items = Array.isArray(data.items) ? data.items : [];
  const total = Number(data.total ?? 0).toFixed(2);
  const currency = String(data.currency ?? "USD");
  const coupon = String(data.coupon ?? "NONE");
  return {
    view: (
      <Section title="Order Inspector">
        <Badge tone="ok">{`${String(data.status ?? "CREATED")} · ${coupon}`}</Badge>
        <KeyValue label="Order ID" value={String(data.orderId ?? "—")} />
        <KeyValue label="Customer" value={String(data.customer ?? "—")} />
        <KeyValue label="Total" value={`$${total} ${currency} (${items.length} items)`} />
        <Callout tone="accent" title="TSX Packet Hook">
          Live onPreview card rendered via QuickJS sandbox
        </Callout>
      </Section>
    ),
  };
}
EOF

    cat <<EOF >"$DATA_DIR/config.toml"
listen_port = $PROXY_PORT
use_system_proxy = false
capturing = true
onboarding_strip_dismissed = true
show_non_http = false
theme_mode = "system"
window_width = $WIN_W
window_height = $WIN_H
window_x = $WIN_X
window_y = $WIN_Y
filter = ""
saved_profiles = []
language = "${DEMO_LANG:-en}"
rules = """
resolve cache.vicanso.dev 127.0.0.1:$TCP_PORT
resolve *.vicanso.dev 127.0.0.1:$MOCK_PORT
map-local api.vicanso.dev/api/v1/promo $DATA_DIR/mock-promo.json status=200
break */api/v1/checkout
"""

[[script_hooks]]
id = "order-inspector"
name = "Order Inspector"
script = "order-inspector.tsx"
enabled = true
match = "api.vicanso.dev/api/v1/orders"
stages = ["preview"]
EOF
    # Debug builds read config.dev.toml; keep both files identical so debug and release binaries match.
    cp "$DATA_DIR/config.toml" "$DATA_DIR/config.dev.toml"
    # Suppress background GitHub update checks so no "Update & restart" pill appears during recording.
    printf 'checked_unix = %s\n' "$(date +%s)" >"$DATA_DIR/update-check.toml"
    cp "$DATA_DIR/update-check.toml" "$DATA_DIR/update-check.dev.toml"
}

demo_launch_app() {
    env -u ZNIFF_DEV ZNIFF_DATA_DIR="$DATA_DIR" "$ZNIFF_BIN" --data-dir "$DATA_DIR" &
    ZNIFF_PID=$!
    for _ in {1..60}; do
        "$DRV" bounds "$ZNIFF_PID" >/dev/null 2>&1 && break
        sleep 0.25
    done
    osascript <<OSA >/dev/null 2>&1 || true
tell application "System Events" to tell (first process whose unix id is $ZNIFF_PID)
    set frontmost to true
    set size of window 1 to {$WIN_W, $WIN_H}
    set position of window 1 to {$WIN_X, $WIN_Y}
end tell
OSA
    sleep 0.8
    WID="$("$DRV" wid "$ZNIFF_PID")"
    echo "==> zniff window $WID at $("$DRV" bounds "$ZNIFF_PID")"
    # Wait until the proxy port accepts connections.
    for _ in {1..40}; do
        nc -z 127.0.0.1 "$PROXY_PORT" 2>/dev/null && return
        sleep 0.15
    done
}

demo_front() {
    osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $ZNIFF_PID) to true" >/dev/null 2>&1 || true
}

# One HTTP request through the proxy; extra curl args follow the URL.
req() {
    local method="$1" url="$2"
    shift 2
    curl -s -o /dev/null -x "$PROXY" -X "$method" "$url" "$@" || true
}

# One raw TCP (Redis/RESP) exchange over HTTP CONNECT to cache.vicanso.dev:6379.
req_tcp() {
    local cmd="${1:-GET}"
    python3 - "$PROXY_PORT" "$cmd" <<'PY' >/dev/null 2>&1 || true
import socket, sys
port = int(sys.argv[1])
cmd = sys.argv[2]
s = socket.create_connection(("127.0.0.1", port), timeout=5)
s.sendall(b"CONNECT cache.vicanso.dev:6379 HTTP/1.1\r\nHost: cache.vicanso.dev:6379\r\n\r\n")
resp = b""
while b"\r\n\r\n" not in resp:
    c = s.recv(4096)
    if not c:
        break
    resp += c
if b"200" in resp:
    if cmd == "HGETALL":
        s.sendall(b"*2\r\n$7\r\nHGETALL\r\n$11\r\ncart:usr_94\r\n")
    else:
        s.sendall(b"*2\r\n$3\r\nGET\r\n$14\r\nsession:usr_94\r\n")
    s.settimeout(1.5)
    try:
        while s.recv(4096):
            pass
    except Exception:
        pass
s.close()
PY
}

demo_traffic() {
    local gap="${1:-0.18}"
    req GET "http://cdn.vicanso.dev/static/js/app.9f3c2e.js"; sleep "$gap"
    req GET "http://cdn.vicanso.dev/static/img/logo.png"; sleep "$gap"
    req POST "http://auth.vicanso.dev/api/v1/auth/login" -H 'Content-Type: application/json' \
        -d '{"email":"alice@vicanso.dev","password":"••••••••"}'; sleep "$gap"
    req GET "http://api.vicanso.dev/api/v1/products?page=1&size=4&sort=popular"; sleep "$gap"
    req POST "http://api.vicanso.dev/api/graphql" -H 'Content-Type: application/json' \
        -d '{"operationName":"ViewerOrders","query":"query ViewerOrders($first: Int!) {\n  viewer {\n    id\n    name\n    email\n    plan\n    orders(first: $first) {\n      totalCount\n      edges { node { id status total } }\n    }\n  }\n}","variables":{"first":3}}'; sleep "$gap"
    req_tcp GET
    req GET "http://api.vicanso.dev/api/v1/cart" -H "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.e30.x"; sleep "$gap"
    req GET "http://api.vicanso.dev/api/v1/feature-flags" -H 'If-None-Match: "ff-20261114"'; sleep "$gap"
    req GET "http://api.vicanso.dev/api/v1/telemetry" -H 'Accept: application/x-protobuf'; sleep "$gap"
    req GET "http://api.vicanso.dev/api/v1/promo"; sleep "$gap"
    req_tcp HGETALL
    req GET "http://api.vicanso.dev/api/v1/recommendations"; sleep "$gap"
    req POST "http://api.vicanso.dev/api/v1/orders" -H 'Content-Type: application/json' \
        -d '{"items":[{"sku":"sku_1001","qty":1},{"sku":"sku_1003","qty":2}],"coupon":"ZNIFF10"}'; sleep "$gap"
    req GET "http://api.vicanso.dev/api/v1/billing/invoices"
}

demo_cleanup() {
    for pid in ${BP_PIDS:-} ${CAFF_PID:-} ${ZNIFF_PID:-} ${MOCK_PID:-}; do
        kill "$pid" 2>/dev/null || true
    done
    if [ -n "${REC_PID:-}" ] && kill -0 "$REC_PID" 2>/dev/null; then
        kill -INT "$REC_PID" 2>/dev/null || true
        wait "$REC_PID" 2>/dev/null || true
    fi
    if [ -n "${ORIGINAL_DARK:-}" ]; then
        osascript -e "tell application \"System Events\" to tell appearance preferences to set dark mode to $ORIGINAL_DARK" >/dev/null 2>&1 || true
    fi
}
