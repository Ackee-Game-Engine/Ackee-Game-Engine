# Copyright (c) 2026 Ackee Technologies LLC. SPDX-License-Identifier: MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE at the repository root).
"""The client against a fake server: framing, errors, notifications, the token, paging.

These need nothing but the system Python:

    python -I -m unittest discover -s tools/python/tests
"""

import json
import os
import socket
import sys
import tempfile
import threading
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))
sys.path.insert(0, HERE)

import ackee  # noqa: E402
import fake_server  # noqa: E402


def stdio_client(*extra):
    argv = [sys.executable, "-I", os.path.join(HERE, "fake_server.py"), *extra]
    return ackee.Client(ackee.StdioTransport(argv))


class StdioTests(unittest.TestCase):
    def test_the_handshake_and_a_call_with_progress_and_a_log_line(self):
        with stdio_client() as client:
            self.assertEqual(client.server_info["name"], "fake")
            self.assertEqual(client.instructions, "a fake server")
            self.assertEqual(client.protocol_version, ackee.PROTOCOL_VERSION)
            seen = []
            result = client.call("demo.echo", {"a": 1, "text": "é"},
                                 progress=lambda done, total, message: seen.append(
                                     (done, total, message)))
            self.assertEqual(result, {"echo": {"a": 1, "text": "é"}})
            self.assertEqual(seen, [(1, 2, "half")])
            methods = [method for method, _ in client.notifications]
            self.assertIn("notifications/message", methods)

    def test_a_failing_tool_and_a_refused_permission_raise_their_own_errors(self):
        with stdio_client() as client:
            with self.assertRaises(ackee.ToolError) as failed:
                client.call("demo.fail")
            self.assertEqual(failed.exception.message, "it broke")
            self.assertNotIsInstance(failed.exception, ackee.PermissionDenied)
            with self.assertRaises(ackee.PermissionDenied) as denied:
                client.call("demo.denied")
            self.assertEqual(denied.exception.permission, "live")
            with self.assertRaises(ackee.McpError) as unknown:
                client.call("demo.nothing")
            self.assertEqual(unknown.exception.code, -32602)

    def test_text_results_paging_and_the_servers_own_requests(self):
        with stdio_client() as client:
            self.assertEqual(client.call("demo.text"), "just text")
            names = [tool["name"] for tool in client.list_tools()]
            self.assertEqual(names, [tool["name"] for tool in fake_server.TOOLS])
            pong = client.call("demo.ask")["pong"]
            self.assertEqual(pong, {"jsonrpc": "2.0", "id": "s1", "result": {}})

    def test_a_server_that_stops_says_why(self):
        client = stdio_client("--die")
        try:
            with self.assertRaises(ackee.McpError) as gone:
                client.call("demo.echo")
            self.assertIn("exited", str(gone.exception))
        finally:
            client.close()

    def test_a_missing_program_is_named(self):
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("ACKEE_EXE", None)
            with mock.patch("shutil.which", return_value=None):
                with self.assertRaises(ackee.McpError) as missing:
                    ackee.find_ackee()
        self.assertIn("ACKEE_EXE", str(missing.exception))
        self.assertEqual(ackee.find_ackee("given"), "given")


class SocketTests(unittest.TestCase):
    """The editor's socket: a token first, then the protocol, as ``bridge.rs`` hosts it."""

    def serve(self, token):
        listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        port = listener.getsockname()[1]

        def run():
            connection, _ = listener.accept()
            reader = connection.makefile("rb")
            greeting = reader.readline().strip().decode()
            if greeting != token:
                refusal = {"jsonrpc": "2.0", "id": None,
                           "error": {"code": -32600, "message": "wrong token"}}
                connection.sendall(json.dumps(refusal).encode() + b"\n")
                connection.shutdown(socket.SHUT_WR)
            else:
                fake_server.serve(reader.readline,
                                  lambda data: connection.sendall(data + b"\n"))
            reader.close()
            connection.close()
            listener.close()

        thread = threading.Thread(target=run, daemon=True)
        thread.start()
        return port, thread

    def project(self, port, token):
        project = tempfile.mkdtemp(prefix="ackee-py-socket-")
        os.makedirs(os.path.join(project, ".ackee"))
        with open(os.path.join(project, ackee.client.ENDPOINT_FILE), "w") as handle:
            json.dump({"port": port, "token": token, "kind": "editor", "pid": 1,
                       "project": project}, handle)
        return project

    def test_connect_reads_the_endpoint_file_and_greets_with_the_token(self):
        port, thread = self.serve("secret")
        with ackee.connect(self.project(port, "secret")) as client:
            self.assertEqual(client.call("demo.echo", {"x": True}), {"echo": {"x": True}})
        thread.join(timeout=10)

    def test_a_wrong_token_is_refused(self):
        port, thread = self.serve("secret")
        with self.assertRaises(ackee.McpError) as refused:
            ackee.connect(self.project(port, "guess"))
        self.assertIn("wrong token", str(refused.exception))
        thread.join(timeout=10)

    def test_no_endpoint_file_says_what_to_start(self):
        with self.assertRaises(ackee.McpError) as missing:
            ackee.connect(tempfile.mkdtemp(prefix="ackee-py-none-"))
        self.assertIn("ackee edit --mcp", str(missing.exception))


if __name__ == "__main__":
    unittest.main()
