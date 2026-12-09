#!/usr/bin/env python3
"""Stand-in for llama.cpp's llama-server used by the test suite.

Accepts the same flags the runtime manager passes, serves /health and an
OpenAI-style /v1/chat/completions on the requested loopback port, and replies
with a deterministic summary (wrapped in a <think> block, like Qwen3).
"""
import argparse
import json
from http.server import BaseHTTPRequestHandler, HTTPServer

parser = argparse.ArgumentParser()
parser.add_argument("-m")
parser.add_argument("--host", default="127.0.0.1")
parser.add_argument("--port", type=int)
parser.add_argument("-c")
parser.add_argument("-t")
parser.add_argument("-ngl")
parser.add_argument("--jinja", action="store_true")
parser.add_argument("--no-webui", action="store_true")
args = parser.parse_args()
assert args.host == "127.0.0.1", "must bind loopback only"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _send(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self._send(200 if self.path == "/health" else 404, {"status": "ok"})

    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        payload = json.loads(self.rfile.read(length))
        user = payload["messages"][-1]["content"]
        thinking = payload.get("chat_template_kwargs", {}).get("enable_thinking")
        text = "<think>scratch</think>## Overview\nFake model summary of: " + user[-60:]
        if thinking is not False:
            text += " (thinking was not disabled)"
        self._send(200, {"choices": [{"message": {"content": text}}], "model": args.m})


HTTPServer((args.host, args.port), Handler).serve_forever()
