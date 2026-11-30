#!/usr/bin/env python3
"""Mock backend for the zniff demo video.

Serves a small "shop" HTTP API plus an optional raw TCP (Redis/RESP) server so
the demo captures realistic HTTP(S)-style traffic (JSON, GraphQL, JWT login,
Protobuf, PNG, JS, 304, slow 1.2s, 500, map-local target, TSX hook order,
breakpoint checkout) alongside non-HTTP raw TCP tunnels.

usage: mock_server.py <http-port> [png-path] [tcp-port]
"""

import base64
import http.server
import json
import random
import socket
import socketserver
import sys
import threading
import time

PORT = int(sys.argv[1])
PNG = open(sys.argv[2], "rb").read() if len(sys.argv) > 2 and sys.argv[2] else b""
TCP_PORT = int(sys.argv[3]) if len(sys.argv) > 3 and sys.argv[3] else 0

random.seed(7)


def b64url(obj):
    raw = json.dumps(obj, separators=(",", ":")).encode()
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode()


JWT = ".".join([
    b64url({"alg": "HS256", "typ": "JWT"}),
    b64url({"sub": "usr_9482", "name": "Alice Chen", "role": "admin", "iat": 1794547200, "exp": 1794633600}),
    "kR3n0xGm7Yq2sB8vLzP4cW1hT6dJ9fA0uE5iN2oQ7x",
])

PRODUCTS = [
    {"id": "sku_1001", "name": "Mechanical Keyboard", "price": 129.0, "stock": 42, "tags": ["peripheral", "rgb"]},
    {"id": "sku_1002", "name": "4K Monitor 27\"", "price": 349.0, "stock": 7, "tags": ["display"]},
    {"id": "sku_1003", "name": "USB-C Dock", "price": 89.5, "stock": 120, "tags": ["hub", "thunderbolt"]},
    {"id": "sku_1004", "name": "Noise-cancelling Headphones", "price": 279.0, "stock": 0, "tags": ["audio"]},
]

GQL = {
    "data": {
        "viewer": {
            "id": "usr_9482",
            "name": "Alice Chen",
            "email": "alice@vicanso.dev",
            "plan": "PRO",
            "orders": {
                "totalCount": 3,
                "edges": [
                    {"node": {"id": "ord_88219", "status": "SHIPPED", "total": 478.0}},
                    {"node": {"id": "ord_88102", "status": "DELIVERED", "total": 89.5}},
                    {"node": {"id": "ord_87990", "status": "REFUNDED", "total": 129.0}},
                ],
            },
        }
    }
}

PROTO = (
    b"\x08\x96\x01"
    b"\x12\x05zniff"
    b"\x1a\x1atelemetry.v1.ClusterStatus"
    b"\x20\xea\x0f"
    b"\x2a\x0bap-east-1-b"
    b"\x30\x01"
)

JS = ("/*! shop-web v2.14.0 */\n" + "(()=>{\"use strict\";const e=document;" * 60 + "})();\n").encode()


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def version_string(self):
        return "shop-api/2.14"

    def reply(self, status, body=b"", ctype="application/json; charset=utf-8", extra=None, delay=(0.02, 0.08)):
        time.sleep(random.uniform(*delay))
        if isinstance(body, (dict, list)):
            body = json.dumps(body, indent=2).encode()
        self.send_response(status)
        if body or status not in (204, 304):
            self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("X-Request-Id", "req_%06x" % random.randrange(1 << 24))
        self.send_header("Connection", "close")
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.end_headers()
        if body:
            self.wfile.write(body)

    def body(self):
        n = int(self.headers.get("Content-Length", 0) or 0)
        return self.rfile.read(n) if n else b""

    def do_GET(self):
        p = self.path
        if p.startswith("/api/v1/products"):
            self.reply(200, {"page": 1, "pageSize": 4, "total": 128, "items": PRODUCTS}, delay=(0.06, 0.12))
        elif p == "/api/v1/cart":
            self.reply(200, {"items": [{"sku": "sku_1001", "qty": 1}, {"sku": "sku_1003", "qty": 2}], "subtotal": 308.0})
        elif p == "/api/v1/promo":
            self.reply(200, {"campaign": "default", "discount": "0%", "source": "origin"})
        elif p == "/api/v1/recommendations":
            self.reply(200, {"items": PRODUCTS[1:3], "model": "rec-v7"}, delay=(1.15, 1.28))
        elif p == "/static/js/app.9f3c2e.js":
            self.reply(200, JS, "application/javascript", {"Cache-Control": "public, max-age=31536000"}, delay=(0.02, 0.04))
        elif p == "/static/img/logo.png":
            self.reply(200, PNG, "image/png", {"Cache-Control": "public, max-age=86400"})
        elif p == "/api/v1/feature-flags":
            self.reply(304, b"", extra={"ETag": '"ff-20261114"'})
        elif p == "/api/v1/telemetry":
            self.reply(200, PROTO, "application/x-protobuf")
        elif p == "/api/v1/billing/invoices":
            self.reply(500, {"error": "InternalServerError", "message": "Database connection pool exhausted", "code": 50012},
                       delay=(0.18, 0.25))
        elif p.startswith("/api/v1/checkout"):
            self.reply(200, {"status": "confirmed", "orderId": "ord_88231", "path": p})
        else:
            self.reply(404, {"error": "NotFound"})

    def do_POST(self):
        data = self.body()
        p = self.path
        if p == "/api/v1/auth/login":
            self.reply(200, {"accessToken": JWT, "tokenType": "Bearer", "expiresIn": 86400},
                       extra={"Set-Cookie": "sid=s%3A9f2c81d7; Path=/; HttpOnly; Secure; SameSite=Lax"}, delay=(0.09, 0.14))
        elif p == "/api/graphql":
            self.reply(200, GQL, delay=(0.05, 0.10))
        elif p == "/api/v1/orders":
            echo = json.loads(data or b"{}")
            self.reply(
                201,
                {
                    "orderId": "ord_88231",
                    "status": "CREATED",
                    "customer": "Alice Chen",
                    "currency": "USD",
                    "total": 308.0,
                    "coupon": echo.get("coupon", "ZNIFF10"),
                    "items": echo.get("items", []),
                    "region": "ap-east-1",
                },
                delay=(0.04, 0.08),
            )
        elif p.startswith("/api/v1/checkout"):
            self.reply(200, {"status": "confirmed", "orderId": "ord_88231"})
        else:
            self.reply(200, {"ok": True})

    def do_PUT(self):
        self.body()
        self.reply(200, {"id": "usr_9482", "theme": "dark", "updated": True})

    def do_DELETE(self):
        self.reply(204)

    def log_message(self, *args):
        pass


class Server(socketserver.ThreadingMixIn, socketserver.TCPServer):
    allow_reuse_address = True
    daemon_threads = True


def handle_redis_tcp(conn):
    try:
        conn.settimeout(2.0)
        req = conn.recv(4096)
        if b"HGETALL" in req:
            resp = (
                b"*6\r\n"
                b"$5\r\nitems\r\n$1\r\n3\r\n"
                b"$8\r\nsubtotal\r\n$5\r\n308.0\r\n"
                b"$6\r\ncoupon\r\n$7\r\nZNIFF10\r\n"
            )
        else:
            val = json.dumps(
                {
                    "userId": "usr_9482",
                    "name": "Alice Chen",
                    "email": "alice@vicanso.dev",
                    "plan": "PRO",
                    "region": "ap-east-1",
                    "ttl": 3592,
                },
                separators=(",", ":"),
            ).encode("utf-8")
            resp = f"${len(val)}\r\n".encode("ascii") + val + b"\r\n"
        time.sleep(0.02)
        conn.sendall(resp)
    except Exception:
        pass
    finally:
        try:
            conn.shutdown(socket.SHUT_RDWR)
        except Exception:
            pass
        conn.close()


def run_tcp_server(port):
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind(("127.0.0.1", port))
    sock.listen(16)
    while True:
        try:
            conn, _ = sock.accept()
        except OSError:
            break
        threading.Thread(target=handle_redis_tcp, args=(conn,), daemon=True).start()


if TCP_PORT > 0:
    threading.Thread(target=run_tcp_server, args=(TCP_PORT,), daemon=True).start()

with Server(("127.0.0.1", PORT), Handler) as httpd:
    httpd.serve_forever()
