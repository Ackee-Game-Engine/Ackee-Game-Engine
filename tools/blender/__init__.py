# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Ackee Engine
"""Package entry point, so this directory installs as a Blender extension.

All of the add-on is in `ackee_character.py`; this file only hands Blender the
`register` and `unregister` it looks for at the root of an extension.
"""

from . import ackee_character

bl_info = ackee_character.bl_info


def register() -> None:
    ackee_character.register()


def unregister() -> None:
    ackee_character.unregister()
