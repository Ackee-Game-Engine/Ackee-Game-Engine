# Copyright (c) 2026 Ackee Technologies LLC. SPDX-License-Identifier: MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE at the repository root).
"""The generated wrappers: every tool is a method that sends its arguments under the names
the server's table gives them, and leaves out what was not given.

    python -I -m unittest discover -s tools/python/tests
"""

import inspect
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))

import ackee  # noqa: E402
from ackee import _tools  # noqa: E402
from ackee._wire import UNSET, pack  # noqa: E402


class Recorder:
    """Stands in for a client: keeps each call instead of sending it."""

    def __init__(self):
        self.calls = []

    def call(self, name, arguments=None):
        self.calls.append((name, arguments))
        return {"ok": True}


def method_of(tools, name):
    area, verb = name.split(".", 1)
    area_object = getattr(tools, _tools_identifier(area))
    return getattr(area_object, _tools_identifier(verb))


def _tools_identifier(name):
    out = "".join(c if c.isalnum() else "_" for c in name)
    if out[:1].isdigit():
        out = "_" + out
    import keyword
    if keyword.iskeyword(out) or out == "self":
        out += "_"
    return out


class WrapperTests(unittest.TestCase):
    def test_unset_arguments_are_left_out_and_none_is_sent(self):
        self.assertEqual(pack(("a", 1), ("b", UNSET), ("c", None)), {"a": 1, "c": None})
        self.assertFalse(UNSET)
        self.assertEqual(repr(UNSET), "UNSET")

    def test_every_tool_is_a_method_with_its_required_arguments_first(self):
        tools = _tools.Tools(Recorder())
        for name, entry in _tools.TOOLS.items():
            method = method_of(tools, name)
            signature = inspect.signature(method)
            positional = [p.name for p in signature.parameters.values()
                          if p.kind == p.POSITIONAL_OR_KEYWORD]
            keyword = [p.name for p in signature.parameters.values()
                       if p.kind == p.KEYWORD_ONLY]
            required = [_tools_identifier(p) for p, needed in entry["params"].items() if needed]
            optional = [_tools_identifier(p) for p, needed in entry["params"].items()
                        if not needed]
            self.assertEqual(positional, required, name)
            self.assertEqual(sorted(keyword), sorted(optional), name)
            self.assertIn(f"``{name}``", method.__doc__, name)

    def test_a_call_sends_wire_names_in_the_tables_order(self):
        recorder = Recorder()
        tools = _tools.Tools(recorder)
        tools.scene.rename(7, "Door")
        tools.batch.rename(types=["Texture"], prefix="T_", dry_run=True)
        self.assertEqual(recorder.calls[0], ("scene.rename", {"entity": 7, "name": "Door"}))
        self.assertEqual(recorder.calls[1], (
            "batch.rename", {"types": ["Texture"], "prefix": "T_", "dry_run": True}))

    def test_reserved_words_get_an_underscore(self):
        self.assertTrue(hasattr(_tools.AssetsTools, "import_"))
        self.assertIn("assets.import", _tools.TOOLS)

    def test_the_client_reaches_the_areas_and_the_package_exports_them(self):
        for area in _tools.AREAS:
            self.assertTrue(hasattr(_tools.Tools(Recorder()), area), area)
        for name in ackee.__all__:
            self.assertTrue(hasattr(ackee, name), name)
        self.assertEqual(
            _tools.TOOLS["history.begin_group"]["requires"], ["edit"])
        self.assertTrue(_tools.TOOLS["vcs.status"]["read_only"])


if __name__ == "__main__":
    unittest.main()
