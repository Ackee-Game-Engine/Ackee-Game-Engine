"""Builds every model of the island and exports it as glTF.

    G:/Blender/blender.exe --background --factory-startup \\
        --python tools/blender_art/island/build.py -- --out tools/blender_art/island/export

Run with Blender 5.2.2 (the villa's README says why the version is pinned) after `textures.py`,
whose foliage atlases this embeds. Writes one `.glb` per model into `--out` and `counts.json`
beside them (each model's triangles, which the budgets in README.md are checked against).
`--only a,b` builds just those models.

The builders are the villa's (`tools/blender_art/villa/lib.py`), loaded from there. The `.glb`
files are the import's sources: `import.sh` brings them into `samples/terrain_assets/models`
through `ackee import`, and `dress.py` writes where the scene puts them.
"""

from __future__ import annotations

import json
import os
import struct
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
for path in (HERE, os.path.join(os.path.dirname(HERE), "villa")):
    if path not in sys.path:
        sys.path.insert(0, path)

import bpy  # noqa: E402

import lib  # noqa: E402
import plants  # noqa: E402
import shapes  # noqa: E402
import structures  # noqa: E402

COPYRIGHT = "Made for the Ackee engine's island sample; CC0 1.0"
ATLAS = os.path.join(HERE, "export", "atlas")

# Factors only: the textures are named by samples/terrain_assets/materials.
ROCK = ("Rock", (0.27, 0.25, 0.235, 1.0), 0.86, 0.0)
WOOD = ("Wood", (0.33, 0.3, 0.26, 1.0), 0.84, 0.0)
WHITEWASH = ("Whitewash", (0.78, 0.76, 0.7, 1.0), 0.9, 0.0)
IRON = ("Iron", (0.06, 0.1, 0.08, 1.0), 0.55, 0.6)
GLASS = ("Glass", (0.05, 0.07, 0.08, 1.0), 0.05, 0.0)
MASONRY = ("Masonry", (0.46, 0.42, 0.36, 1.0), 0.88, 0.0)

# The rocks: (name, seed, size, keyword arguments). Boulders and beach rocks are knobbly; the
# cliffs are tall slabs with strata, set into the cap's steep slopes.
ROCKS = [
    ("rock_a", 11, (2.6, 1.7, 2.2), {}),
    ("rock_b", 23, (1.6, 1.1, 1.3), {"bumps": 0.28, "cuts": 9}),
    ("rock_c", 37, (3.4, 2.6, 2.9), {"cuts": 6, "cut_depth": 0.72}),
    ("rock_flat", 41, (3.2, 0.9, 2.4), {"cuts": 5, "flat_base": -0.1}),
    ("cliff_a", 53, (14.0, 9.0, 6.0), {"subdivisions": 5, "bumps": 0.2, "frequency": 3.0,
                                       "stretch": 0.22, "strata": 0.035, "strata_count": 5.0,
                                       "cuts": 9, "cut_depth": 0.7, "tile": 3.0}),
    ("cliff_b", 67, (10.0, 12.0, 6.5), {"subdivisions": 5, "bumps": 0.22, "frequency": 3.4,
                                        "stretch": 0.2, "strata": 0.03, "strata_count": 6.0,
                                        "cuts": 8, "cut_depth": 0.74, "tile": 3.0}),
]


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


def textured_material(name: str, image_file: str, roughness: float):
    """A material wearing an image as its base colour and alpha, which the glTF exporter
    embeds: a foliage layer draws its model's own material."""
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nodes = mat.node_tree.nodes
    bsdf = nodes.get("Principled BSDF")
    bsdf.inputs["Roughness"].default_value = roughness
    bsdf.inputs["Metallic"].default_value = 0.0
    tex = nodes.new("ShaderNodeTexImage")
    image = bpy.data.images.load(os.path.join(ATLAS, image_file))
    image.colorspace_settings.name = "sRGB"
    tex.image = image
    tex.interpolation = "Linear"
    mat.node_tree.links.new(tex.outputs["Color"], bsdf.inputs["Base Color"])
    mat.node_tree.links.new(tex.outputs["Alpha"], bsdf.inputs["Alpha"])
    return mat


def export_glb(obj, path: str, images: bool) -> None:
    bpy.ops.object.select_all(action="DESELECT")
    obj.select_set(True)
    bpy.context.view_layer.objects.active = obj
    bpy.ops.export_scene.gltf(
        filepath=path,
        export_format="GLB",
        use_selection=True,
        export_yup=True,
        export_apply=True,
        export_texcoords=True,
        export_normals=True,
        export_tangents=False,
        export_materials="EXPORT",
        export_image_format="AUTO" if images else "NONE",
        export_animations=False,
        export_cameras=False,
        export_lights=False,
        export_extras=False,
        export_copyright=COPYRIGHT,
        export_draco_mesh_compression_enable=False,
        will_save_settings=False,
    )


def foliage_material_flags(path: str, mask: bool) -> None:
    """Rewrites a glTF binary's materials as double-sided, and alpha-masked at one half where
    the leaves are cut out by the alpha. The exporter's own choice of alpha mode depends on how
    the node tree is drawn; this says it outright."""
    with open(path, "rb") as f:
        data = f.read()
    magic, version, _ = struct.unpack_from("<III", data, 0)
    assert magic == 0x46546C67 and version == 2, path
    json_len, json_type = struct.unpack_from("<II", data, 12)
    assert json_type == 0x4E4F534A
    doc = json.loads(data[20:20 + json_len].decode("utf-8"))
    rest = data[20 + json_len:]
    for material in doc.get("materials", []):
        material["doubleSided"] = True
        if mask:
            material["alphaMode"] = "MASK"
            material["alphaCutoff"] = 0.5
        else:
            material.pop("alphaMode", None)
            material.pop("alphaCutoff", None)
    text = json.dumps(doc, separators=(",", ":")).encode("utf-8")
    text += b" " * ((4 - len(text) % 4) % 4)
    total = 12 + 8 + len(text) + len(rest)
    with open(path, "wb") as f:
        f.write(struct.pack("<III", magic, version, total))
        f.write(struct.pack("<II", len(text), json_type))
        f.write(text)
        f.write(rest)


def export(builder: lib.Builder, materials: list, out: str, name: str, counts: dict,
           foliage: tuple[str, float, bool] | None = None) -> None:
    lib.clear_scene()
    for image in list(bpy.data.images):
        bpy.data.images.remove(image)
    if foliage is None:
        obj = lib.make_object(builder, materials)
    else:
        obj = lib.make_object(builder, [])
        image_file, roughness, mask = foliage
        obj.data.materials.append(textured_material(materials[0][0], image_file, roughness))
    obj.name = name
    obj.data.name = name
    path = os.path.join(out, name + ".glb")
    export_glb(obj, path, foliage is not None)
    if foliage is not None:
        foliage_material_flags(path, foliage[2])
    counts[name] = builder.triangles()
    print(f"{name}: {builder.triangles()} triangles -> {path}")


def main() -> None:
    out, only = args()
    os.makedirs(out, exist_ok=True)

    def wanted(name: str) -> bool:
        return not only or name in only

    counts: dict[str, int] = {}
    for name, seed, size, kw in ROCKS:
        if wanted(name):
            export(shapes.rock(name, seed, size, **kw), [ROCK], out, name, counts)
    if wanted("boulder"):
        export(shapes.round_boulder("boulder", 79, 0.5), [ROCK], out, "boulder", counts)

    # The levels are named for their distance, not `_lod1`: the import reads a node named
    # `<name>_LOD<n>` as an authored level of `<name>` (Phase 24's naming conventions).
    for level, name in enumerate(("palm", "palm_mid", "palm_far")):
        if wanted(name):
            export(plants.palm(level), [("Palm", (1, 1, 1, 1), 0.75, 0.0)], out, name, counts,
                   (("palm_atlas.png", "palm_atlas_256.png", "palm_atlas_128.png")[level], 0.75, True))
    for level, name in enumerate(("bush", "bush_far")):
        if wanted(name):
            export(plants.bush(level), [("SeaGrape", (1, 1, 1, 1), 0.6, 0.0)], out, name, counts,
                   (("bush_atlas.png", "bush_atlas_128.png")[level], 0.6, True))
    for level, name in ((0, "grass_tuft"), (1, "grass_tuft_far")):
        if wanted(name):
            export(plants.tuft(level), [("Grass", (1, 1, 1, 1), 0.85, 0.0)], out, name, counts,
                   ("grass_blade.png", 0.85, False))

    if wanted("jetty"):
        export(structures.jetty(), [WOOD], out, "jetty", counts)
    for variant in (0, 1):
        name = f"driftwood_{variant}"
        if wanted(name):
            export(structures.driftwood(variant), [WOOD], out, name, counts)
    parts = structures.lighthouse()
    for key, mat in (("tower", WHITEWASH), ("iron", IRON), ("glass", GLASS)):
        name = f"lighthouse_{key}"
        if wanted(name):
            export(parts[key], [mat], out, name, counts)
    if wanted("ruin"):
        export(structures.ruin(), [MASONRY], out, "ruin", counts)

    if not only:
        with open(os.path.join(out, "counts.json"), "w", encoding="utf-8") as f:
            json.dump(counts, f, indent=1, sort_keys=True)
    print("built", len(counts), "models,", sum(counts.values()), "source triangles")


main()
