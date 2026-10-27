"""Builds every model of the starter pack (Phase 91d) and exports it as glTF.

    G:/Blender/blender.exe --background --factory-startup \
        --python tools/blender_art/starter/build.py -- [--out DIR] [--only a,b]

Run with Blender 5.2.2 (the villa's README says why the version is pinned). Writes one `.glb`
per model straight into `samples/starter_assets/models` (or `--out`), and `counts.json` beside
the scripts (each model's triangles). The builders are the villa's
(`tools/blender_art/villa/lib.py`), loaded from there; the props carry material factors only and
their maps are named by the pack's material files. The mannequin is `character.py`'s.
"""

from __future__ import annotations

import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
for path in (HERE, os.path.join(os.path.dirname(HERE), "villa")):
    if path not in sys.path:
        sys.path.insert(0, path)

import character  # noqa: E402
import lib  # noqa: E402
import models  # noqa: E402

COPYRIGHT = "Made for the Ackee engine's starter pack; CC0 1.0"

PROPS = {
    "crate": (models.crate, ("Wood", (0.6, 0.45, 0.3, 1.0), 0.8, 0.0)),
    "barrel": (models.barrel, ("Metal", (0.5, 0.12, 0.08, 1.0), 0.45, 0.6)),
    "rock": (models.rock, ("Rock", (0.5, 0.5, 0.48, 1.0), 0.88, 0.0)),
    "pillar": (models.pillar, ("Rock", (0.5, 0.5, 0.48, 1.0), 0.88, 0.0)),
    "pine_trunk": (models.pine_trunk, ("Bark", (0.35, 0.25, 0.18, 1.0), 0.95, 0.0)),
    "pine_crown": (models.pine_crown, ("Leaves", (0.15, 0.35, 0.18, 1.0), 0.85, 0.0)),
    "target": (models.target, ("Target", (0.8, 0.7, 0.6, 1.0), 0.7, 0.0)),
    "gem": (models.gem, ("Gem", (0.2, 0.9, 0.5, 1.0), 0.15, 0.0)),
    "campfire_logs": (models.campfire_logs, ("Bark", (0.35, 0.25, 0.18, 1.0), 0.95, 0.0)),
    "campfire_stones": (models.campfire_stones, ("Rock", (0.5, 0.5, 0.48, 1.0), 0.88, 0.0)),
    "wall": (models.wall, ("Brick", (0.6, 0.3, 0.22, 1.0), 0.9, 0.0)),
}


def args() -> tuple[str, set[str]]:
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    out = os.path.join(ROOT, "samples", "starter_assets", "models")
    only: set[str] = set()
    i = 0
    while i < len(argv):
        if argv[i] == "--out":
            out = argv[i + 1]
            i += 2
        elif argv[i] == "--only":
            only = set(argv[i + 1].split(","))
            i += 2
        else:
            raise SystemExit(f"unknown argument {argv[i]}")
    return os.path.abspath(out), only


def main() -> None:
    out, only = args()
    os.makedirs(out, exist_ok=True)
    counts: dict[str, int] = {}
    for name, (make, material) in PROPS.items():
        if only and name not in only:
            continue
        builder = make()
        lib.clear_scene()
        obj = lib.make_object(builder, [material])
        obj.name = name
        obj.data.name = name
        path = os.path.join(out, name + ".glb")
        lib.export_glb(obj, path, COPYRIGHT)
        counts[name] = builder.triangles()
        print(f"{name}: {builder.triangles()} triangles -> {path}")
    if not only or "mannequin" in only:
        import bpy

        lib.clear_scene()
        for armature in list(bpy.data.armatures):
            bpy.data.armatures.remove(armature)
        for action in list(bpy.data.actions):
            bpy.data.actions.remove(action)
        rig, mesh, triangles = character.build()
        path = os.path.join(out, "mannequin.glb")
        character.export(rig, mesh, path, COPYRIGHT)
        counts["mannequin"] = triangles
        print(f"mannequin: {triangles} triangles -> {path}")
    if not only:
        with open(os.path.join(HERE, "counts.json"), "w", encoding="utf-8") as f:
            json.dump(counts, f, indent=1, sort_keys=True)
    print("built", len(counts), "models,", sum(counts.values()), "triangles")


main()
