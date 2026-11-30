# Copyright (c) 2026 Ackee Technologies LLC. SPDX-License-Identifier: MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE at the repository root).
"""Batch actions from the command line (Phase 84c): rename by rule, resize, reimport.

    python -I tools/python/examples/batch.py PROJECT rename --types Texture --prefix T_
    python -I tools/python/examples/batch.py PROJECT resize --folder textures --max-size 1024
    python -I tools/python/examples/batch.py PROJECT reimport --folder models
    python -I tools/python/examples/batch.py PROJECT rename --text rock --case snake --dry-run

Assets are chosen by ``--paths`` or a search (``--text``, ``--types``, ``--tags``,
``--folder``). Each action is one undo step. With ``--live`` the script drives the editor
open on the project (``ackee edit --mcp``) instead of a headless server, so the person
sees the change and can undo it; headless, the change is written to disk at once.
"""

import argparse
import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

import ackee  # noqa: E402


def selection(args):
    chosen = {}
    for name in ("paths", "types", "tags"):
        if getattr(args, name):
            chosen[name] = getattr(args, name)
    for name in ("text", "folder"):
        if getattr(args, name):
            chosen[name] = getattr(args, name)
    return chosen


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("project", help="the project folder (holds ackee.toml)")
    parser.add_argument("--live", action="store_true", help="drive the open editor")
    parser.add_argument("--dry-run", action="store_true", help="say what would change")
    parser.add_argument("--paths", nargs="*", default=[], help="assets by path")
    parser.add_argument("--text", help="words that must be in the path")
    parser.add_argument("--types", nargs="*", default=[], help="asset types")
    parser.add_argument("--tags", nargs="*", default=[], help="tags, all needed")
    parser.add_argument("--folder", help="only under this folder")
    actions = parser.add_subparsers(dest="action", required=True)

    rename = actions.add_parser("rename", help="rename by rule")
    rename.add_argument("--find", default=None)
    rename.add_argument("--replace", default=None)
    rename.add_argument("--case", choices=["lower", "upper", "snake"])
    rename.add_argument("--prefix")
    rename.add_argument("--suffix")
    rename.add_argument("--number-from", type=int)
    rename.add_argument("--number-digits", type=int)

    resize = actions.add_parser("resize", help="set textures' largest cooked size")
    resize.add_argument("--max-size", type=int)
    resize.add_argument("--scale", type=float)
    resize.add_argument("--downlevel", type=int)

    actions.add_parser("reimport", help="import models again from their sources")

    args = parser.parse_args(argv)
    open_editor = ackee.connect if args.live else ackee.headless
    options = {} if args.live else {"allow": "read,edit"}
    with open_editor(args.project, **options) as editor:
        chosen = selection(args)
        if args.action == "rename":
            rule = {key: value for key, value in {
                "find": args.find, "replace": args.replace, "case": args.case,
                "prefix": args.prefix, "suffix": args.suffix,
                "number_from": args.number_from, "number_digits": args.number_digits,
            }.items() if value is not None}
            result = editor.batch.rename(dry_run=args.dry_run, **chosen, **rule)
        elif args.action == "resize":
            size = {key: value for key, value in {
                "max_size": args.max_size, "scale": args.scale, "downlevel": args.downlevel,
            }.items() if value is not None}
            result = editor.batch.resize(dry_run=args.dry_run, **chosen, **size)
        else:
            result = editor.batch.reimport(dry_run=args.dry_run, **chosen)
    json.dump(result, sys.stdout, indent=2)
    sys.stdout.write("\n")
    return 1 if result.get("failed") else 0


if __name__ == "__main__":
    sys.exit(main())
