# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Ackee Technologies LLC
"""Package entry point, so this directory installs as a Blender extension.

The character export is `ackee_character.py` and the live link (Export to Ackee,
and sending the selection to a running editor) is `ackee_livelink.py`; this file
only hands Blender the `register` and `unregister` it looks for at the root of
an extension.
"""

from . import ackee_character, ackee_livelink

bl_info = ackee_character.bl_info


def register() -> None:
    ackee_character.register()
    ackee_livelink.register()


def unregister() -> None:
    ackee_livelink.unregister()
    ackee_character.unregister()
