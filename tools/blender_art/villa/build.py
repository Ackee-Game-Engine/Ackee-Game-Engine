"""Builds every model of the villa and exports it as glTF.

    G:/Blender/blender.exe --background --factory-startup \\
        --python tools/blender_art/villa/build.py -- --out tools/blender_art/villa/export

Run with Blender 5.2.2 (README.md says why the version is pinned). Writes one `.glb` per model
into `--out`, and `placements.json` beside them: where the scene puts the thirty-two columns,
the twenty statues and the cypresses, and how many triangles each model came to, which is what
the budgets in README.md are checked against. `--only a,b` builds just those models.

The `.glb` files are the import's sources: `import.sh` brings them into
`samples/villa_assets/models` through `ackee import`, which records each one's settings.
"""

from __future__ import annotations

import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
if HERE not in sys.path:
    sys.path.insert(0, HERE)

import bpy  # noqa: E402

import architecture  # noqa: E402
import lib  # noqa: E402
import orders  # noqa: E402
import props  # noqa: E402
import statues  # noqa: E402

COPYRIGHT = "Made for the Ackee engine's villa sample; CC0 1.0"

# Architecture: one model per material, each wearing the material the scene names for it.
ARCH_MATERIALS = {
    "plaster": ("Plaster", (0.8, 0.74, 0.62, 1.0), 0.86, 0.0),
    "stone": ("Stone", (0.7, 0.64, 0.52, 1.0), 0.72, 0.0),
    "roof": ("Roof", (0.5, 0.21, 0.11, 1.0), 0.8, 0.0),
    "paving": ("Paving", (0.66, 0.61, 0.52, 1.0), 0.7, 0.0),
    "terrazzo": ("Terrazzo", (0.62, 0.47, 0.4, 1.0), 0.24, 0.0),
    "fresco_wall": ("FrescoWall", (0.8, 0.75, 0.66, 1.0), 0.85, 0.0),
    "fresco_dome": ("FrescoDome", (0.75, 0.75, 0.72, 1.0), 0.85, 0.0),
    "doors": ("Walnut", (0.22, 0.12, 0.065, 1.0), 0.55, 0.0),
    "shutters": ("Shutters", (0.12, 0.16, 0.12, 1.0), 0.6, 0.0),
    "lawn": ("Lawn", (0.075, 0.13, 0.035, 1.0), 0.9, 0.0),
    "gravel": ("Gravel", (0.62, 0.58, 0.5, 1.0), 0.88, 0.0),
    "oculus": ("Oculus", (1.0, 1.0, 1.0, 1.0), 1.0, 0.0),
}

STATUE_TRIANGLES = 20000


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


def export(builder: lib.Builder, materials: list, out: str, name: str, counts: dict) -> None:
    lib.clear_scene()
    obj = lib.make_object(builder, materials)
    obj.name = name
    obj.data.name = name
    path = os.path.join(out, name + ".glb")
    lib.export_glb(obj, path, COPYRIGHT)
    counts[name] = builder.triangles()
    print(f"{name}: {builder.triangles()} triangles -> {path}")


def main() -> None:
    out, only = args()
    os.makedirs(out, exist_ok=True)

    def wanted(name: str) -> bool:
        return not only or name in only

    counts: dict[str, int] = {}
    placements: dict = {}

    m, columns, statue_spots, trees = architecture.build()
    for key, builder in m.items():
        name = "villa_" + key
        if wanted(name) and builder.faces:
            export(builder, [ARCH_MATERIALS[key]], out, name, counts)
    placements["columns"] = [{"position": list(p), "yaw": yaw} for (p, yaw) in columns]
    poses = ["statue_a", "statue_b", "statue_c"]
    placements["statues"] = [{"position": list(p), "yaw": yaw, "model": poses[i % 3]}
                             for i, (p, yaw) in enumerate(statue_spots)]
    placements["trees"] = [{"position": list(p), "scale": s} for (p, s) in trees]

    if wanted("column"):
        export(orders.column(), [("Stone", (0.7, 0.64, 0.52, 1.0), 0.72, 0.0)], out, "column",
               counts)

    for name, make in props.ALL.items():
        if wanted(name):
            builder, mats = make()
            export(builder, mats, out, name, counts)

    for name in poses:
        if wanted(name):
            lib.clear_scene()
            obj, _ = statues.build(name, STATUE_TRIANGLES)
            mat = bpy.data.materials.new("Stone")
            mat.use_nodes = True
            bsdf = mat.node_tree.nodes.get("Principled BSDF")
            bsdf.inputs["Base Color"].default_value = (0.7, 0.64, 0.52, 1.0)
            bsdf.inputs["Roughness"].default_value = 0.72
            obj.data.materials.append(mat)
            path = os.path.join(out, name + ".glb")
            lib.export_glb(obj, path, COPYRIGHT)
            tris = sum(len(p.vertices) - 2 for p in obj.data.polygons)
            counts[name] = tris
            print(f"{name}: {tris} triangles -> {path}")

    placements["triangles"] = counts
    if not only:
        with open(os.path.join(out, "placements.json"), "w", encoding="utf-8") as f:
            json.dump(placements, f, indent=1, sort_keys=True)
    print("built", len(counts), "models,", sum(counts.values()), "source triangles")


main()
