#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""The browser test's fixture (crates/erpcraft-client/tests/browser/, #48).

Answers what erpcraft-server cannot be made to answer on demand, in the API's envelope, on two
ports of 127.0.0.1 (two origins), both other than the test page's:

- POST /api/v1/unavailable-once: 503 with Retry-After: 1 the first time an idempotency key is
  seen, then 200 with the key and how many tries carried it.
- GET /api/v1/large/<name>: 200 with 4,096 bytes of filler and no Content-Length (the body
  ends when the connection closes), so a browser can only check its size once read whole.
- GET /api/v1/redirect-to-echo/<name>: 307 to /api/v1/echo/<name> on the other port.
- GET /api/v1/redirect-to-server/<name>: 307 to <server>/api/v1/meta/record-types/<name>.
- GET /api/v1/echo/<name>: 200 saying whether Authorization and x-tenant arrived, and the
  request's Origin.

Every answer allows any origin (`*`, no credentials) and exposes Retry-After; preflights allow
the headers erpcraft-client sends. Test data only: it checks no token and keeps nothing but the
keys it has seen. Usage: browser-test-fixture.py <port> <other port> <server base URL>
"""

import json
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

API = "/api/v1/"
FILLER_BYTES = 4096
RETRY_AFTER_SECS = "1"
ALLOWED_HEADERS = "authorization, content-type, if-match, x-tenant, idempotency-key, x-request-id"
ALLOWED_METHODS = "GET, POST, PUT, PATCH, DELETE"

seen_keys = {}
seen_lock = threading.Lock()


def envelope(data=None, error=None):
    meta = {"request_id": "browser-test-fixture", "cursor": None, "has_more": None}
    return json.dumps({"data": data, "error": error, "meta": meta}).encode()


class Handler(BaseHTTPRequestHandler):
    # HTTP/1.0: a body without Content-Length ends when the connection closes.
    protocol_version = "HTTP/1.0"
    other_port = 0
    server_url = ""

    def log_message(self, format, *args):
        sys.stderr.write("fixture: " + (format % args) + "\n")

    def cors(self):
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Expose-Headers", "retry-after")

    def answer(self, status, body, headers=(), length=True):
        self.send_response(status)
        self.cors()
        self.send_header("Content-Type", "application/json")
        for name, value in headers:
            self.send_header(name, value)
        if length:
            self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def redirect(self, location):
        self.send_response(307)
        self.cors()
        self.send_header("Location", location)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_OPTIONS(self):
        self.send_response(204)
        self.cors()
        self.send_header("Access-Control-Allow-Methods", ALLOWED_METHODS)
        self.send_header("Access-Control-Allow-Headers", ALLOWED_HEADERS)
        self.send_header("Access-Control-Max-Age", "0")
        self.end_headers()

    def route(self):
        if not self.path.startswith(API):
            return None, None
        kind, _, name = self.path[len(API):].partition("/")
        return kind, name

    def do_GET(self):
        kind, name = self.route()
        if kind == "large":
            data = {"filler": "x" * FILLER_BYTES}
            self.answer(200, envelope(data), length=False)
        elif kind == "redirect-to-echo":
            self.redirect(f"http://127.0.0.1:{self.other_port}{API}echo/{name}")
        elif kind == "redirect-to-server":
            self.redirect(f"{self.server_url}{API}meta/record-types/{name}")
        elif kind == "echo":
            data = {
                "authorization": self.headers.get("authorization") is not None,
                "tenant": self.headers.get("x-tenant") is not None,
                "origin": self.headers.get("origin"),
            }
            self.answer(200, envelope(data))
        else:
            self.not_found()

    def do_POST(self):
        kind, _ = self.route()
        length = int(self.headers.get("content-length") or 0)
        self.rfile.read(length)
        key = self.headers.get("idempotency-key")
        if kind != "unavailable-once" or key is None:
            self.not_found()
            return
        with seen_lock:
            tries = seen_keys.get(key, 0) + 1
            seen_keys[key] = tries
        if tries == 1:
            error = {"code": "UNAVAILABLE", "message": "Try again later.", "details": []}
            self.answer(503, envelope(error=error), headers=[("Retry-After", RETRY_AFTER_SECS)])
        else:
            self.answer(200, envelope({"idempotency_key": key, "tries": tries}))

    def not_found(self):
        error = {"code": "NOT_FOUND", "message": "The fixture has no such route.", "details": []}
        self.answer(404, envelope(error=error))


def serve(port, other_port, server_url):
    handler = type("PortHandler", (Handler,), {"other_port": other_port, "server_url": server_url})
    ThreadingHTTPServer(("127.0.0.1", port), handler).serve_forever()


def main():
    port, other_port, server_url = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3].rstrip("/")
    threading.Thread(target=serve, args=(other_port, port, server_url), daemon=True).start()
    serve(port, other_port, server_url)


if __name__ == "__main__":
    main()
