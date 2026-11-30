# Copyright (c) 2026 Ackee Technologies LLC. SPDX-License-Identifier: MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE at the repository root).
"""Pipeline scripting for the Ackee editor, over the Model Context Protocol (Phase 84a).

Standard library only, Python 3.9 or newer. Put ``tools/python`` on ``sys.path`` (or copy the
``ackee`` folder next to a script) and::

    import ackee

    # A batch script with no window: `ackee mcp --stdio` on the project.
    with ackee.headless("path/to/project", allow="read,edit") as editor:
        with editor.undo_group("Tidy the crates"):
            for row in editor.scene.find("Crate")["rows"]:
                editor.scene.rename(row["id"], row["label"].lower())
        editor.scene.save()

    # The editor a person has open (`ackee edit --mcp`): the same calls, the same undo.
    with ackee.connect("path/to/project") as editor:
        editor.batch.rename(types=["Texture"], prefix="T_", dry_run=True)

Every tool the server offers is a typed method, generated from the server's own
description table (``ackee._tools``); :meth:`Client.call` calls one by name.
"""

from ._tools import AREAS, PROTOCOL_VERSION, TOOLS, Tools
from ._wire import UNSET
from .client import (
    Client,
    McpError,
    PermissionDenied,
    SocketTransport,
    StdioTransport,
    ToolError,
    connect,
    find_ackee,
    headless,
)

__all__ = [
    "AREAS",
    "Client",
    "McpError",
    "PROTOCOL_VERSION",
    "PermissionDenied",
    "SocketTransport",
    "StdioTransport",
    "TOOLS",
    "ToolError",
    "Tools",
    "UNSET",
    "connect",
    "find_ackee",
    "headless",
]
