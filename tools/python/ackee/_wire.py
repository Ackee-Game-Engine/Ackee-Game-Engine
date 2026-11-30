# Copyright (c) 2026 Ackee Technologies LLC. SPDX-License-Identifier: MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE at the repository root).
"""The wire format: newline-delimited JSON-RPC 2.0, and the arguments a wrapper sends.

Every message is one line of UTF-8 JSON, as ``ackee mcp`` reads and writes them over stdio
and as a running editor's socket carries them.
"""

from __future__ import annotations

import json
from typing import Any


class _Unset:
    """The default of an optional argument: left out of the call unless given.

    ``None`` cannot be the default, because some tools read ``null`` as an answer of its
    own (taking a setting away, for one).
    """

    _instance = None

    def __new__(cls) -> "_Unset":
        if cls._instance is None:
            cls._instance = super().__new__(cls)
        return cls._instance

    def __repr__(self) -> str:
        return "UNSET"

    def __bool__(self) -> bool:
        return False


#: An argument that was not given.
UNSET: Any = _Unset()


def pack(*pairs: tuple[str, Any]) -> dict[str, Any]:
    """The arguments of a call: each ``(wire name, value)`` pair that was given."""
    return {name: value for name, value in pairs if value is not UNSET}


def encode(message: dict[str, Any]) -> bytes:
    """One message as a line, without its newline."""
    return json.dumps(message, ensure_ascii=False, separators=(",", ":")).encode("utf-8")


def decode(line: bytes) -> Any:
    """One line as a message."""
    return json.loads(line.decode("utf-8"))
