# Copyright (c) 2026 Ackee Technologies LLC. SPDX-License-Identifier: MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE at the repository root).
"""Renames the scene's crates in order and lines them up, as one undo step, then saves.

    python -I tools/python/examples/tidy_crates.py PROJECT [--live] [--no-save]

A small scene script: ``crates/ackee_cli/tests/python_scripts.rs`` runs it on one copy of
the demo and makes the same edits through the editor core on another, and the two saved
scenes are the same file.
"""

import argparse
import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

import ackee  # noqa: E402


def tidy(editor):
    crates = sorted(editor.scene.find("Crate")["rows"], key=lambda row: row["label"])
    with editor.undo_group("Tidy the crates"):
        for index, row in enumerate(crates):
            editor.scene.rename(row["id"], f"crate_{index + 1:02}")
            editor.scene.set_transform(row["id"], position=[2.0 * index, 0.5, 8.0])
    return len(crates)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("project")
    parser.add_argument("--live", action="store_true", help="drive the open editor")
    parser.add_argument("--no-save", action="store_true")
    args = parser.parse_args(argv)
    open_editor = ackee.connect if args.live else ackee.headless
    options = {} if args.live else {"allow": "read,edit"}
    with open_editor(args.project, **options) as editor:
        count = tidy(editor)
        history = editor.scene.history()
        if not args.no_save:
            editor.scene.save()
    json.dump({"crates": count, "undo": history["undo"], "stack": history["stack"]},
              sys.stdout)
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
