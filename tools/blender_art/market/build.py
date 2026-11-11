"""Builds every model of the night market and exports it as glTF.

    G:/Blender/blender.exe --background --factory-startup \
        --python tools/blender_art/market/build.py -- --out tools/blender_art/market/export

Run with Blender 5.2.2 (the villa's README says why the version is pinned). Writes one `.glb`
per model into `--out` and `counts.json` beside them (each model's triangles, which the budgets
in README.md are checked against). `--only a,b` builds just those models.

The builders are the villa's (`tools/blender_art/villa/lib.py`), loaded from there, and the
models carry material factors only: their maps are named by `samples/lights_assets/materials`.
`import.sh` brings the `.glb` files into `samples/lights_assets/models` through `ackee import`.
"""

from __future__ import annotations

import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
for path in (HERE, os.path.join(os.path.dirname(HERE), "villa")):
    if path not in sys.path:
        sys.path.insert(0, path)

import lib  # noqa: E402
import models  # noqa: E402

COPYRIGHT = "Made for the Ackee engine's night market sample; CC0 1.0"

MODELS = {
    "stall_frame": (models.stall_frame, ("StallWood", (0.17, 0.1, 0.06, 1.0), 0.7, 0.0)),
    "stall_awning": (models.stall_awning, ("Canvas", (0.5, 0.05, 0.035, 1.0), 0.85, 0.0)),
    "crates": (models.crates, ("Pine", (0.52, 0.38, 0.22, 1.0), 0.8, 0.0)),
    "produce": (models.produce, ("Produce", (0.6, 0.4, 0.1, 1.0), 0.5, 0.0)),
    "grill": (models.grill, ("Lamp", (0.03, 0.03, 0.03, 1.0), 0.5, 0.0)),
    "lantern": (models.lantern, ("Lantern", (0.85, 0.8, 0.68, 1.0), 0.8, 0.0)),
    "stall_lamp": (models.stall_lamp, ("Lamp", (0.03, 0.03, 0.03, 1.0), 0.5, 0.0)),
    "cables": (models.cables, ("Cable", (0.02, 0.02, 0.02, 1.0), 0.6, 0.0)),
    "festoon": (models.festoon, ("Bulb", (0.9, 0.85, 0.7, 1.0), 0.2, 0.0)),
    "signboard": (models.signboard, ("Sign", (0.4, 0.1, 0.05, 1.0), 0.4, 0.0)),
    "street": (models.street, ("Cobbles", (0.33, 0.31, 0.3, 1.0), 0.7, 0.0)),
}


def args() -> tuple[str, set[str]]:
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    out = os.path.join(HERE, "export")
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
    for name, (make, material) in MODELS.items():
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
    if not only:
        with open(os.path.join(out, "counts.json"), "w", encoding="utf-8") as f:
            json.dump(counts, f, indent=1, sort_keys=True)
    print("built", len(counts), "models,", sum(counts.values()), "source triangles")


main()
