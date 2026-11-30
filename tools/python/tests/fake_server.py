# Copyright (c) 2026 Ackee Technologies LLC. SPDX-License-Identifier: MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE at the repository root).
"""A small MCP server for the client's tests, over stdio or a socket.

    python -I fake_server.py [--die]

It speaks the same newline-delimited JSON-RPC as ``ackee mcp`` and offers a few demo tools:
``demo.echo`` (answers with its arguments, after a log line and progress), ``demo.fail``,
``demo.denied`` (refused as the server refuses a missing permission), ``demo.text`` (text
and no structured content) and ``demo.ask`` (asks the client for a ping first).
"""

import json
import sys

TOOLS = [
    {"name": "demo.echo", "inputSchema": {"type": "object"}},
    {"name": "demo.fail", "inputSchema": {"type": "object"}},
    {"name": "demo.denied", "inputSchema": {"type": "object"}},
    {"name": "demo.text", "inputSchema": {"type": "object"}},
    {"name": "demo.ask", "inputSchema": {"type": "object"}},
]


def text(value):
    return [{"type": "text", "text": value}]


def serve(read_line, write_line, die=False):
    """Answers until the input ends. ``read_line`` returns bytes or b"" at the end."""

    def send(message):
        write_line(json.dumps(message).encode("utf-8"))

    while True:
        line = read_line()
        if not line:
            return
        message = json.loads(line)
        method = message.get("method")
        ident = message.get("id")
        params = message.get("params") or {}
        if ident is None:
            continue
        if method == "initialize":
            send({"jsonrpc": "2.0", "id": ident, "result": {
                "protocolVersion": params.get("protocolVersion"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fake", "version": "0"},
                "instructions": "a fake server",
            }})
            if die:
                sys.stderr.write("the fake server stops on purpose\n")
                sys.stderr.flush()
                return
        elif method == "tools/list":
            # Two pages, so the client's paging is exercised.
            if params.get("cursor") == "2":
                send({"jsonrpc": "2.0", "id": ident, "result": {"tools": TOOLS[2:]}})
            else:
                send({"jsonrpc": "2.0", "id": ident,
                      "result": {"tools": TOOLS[:2], "nextCursor": "2"}})
        elif method == "tools/call":
            name = params.get("name")
            arguments = params.get("arguments") or {}
            if name == "demo.echo":
                send({"jsonrpc": "2.0", "method": "notifications/message",
                      "params": {"level": "info", "data": "echoing"}})
                token = (params.get("_meta") or {}).get("progressToken")
                if token is not None:
                    send({"jsonrpc": "2.0", "method": "notifications/progress",
                          "params": {"progressToken": token, "progress": 1, "total": 2,
                                     "message": "half"}})
                send({"jsonrpc": "2.0", "id": ident, "result": {
                    "content": text(json.dumps(arguments)),
                    "structuredContent": {"echo": arguments},
                    "isError": False,
                }})
            elif name == "demo.fail":
                send({"jsonrpc": "2.0", "id": ident,
                      "result": {"content": text("it broke"), "isError": True}})
            elif name == "demo.denied":
                send({"jsonrpc": "2.0", "id": ident, "result": {
                    "content": text("`demo.denied` needs the `live` permission, which this "
                                    "server was not given. Add it to `[mcp] allow`."),
                    "isError": True,
                }})
            elif name == "demo.text":
                send({"jsonrpc": "2.0", "id": ident,
                      "result": {"content": text("just text"), "isError": False}})
            elif name == "demo.ask":
                send({"jsonrpc": "2.0", "id": "s1", "method": "ping"})
                answer = json.loads(read_line())
                send({"jsonrpc": "2.0", "id": ident, "result": {
                    "content": text("asked"),
                    "structuredContent": {"pong": answer},
                    "isError": False,
                }})
            else:
                send({"jsonrpc": "2.0", "id": ident,
                      "error": {"code": -32602, "message": f"unknown tool `{name}`"}})
        else:
            send({"jsonrpc": "2.0", "id": ident,
                  "error": {"code": -32601, "message": f"no method `{method}`"}})


def main():
    stdin = sys.stdin.buffer
    stdout = sys.stdout.buffer

    def write_line(data):
        stdout.write(data + b"\n")
        stdout.flush()

    serve(stdin.readline, write_line, die="--die" in sys.argv)


if __name__ == "__main__":
    main()
