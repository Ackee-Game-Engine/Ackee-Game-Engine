# Copyright (c) 2026 Ackee Technologies LLC. SPDX-License-Identifier: MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE at the repository root).
"""Scripts against a real headless server, ``ackee mcp --stdio`` on a copy of the demo.

These need the ``ackee`` program: ``$ACKEE_EXE``, or ``ackee`` on the path. Without it they
are skipped. ``crates/ackee_cli/tests/python_scripts.rs`` runs them with the one Cargo built:

    ACKEE_EXE=target/debug/ackee python -I -m unittest discover -s tools/python/tests
"""

import os
import shutil
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))

import ackee  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
DEMO = os.path.join(ROOT, "samples", "demo_assets")

MANIFEST = """[project]
name = "python_demo"
language = "rust"

[game]
scene = "assets/level.ron"
input = "assets/input.ron"
"""


def available():
    try:
        return os.path.exists(ackee.find_ackee())
    except ackee.McpError:
        return False


def demo_project():
    """A private copy of the demo assets with a project around them."""
    project = tempfile.mkdtemp(prefix="ackee-py-headless-")
    shutil.copytree(DEMO, os.path.join(project, "assets"),
                    ignore=shutil.ignore_patterns("saves"))
    with open(os.path.join(project, "ackee.toml"), "w", encoding="utf-8") as handle:
        handle.write(MANIFEST)
    return project


def ids_named(client, *names):
    rows = client.scene.hierarchy(limit=2000)["rows"]
    found = {row["label"]: row["id"] for row in rows}
    return [found[name] for name in names]


@unittest.skipUnless(available(), "needs the ackee program (set ACKEE_EXE)")
class HeadlessTests(unittest.TestCase):
    def setUp(self):
        self.project = demo_project()
        self.addCleanup(shutil.rmtree, self.project, True)

    def test_a_scripts_edits_undo_in_one_step(self):
        with ackee.headless(self.project, allow="read,edit") as client:
            before = client.scene.hierarchy(limit=2000)
            crate, other = ids_named(client, "Crate1", "Crate2")
            with client.undo_group("Line up the crates"):
                client.scene.rename(crate, "CrateA")
                client.scene.rename(other, "CrateB")
                client.scene.set_transform(crate, position=[0.0, 0.5, 6.0])
                client.scene.set_transform(other, position=[1.5, 0.5, 6.0])
            after = client.scene.hierarchy(limit=2000)
            labels = [row["label"] for row in after["rows"]]
            self.assertIn("CrateA", labels)
            self.assertIn("CrateB", labels)

            history = client.scene.history()
            self.assertEqual(history["undo"], "Line up the crates")
            self.assertEqual(history["stack"].count("Line up the crates"), 1)

            client.scene.undo()
            self.assertEqual(client.scene.hierarchy(limit=2000)["rows"],
                             before["rows"])
            self.assertIsNone(client.scene.history()["undo"])
            client.scene.redo()
            self.assertEqual(client.scene.hierarchy(limit=2000)["rows"],
                             after["rows"])
            moved = client.scene.entity(crate)
            self.assertAlmostEqual(moved["transform"]["position"][2], 6.0, places=4)

    def test_a_group_ended_by_an_exception_is_still_one_step(self):
        with ackee.headless(self.project, allow="read,edit") as client:
            (crate,) = ids_named(client, "Crate3")
            with self.assertRaises(ackee.ToolError):
                with client.undo_group("Half a script"):
                    client.scene.rename(crate, "Halfway")
                    client.scene.rename(123456789, "Nobody")
            self.assertEqual(client.scene.history()["undo"], "Half a script")

    def test_the_permission_tiers_hold(self):
        with ackee.headless(self.project, allow="read") as client:
            (crate,) = ids_named(client, "Crate1")
            with self.assertRaises(ackee.PermissionDenied) as denied:
                client.scene.rename(crate, "Nope")
            self.assertEqual(denied.exception.permission, "edit")
            names = {tool["name"] for tool in client.list_tools()}
            self.assertIn("scene.hierarchy", names)
            self.assertNotIn("scene.rename", names)

    def test_batch_actions_run_from_a_script(self):
        with ackee.headless(self.project, allow="read,edit") as client:
            plan = client.batch.rename(types=["Sound"], prefix="sfx_", dry_run=True)
            self.assertTrue(plan["dryRun"])
            self.assertIn({"path": "sounds/jump.wav", "to": "sounds/sfx_jump.wav"},
                          plan["changes"])
            self.assertTrue(os.path.exists(os.path.join(self.project, "assets/sounds/jump.wav")))

            done = client.batch.rename(types=["Sound"], prefix="sfx_")
            self.assertEqual(done["undo"], "Rename 3 Assets by Rule")
            self.assertTrue(os.path.exists(
                os.path.join(self.project, "assets/sounds/sfx_jump.wav")))
            client.scene.undo()
            self.assertTrue(os.path.exists(os.path.join(self.project, "assets/sounds/jump.wav")))

            resized = client.batch.resize(paths=["textures/grid.png", "level.ron"], max_size=64)
            self.assertEqual(resized["skipped"], ["level.ron"])
            self.assertEqual(resized["undo"], "Resize 1 Texture")
            settings = client.assets.settings_get("textures/grid.png")
            self.assertEqual(settings["settings"]["max_size"]["full"], 64)


if __name__ == "__main__":
    unittest.main()
