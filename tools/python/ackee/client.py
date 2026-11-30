# Copyright (c) 2026 Ackee Technologies LLC. SPDX-License-Identifier: MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE at the repository root).
"""A client for ``ackee mcp``: a running editor's socket, or a headless server over stdio.

There is no interpreter inside the engine. A script is an ordinary Python program that
talks to the editor through the Model Context Protocol, as an assistant does, so it gets
exactly what an assistant gets: the same tools, the same permission tiers (``[mcp] allow``
in ``ackee.toml``, or ``allow=`` here) and the same undo history as a person's edits.
"""

from __future__ import annotations

import collections
import contextlib
import itertools
import json
import os
import re
import shutil
import socket
import subprocess
import threading
from typing import Any, Callable, Iterator, Optional, Sequence, Union

from . import _tools
from ._wire import decode, encode

#: Where a running editor or player says how to reach it (``ackee edit --mcp``).
ENDPOINT_FILE = os.path.join(".ackee", "mcp.json")

#: How a refusal for a missing permission begins, as the server words it.
_PERMISSION = re.compile(r"needs the `(\w+)` permission")


class McpError(Exception):
    """The protocol failed: a malformed call, an unknown tool, or a server that went away."""

    def __init__(self, message: str, code: Optional[int] = None, data: Any = None) -> None:
        super().__init__(message)
        self.code = code
        self.data = data


class ToolError(Exception):
    """A tool ran and failed; the message says why, as the tool put it."""

    def __init__(self, tool: str, message: str, result: Any = None) -> None:
        super().__init__(f"{tool}: {message}")
        self.tool = tool
        self.message = message
        self.result = result


class PermissionDenied(ToolError):
    """The server was not given the permission a tool needs."""

    def __init__(self, tool: str, message: str, permission: str, result: Any = None) -> None:
        super().__init__(tool, message, result)
        self.permission = permission


# ----- Transports -------------------------------------------------------------------------


class StdioTransport:
    """A server this process starts, speaking on its standard input and output.

    Its standard error carries its log; it is read on a thread so a chatty server never
    stops on a full pipe, and the last lines are kept to explain a failure.
    """

    def __init__(self, argv: Sequence[str], cwd: Optional[str] = None,
                 env: Optional[dict] = None) -> None:
        self.argv = list(argv)
        self.process = subprocess.Popen(
            self.argv,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=cwd,
            env=env,
        )
        self.log: collections.deque = collections.deque(maxlen=200)
        self._reader = threading.Thread(target=self._drain, name="ackee-mcp-stderr", daemon=True)
        self._reader.start()

    def _drain(self) -> None:
        assert self.process.stderr is not None
        for line in self.process.stderr:
            self.log.append(line.decode("utf-8", "replace").rstrip())

    def send(self, line: bytes) -> None:
        assert self.process.stdin is not None
        try:
            self.process.stdin.write(line + b"\n")
            self.process.stdin.flush()
        except (BrokenPipeError, OSError) as error:
            raise McpError(f"the server is gone: {error}; {self.why()}") from error

    def receive(self) -> Optional[bytes]:
        assert self.process.stdout is not None
        line = self.process.stdout.readline()
        return line or None

    def why(self) -> str:
        # The pipe closes a moment before the process is gone; give it that moment.
        with contextlib.suppress(subprocess.TimeoutExpired):
            self.process.wait(timeout=2)
        code = self.process.poll()
        tail = " | ".join(list(self.log)[-5:])
        state = "still running" if code is None else f"exited with {code}"
        return f"{' '.join(self.argv[:2])} {state}" + (f": {tail}" if tail else "")

    def close(self) -> None:
        if self.process.stdin and not self.process.stdin.closed:
            with contextlib.suppress(OSError):
                self.process.stdin.close()
        try:
            self.process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
        if self.process.stdout:
            self.process.stdout.close()
        self._reader.join(timeout=5)
        if self.process.stderr:
            self.process.stderr.close()


class SocketTransport:
    """A running editor or player's localhost socket, greeted with its token."""

    def __init__(self, port: int, token: str, timeout: Optional[float] = 10.0) -> None:
        self.port = port
        try:
            self.socket = socket.create_connection(("127.0.0.1", port), timeout=timeout)
        except OSError as error:
            raise McpError(
                f"cannot reach the editor on port {port}: {error} (is it still running?)"
            ) from error
        # Calls such as a build take as long as they take: only connecting has a deadline.
        self.socket.settimeout(None)
        self.socket.sendall(token.encode("utf-8") + b"\n")
        self.reader = self.socket.makefile("rb")

    def send(self, line: bytes) -> None:
        try:
            self.socket.sendall(line + b"\n")
        except OSError as error:
            raise McpError(f"the editor closed the connection: {error}") from error

    def receive(self) -> Optional[bytes]:
        try:
            line = self.reader.readline()
        except OSError:
            return None
        return line or None

    def why(self) -> str:
        return f"the editor on port {self.port} closed the connection"

    def close(self) -> None:
        with contextlib.suppress(OSError):
            self.reader.close()
        with contextlib.suppress(OSError):
            self.socket.shutdown(socket.SHUT_RDWR)
        self.socket.close()


# ----- The client -------------------------------------------------------------------------


class Client:
    """One connection to ``ackee mcp``, through the handshake.

    Each area of tools is an attribute (``client.scene``, ``client.assets``,
    ``client.batch``, ...) whose methods are typed wrappers generated from the server's
    description table (``ackee._tools``). :meth:`call` calls a tool by name.
    """

    def __init__(self, transport: Any, *, name: str = "ackee-python",
                 on_notification: Optional[Callable[[str, dict], None]] = None) -> None:
        self._transport = transport
        self._ids = itertools.count(1)
        self._progress: dict = {}
        #: Notifications the server sent (log lines, progress), as ``(method, params)``.
        self.notifications: list = []
        self.on_notification = on_notification
        try:
            answer = self.request("initialize", {
                "protocolVersion": _tools.PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": name, "version": "1"},
            })
        except BaseException:
            transport.close()
            raise
        self.server_info: dict = answer.get("serverInfo", {})
        self.instructions: str = answer.get("instructions", "")
        self.protocol_version: str = answer.get("protocolVersion", "")
        self.notify("notifications/initialized")
        self.tools = _tools.Tools(self)

    def __getattr__(self, name: str) -> Any:
        # The areas live on `tools`; reaching them on the client reads better in a script.
        if name in _tools.AREAS and "tools" in self.__dict__:
            return getattr(self.tools, name)
        raise AttributeError(name)

    def __enter__(self) -> "Client":
        return self

    def __exit__(self, *_: Any) -> None:
        self.close()

    def close(self) -> None:
        """Ends the session; a headless server exits."""
        self._transport.close()

    # ----- The protocol -------------------------------------------------------------------

    def notify(self, method: str, params: Optional[dict] = None) -> None:
        message: dict = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            message["params"] = params
        self._transport.send(encode(message))

    def request(self, method: str, params: Optional[dict] = None) -> Any:
        """Sends a request and returns its result, handling what arrives meanwhile."""
        ident = next(self._ids)
        message: dict = {"jsonrpc": "2.0", "id": ident, "method": method}
        if params is not None:
            message["params"] = params
        self._transport.send(encode(message))
        while True:
            line = self._transport.receive()
            if line is None:
                raise McpError(f"no answer to `{method}`: {self._transport.why()}")
            if not line.strip():
                continue
            try:
                incoming = decode(line)
            except (ValueError, UnicodeDecodeError) as error:
                raise McpError(f"the server sent something that is not JSON: {error}") from error
            if "method" in incoming:
                self._incoming(incoming)
                continue
            if incoming.get("id") not in (ident, None):
                continue
            if "error" in incoming:
                error = incoming["error"] or {}
                raise McpError(error.get("message", "unknown error"), error.get("code"),
                               error.get("data"))
            if incoming.get("id") is None:
                continue
            return incoming.get("result")

    def _incoming(self, message: dict) -> None:
        method = message["method"]
        params = message.get("params") or {}
        if "id" in message:
            # The server asks the client something; this client offers nothing but ping.
            if method == "ping":
                reply = {"jsonrpc": "2.0", "id": message["id"], "result": {}}
            else:
                reply = {"jsonrpc": "2.0", "id": message["id"],
                         "error": {"code": -32601, "message": f"`{method}` is not offered"}}
            self._transport.send(encode(reply))
            return
        self.notifications.append((method, params))
        if method == "notifications/progress":
            callback = self._progress.get(params.get("progressToken"))
            if callback is not None:
                callback(params.get("progress"), params.get("total"), params.get("message"))
        if self.on_notification is not None:
            self.on_notification(method, params)

    # ----- Tools --------------------------------------------------------------------------

    def call(self, name: str, arguments: Optional[dict] = None, *,
             progress: Optional[Callable[[Any, Any, Any], None]] = None) -> Any:
        """Calls a tool and returns its structured result (its text when it has none).

        Raises :class:`PermissionDenied` when the server was not given what the tool
        needs, :class:`ToolError` when the tool failed, and :class:`McpError` when the call
        itself was wrong (an unknown tool, a bad argument).
        """
        params: dict = {"name": name, "arguments": arguments or {}}
        token = None
        if progress is not None:
            token = f"py-{next(self._ids)}"
            params["_meta"] = {"progressToken": token}
            self._progress[token] = progress
        try:
            result = self.request("tools/call", params) or {}
        finally:
            if token is not None:
                self._progress.pop(token, None)
        text = "\n".join(
            block.get("text", "") for block in result.get("content", [])
            if block.get("type") == "text"
        )
        if result.get("isError"):
            denied = _PERMISSION.search(text)
            if denied:
                raise PermissionDenied(name, text, denied.group(1), result)
            raise ToolError(name, text, result)
        if "structuredContent" in result:
            return result["structuredContent"]
        return text

    def list_tools(self) -> list:
        """Every tool this server offers this client (only those its permissions allow)."""
        tools: list = []
        cursor = None
        while True:
            answer = self.request("tools/list", {"cursor": cursor} if cursor else {})
            tools.extend(answer.get("tools", []))
            cursor = answer.get("nextCursor")
            if not cursor:
                return tools

    @contextlib.contextmanager
    def undo_group(self, label: str = "Script") -> Iterator["Client"]:
        """Joins every edit made inside the block into one undo step called ``label``.

        The group is ended when the block raises as well, so what the script did before it
        failed is still one step a person can take back.
        """
        self.call("history.begin_group")
        try:
            yield self
        finally:
            self.call("history.end_group", {"label": label})


# ----- Opening a session ------------------------------------------------------------------


def connect(project: str = ".", *, timeout: Optional[float] = 10.0, **options: Any) -> Client:
    """Attaches to a running editor (``ackee edit --mcp``) or player (``ackee run --mcp``).

    The editor wrote where it listens and the token to use into ``.ackee/mcp.json`` in the
    project; its own ``[mcp] allow`` decides what a script may do, and its edits land in the
    person's undo history.
    """
    path = os.path.join(project, ENDPOINT_FILE)
    try:
        with open(path, encoding="utf-8") as handle:
            endpoint = json.load(handle)
    except FileNotFoundError:
        raise McpError(
            f"cannot read `{path}`: start `ackee edit --mcp` or `ackee run --mcp` first"
        ) from None
    except ValueError as error:
        raise McpError(f"`{path}` is not JSON: {error}") from error
    try:
        port, token = int(endpoint["port"]), str(endpoint["token"])
    except (KeyError, TypeError, ValueError):
        raise McpError(f"`{path}` does not say where the editor listens") from None
    return Client(SocketTransport(port, token, timeout), **options)


def find_ackee(exe: Optional[str] = None) -> str:
    """The ``ackee`` program: ``exe``, then ``$ACKEE_EXE``, then ``ackee`` on the path."""
    found = exe or os.environ.get("ACKEE_EXE") or shutil.which("ackee")
    if not found:
        raise McpError("cannot find `ackee`: put it on the path, or set ACKEE_EXE")
    return found


def headless(project: str = ".", *, allow: Union[str, Sequence[str], None] = None,
             scene: Optional[str] = None, modules: Sequence[str] = (),
             exe: Optional[str] = None, env: Optional[dict] = None, **options: Any) -> Client:
    """Starts ``ackee mcp --stdio`` on a project, for a batch script with no window.

    ``allow`` replaces ``[mcp] allow`` (``"read,edit"`` or ``["read", "edit"]``); ``scene``
    opens another scene than the project's startup one; ``modules`` loads built gameplay
    modules so their components are reflected.
    """
    argv = [find_ackee(exe), "mcp", "--stdio", os.fspath(project)]
    if allow is not None:
        argv += ["--allow", allow if isinstance(allow, str) else ",".join(allow)]
    if scene is not None:
        argv += ["--scene", scene]
    for module in modules:
        argv += ["--module", os.fspath(module)]
    return Client(StdioTransport(argv, env=env), **options)
