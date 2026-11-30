# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Ackee Technologies LLC
#
# This file is part of the Ackee character add-on for Blender. It is licensed
# GPL-3.0-or-later; see the LICENSE file beside it. It shares no code with the
# Ackee engine and talks to it only through the files described in
# docs/book/src/reference/character-sidecars.md.
"""Export a character from Blender for the Ackee engine.

The add-on writes one glTF binary (through Blender's own bundled exporter) and,
beside it, the side-car files the engine's importer reads: ARKit shape names,
LOD groups, hair grooms and cloth parameters. The file format of every side-car
is specified in the Ackee book under "Character side-car files".

Everything in this module that touches a file format is a plain function that
does not need Blender, so the format can be tested with the system Python:

    python tools/blender/tests/test_ackhair.py
"""

import os
import re
import struct
from dataclasses import dataclass, field

# Blender is optional at import time, so that the pure functions below can be
# imported and tested outside it. Every name that only exists inside Blender is
# stubbed, and the operator and panel classes are only registered by register(),
# which Blender alone calls.
try:  # pragma: no cover - exercised inside Blender only
    import bpy
    from bpy.props import BoolProperty, StringProperty
    from bpy.types import Operator, Panel, PropertyGroup
except ImportError:  # pragma: no cover - the path the unit tests take
    bpy = None

    def _stub_property(*_args, **_kwargs):
        return None

    BoolProperty = _stub_property
    StringProperty = _stub_property
    Operator = object
    Panel = object
    PropertyGroup = object

bl_info = {
    "name": "Ackee Character",
    "author": "Ackee Engine",
    "version": (1, 0, 0),
    "blender": (4, 2, 0),
    "location": "View3D > Sidebar > Ackee",
    "description": "Export a character and its side-cars for the Ackee engine",
    "category": "Import-Export",
    "doc_url": "https://github.com/Ackee-Game-Engine/Ackee-Game-Engine",
}

# ---------------------------------------------------------------------------
# Constants
# ---------------------------------------------------------------------------

#: The 52 ARKit blendshape names, alphabetical. This is the engine's facial
#: convention; see `ackee_asset::face::ARKIT_SHAPES`.
ARKIT_SHAPES: tuple = (
    "browDownLeft",
    "browDownRight",
    "browInnerUp",
    "browOuterUpLeft",
    "browOuterUpRight",
    "cheekPuff",
    "cheekSquintLeft",
    "cheekSquintRight",
    "eyeBlinkLeft",
    "eyeBlinkRight",
    "eyeLookDownLeft",
    "eyeLookDownRight",
    "eyeLookInLeft",
    "eyeLookInRight",
    "eyeLookOutLeft",
    "eyeLookOutRight",
    "eyeLookUpLeft",
    "eyeLookUpRight",
    "eyeSquintLeft",
    "eyeSquintRight",
    "eyeWideLeft",
    "eyeWideRight",
    "jawForward",
    "jawLeft",
    "jawOpen",
    "jawRight",
    "mouthClose",
    "mouthDimpleLeft",
    "mouthDimpleRight",
    "mouthFrownLeft",
    "mouthFrownRight",
    "mouthFunnel",
    "mouthLeft",
    "mouthLowerDownLeft",
    "mouthLowerDownRight",
    "mouthPressLeft",
    "mouthPressRight",
    "mouthPucker",
    "mouthRight",
    "mouthRollLower",
    "mouthRollUpper",
    "mouthShrugLower",
    "mouthShrugUpper",
    "mouthSmileLeft",
    "mouthSmileRight",
    "mouthStretchLeft",
    "mouthStretchRight",
    "mouthUpperUpLeft",
    "mouthUpperUpRight",
    "noseSneerLeft",
    "noseSneerRight",
    "tongueOut",
)

#: The mesh attribute the engine reads cloth weights from.
CLOTH_ATTRIBUTE: str = "_CLOTH"

#: The default vertex group cloth weights are painted into.
CLOTH_GROUP: str = "cloth"

#: Screen heights for the first four LOD levels; levels past this halve.
LOD_SCREEN_HEIGHTS: tuple = (1.0, 0.4, 0.15, 0.05)

#: Joint counts the engine cares about.
JOINTS_WARN: int = 192   # the Downlevel tier's uniform palette
JOINTS_ERROR: int = 256  # the engine refuses more

#: Influences per vertex the glTF exporter can carry (JOINTS_0 and JOINTS_1).
INFLUENCES_WARN: int = 8

ACKHAIR_MAGIC: bytes = b"ACKHAIR\0"
ACKHAIR_VERSION: int = 1
ACKHAIR_HEADER_SIZE: int = 64

LICENCE_REMINDER: str = "List this file and its licence in the LICENSES.md beside it."


# ---------------------------------------------------------------------------
# RON writing
# ---------------------------------------------------------------------------


def fmt_float(value: float) -> str:
    """Format a float for RON: six decimal places, trailing zeros removed.

    Always leaves a decimal point, so a RON parser reads it as a float and not
    as an integer, and never depends on the platform's repr.
    """
    text = f"{float(value):.6f}".rstrip("0")
    if text.endswith("."):
        text += "0"
    return text


def ron_string(value: str) -> str:
    """Quote a string for RON, escaping backslashes and double quotes."""
    escaped = value.replace("\\", "\\\\").replace('"', '\\"')
    return f'"{escaped}"'


# ---------------------------------------------------------------------------
# ARKit shape names
# ---------------------------------------------------------------------------


def fold_name(name: str) -> str:
    """Fold a shape key name for matching: lower case, no separators.

    `Jaw_Open`, `jawOpen`, `JAW OPEN` and `jaw.open` all fold to `jawopen`.
    """
    folded = name.lower()
    for character in ("_", "-", ".", " "):
        folded = folded.replace(character, "")
    return folded


_ARKIT_BY_FOLDED: dict = {fold_name(name): name for name in ARKIT_SHAPES}


def match_arkit_shapes(shape_key_names) -> tuple:
    """Match shape key names against the ARKit 52.

    Returns `(matched, missing)`: a dict from the shape key's name in the file
    to the ARKit name, and the sorted list of ARKit names no shape key folds to.
    Two shape keys may fold to one ARKit name; both are kept, and the engine
    drives them together.
    """
    matched: dict = {}
    for name in sorted(shape_key_names):
        arkit = _ARKIT_BY_FOLDED.get(fold_name(name))
        if arkit is not None:
            matched[name] = arkit
    found = set(matched.values())
    missing = [name for name in ARKIT_SHAPES if name not in found]
    return matched, sorted(missing)


def write_shapes_ron(matched: dict, missing) -> str:
    """The text of a `<stem>.shapes.ron` file."""
    lines = ["(", "    shapes: {"]
    for name in sorted(matched):
        lines.append(f"        {ron_string(name)}: {ron_string(matched[name])},")
    lines.append("    },")
    lines.append("    missing: [")
    for name in sorted(missing):
        lines.append(f"        {ron_string(name)},")
    lines.append("    ],")
    lines.append(")")
    return "\n".join(lines) + "\n"


# ---------------------------------------------------------------------------
# LOD groups
# ---------------------------------------------------------------------------

_LOD_SUFFIX = re.compile(r"^(?P<base>.+?)[ ._-]?lod(?P<level>\d+)$", re.IGNORECASE)


def parse_lod_name(object_name: str):
    """Split an object name into `(base, level)`, or `None` if it has no suffix.

    `Body_LOD0`, `Body.LOD0`, `Body-lod0` and `BodyLOD0` all give
    `("Body", 0)`. A name that is nothing but the suffix (`LOD0`) has no base
    and is not a LOD.
    """
    match = _LOD_SUFFIX.match(object_name)
    if match is None:
        return None
    return match.group("base"), int(match.group("level"))


def default_screen_height(level: int) -> float:
    """The screen height a LOD level takes when nothing overrides it."""
    if level < len(LOD_SCREEN_HEIGHTS):
        return LOD_SCREEN_HEIGHTS[level]
    height = LOD_SCREEN_HEIGHTS[-1]
    for _ in range(level - (len(LOD_SCREEN_HEIGHTS) - 1)):
        height *= 0.5
    return height


def group_lods(meshes) -> list:
    """Group `(object_name, mesh_name, screen_height_override)` into levels.

    `screen_height_override` is the mesh's `ackee_screen_height` custom property
    or `None`. Objects whose names carry no LOD suffix are left out. The result
    is a sorted list of `{"level", "meshes", "screen_height"}` dicts, the mesh
    names sorted; when more than one mesh of a level carries an override, the
    one on the first mesh in that sorted order wins.
    """
    by_level: dict = {}
    for object_name, mesh_name, override in meshes:
        parsed = parse_lod_name(object_name)
        if parsed is None:
            continue
        _base, level = parsed
        by_level.setdefault(level, []).append((mesh_name, override))

    levels = []
    for level in sorted(by_level):
        entries = sorted(by_level[level], key=lambda entry: entry[0])
        screen_height = default_screen_height(level)
        for _mesh_name, override in entries:
            if override is not None:
                screen_height = float(override)
                break
        names = []
        for mesh_name, _override in entries:
            if mesh_name not in names:
                names.append(mesh_name)
        levels.append(
            {"level": level, "meshes": names, "screen_height": screen_height}
        )
    return levels


def write_lods_ron(levels) -> str:
    """The text of a `<stem>.lods.ron` file."""
    lines = ["(", "    levels: ["]
    for entry in levels:
        names = ", ".join(ron_string(name) for name in entry["meshes"])
        lines.append(
            "        (level: {level}, meshes: [{names}], screen_height: {height}),".format(
                level=entry["level"],
                names=names,
                height=fmt_float(entry["screen_height"]),
            )
        )
    lines.append("    ],")
    lines.append(")")
    return "\n".join(lines) + "\n"


# ---------------------------------------------------------------------------
# Cloth
# ---------------------------------------------------------------------------


@dataclass
class ClothRegion:
    """Cloth parameters for one painted mesh."""

    mesh: str
    stiffness: float = 0.9
    bending: float = 0.2
    damping: float = 0.02
    max_distance: float = 0.15
    self_collision: bool = False
    wind: float = 1.0


def write_cloth_ron(regions) -> str:
    """The text of a `<stem>.cloth.ron` file."""
    lines = ["(", "    regions: ["]
    for region in sorted(regions, key=lambda item: item.mesh):
        lines.append(
            "        (mesh: {mesh}, stiffness: {stiffness}, bending: {bending}, "
            "damping: {damping}, max_distance: {max_distance}, "
            "self_collision: {self_collision}, wind: {wind}),".format(
                mesh=ron_string(region.mesh),
                stiffness=fmt_float(region.stiffness),
                bending=fmt_float(region.bending),
                damping=fmt_float(region.damping),
                max_distance=fmt_float(region.max_distance),
                self_collision="true" if region.self_collision else "false",
                wind=fmt_float(region.wind),
            )
        )
    lines.append("    ],")
    lines.append(")")
    return "\n".join(lines) + "\n"


# ---------------------------------------------------------------------------
# Hair
# ---------------------------------------------------------------------------


@dataclass
class HairParams:
    """The header parameters of an `.ackhair` file."""

    root_width: float = 0.00008
    tip_width: float = 0.00002
    clump: float = 0.4
    frizz: float = 0.1
    children: int = 16
    root_colour: tuple = (0.09, 0.05, 0.03)
    tip_colour: tuple = (0.20, 0.12, 0.07)


def to_gltf_space(point) -> tuple:
    """Blender's Z up to glTF's Y up: (x, y, z) -> (x, z, -y)."""
    x, y, z = point
    return (float(x), float(z), -float(y))


def pack_ackhair(strands, params: HairParams = None) -> bytes:
    """Pack guide strands into an `.ackhair` version 1 file.

    `strands` is a sequence of strands, each a sequence of `(x, y, z)` points in
    the character's space and in metres, root first. Every strand needs at least
    two points. The result has no padding and no trailing bytes.
    """
    if params is None:
        params = HairParams()

    strands = [list(strand) for strand in strands]
    for index, strand in enumerate(strands):
        if len(strand) < 2:
            raise ValueError(
                f"strand {index} has {len(strand)} points; every strand needs at least 2"
            )

    strand_count = len(strands)
    point_count = sum(len(strand) for strand in strands)

    root_colour = tuple(float(channel) for channel in params.root_colour)
    tip_colour = tuple(float(channel) for channel in params.tip_colour)
    if len(root_colour) != 3 or len(tip_colour) != 3:
        raise ValueError("hair colours are linear RGB triples")

    header = struct.pack(
        "<8sIIIffffI3f3f",
        ACKHAIR_MAGIC,
        ACKHAIR_VERSION,
        strand_count,
        point_count,
        float(params.root_width),
        float(params.tip_width),
        float(params.clump),
        float(params.frizz),
        int(params.children),
        root_colour[0],
        root_colour[1],
        root_colour[2],
        tip_colour[0],
        tip_colour[1],
        tip_colour[2],
    )
    assert len(header) == ACKHAIR_HEADER_SIZE

    first_points = []
    offset = 0
    for strand in strands:
        first_points.append(offset)
        offset += len(strand)

    positions = []
    for strand in strands:
        for point in strand:
            x, y, z = point
            positions.extend((float(x), float(y), float(z)))

    return b"".join(
        (
            header,
            struct.pack(f"<{strand_count}I", *first_points),
            struct.pack(f"<{3 * point_count}f", *positions),
        )
    )


def groom_file_name(stem: str, groom: str) -> str:
    """`<stem>.<groom>.ackhair`, with the groom name made safe for a file name."""
    safe = re.sub(r"[^A-Za-z0-9_-]", "_", groom)
    return f"{stem}.{safe}.ackhair"


# ---------------------------------------------------------------------------
# The glTF exporter's settings
# ---------------------------------------------------------------------------

#: What the engine's importer wants from Blender's bundled glTF exporter. The
#: add-on calls the exporter's operator (its API), it does not use its code.
GLTF_SETTINGS: dict = {
    "export_format": "GLB",             # one file, geometry included
    "export_yup": True,                 # glTF's +Y up
    "use_selection": True,              # the armature and its meshes only
    "export_skins": True,
    "export_all_influences": True,      # more than four weights: JOINTS_1/WEIGHTS_1
    "export_morph": True,
    "export_morph_normal": True,
    "export_morph_tangent": True,
    "export_normals": True,
    "export_tangents": True,
    "export_texcoords": True,
    "export_attributes": True,          # custom attributes, including _CLOTH
    "export_materials": "EXPORT",
    "export_extras": True,              # shape key names as extras.targetNames
    "export_animations": True,
    "export_animation_mode": "ACTIONS",
    "export_nla_strips": True,
    "export_frame_range": False,
    "export_cameras": False,
    "export_lights": False,
    "export_apply": False,              # modifiers stay; the armature must not be applied
}


def gltf_settings(known_properties=None) -> tuple:
    """The exporter settings, dropped to the ones this Blender knows.

    Blender renames exporter options between releases. `known_properties` is the
    set of property names `bpy.ops.export_scene.gltf` accepts; settings it does
    not know are dropped and returned separately so the report can name them,
    rather than the whole export failing on one renamed option.
    """
    if known_properties is None:
        return dict(GLTF_SETTINGS), []
    accepted = {
        name: value
        for name, value in GLTF_SETTINGS.items()
        if name in known_properties
    }
    dropped = sorted(name for name in GLTF_SETTINGS if name not in known_properties)
    return accepted, dropped


# ---------------------------------------------------------------------------
# The report
# ---------------------------------------------------------------------------


@dataclass
class Report:
    """What the export found, printed to the console and shown in the panel."""

    lines: list = field(default_factory=list)
    warnings: int = 0
    errors: int = 0

    def info(self, text: str) -> None:
        self.lines.append(text)

    def warn(self, text: str) -> None:
        self.warnings += 1
        self.lines.append(f"WARNING: {text}")

    def error(self, text: str) -> None:
        self.errors += 1
        self.lines.append(f"ERROR: {text}")

    def text(self) -> str:
        return "\n".join(self.lines)


def check_joint_count(report: Report, bones: int) -> None:
    """Warn above the Downlevel palette, refuse above the engine's limit."""
    if bones > JOINTS_ERROR:
        report.error(
            f"{bones} bones: above {JOINTS_ERROR}, the engine refuses the character"
        )
    elif bones > JOINTS_WARN:
        report.warn(
            f"{bones} bones: above {JOINTS_WARN}, the Downlevel tier cannot skin it"
        )


def check_influences(report: Report, influences: int) -> None:
    """Warn when the exporter will have to drop the smallest weights."""
    if influences > INFLUENCES_WARN:
        report.warn(
            f"{influences} influences on one vertex: above {INFLUENCES_WARN}, "
            "the exporter will drop the smallest"
        )


#: The last report, so the panel can show it after a headless or a UI export.
_LAST_REPORT: list = []


# ---------------------------------------------------------------------------
# Blender: gathering the character
# ---------------------------------------------------------------------------


def _custom_float(datablock, name: str, fallback: float) -> float:
    value = datablock.get(name)
    if value is None:
        return fallback
    try:
        return float(value)
    except (TypeError, ValueError):
        return fallback


def _custom_colour(datablock, name: str, fallback: tuple) -> tuple:
    value = datablock.get(name)
    if value is None:
        value = datablock.get(name.replace("colour", "color"))
    if value is None:
        return fallback
    try:
        channels = tuple(float(channel) for channel in value)
    except (TypeError, ValueError):
        return fallback
    if len(channels) < 3:
        return fallback
    return channels[:3]


def find_armature(context):
    """The character's armature: the active object, or the one selected."""
    active = context.active_object
    if active is not None and active.type == "ARMATURE":
        return active
    armatures = sorted(
        (obj for obj in context.selected_objects if obj.type == "ARMATURE"),
        key=lambda obj: obj.name,
    )
    if armatures:
        return armatures[0]
    return None


def character_objects(armature) -> list:
    """Every object under the armature, sorted by name."""
    return sorted(armature.children_recursive, key=lambda obj: obj.name)


def character_meshes(armature) -> list:
    """The armature's mesh objects, sorted by name."""
    return [obj for obj in character_objects(armature) if obj.type == "MESH"]


def max_influences(mesh_object, deform_groups) -> int:
    """The most deform groups any one vertex of this mesh has a weight in."""
    highest = 0
    for vertex in mesh_object.data.vertices:
        count = 0
        for group in vertex.groups:
            if group.weight <= 0.0:
                continue
            if group.group in deform_groups:
                count += 1
        highest = max(highest, count)
    return highest


def deform_group_indices(mesh_object, bone_names) -> set:
    """Vertex group indices whose names are bones of the armature."""
    return {
        group.index
        for group in mesh_object.vertex_groups
        if group.name in bone_names
    }


def paint_cloth_attribute(mesh_object, group_name: str) -> bool:
    """Write the cloth vertex group into the `_CLOTH` point attribute.

    Returns True when the attribute was created, so the caller can take it off
    again and leave the .blend as it found it.
    """
    group = mesh_object.vertex_groups.get(group_name)
    if group is None:
        return False
    mesh = mesh_object.data
    if CLOTH_ATTRIBUTE in mesh.attributes:
        # Somebody's own attribute; leave it alone and let it export as it is.
        return False
    attribute = mesh.attributes.new(
        name=CLOTH_ATTRIBUTE, type="FLOAT", domain="POINT"
    )
    index = group.index
    for vertex in mesh.vertices:
        weight = 0.0
        for vertex_group in vertex.groups:
            if vertex_group.group == index:
                weight = vertex_group.weight
                break
        attribute.data[vertex.index].value = weight
    return True


def remove_cloth_attribute(mesh) -> None:
    attribute = mesh.attributes.get(CLOTH_ATTRIBUTE)
    if attribute is not None:
        mesh.attributes.remove(attribute)


def cloth_region(mesh_object) -> ClothRegion:
    """Cloth parameters from the object's `ackee_cloth_*` custom properties."""
    defaults = ClothRegion(mesh=mesh_object.data.name)
    self_collision = mesh_object.get("ackee_cloth_self_collision")
    return ClothRegion(
        mesh=mesh_object.data.name,
        stiffness=_custom_float(mesh_object, "ackee_cloth_stiffness", defaults.stiffness),
        bending=_custom_float(mesh_object, "ackee_cloth_bending", defaults.bending),
        damping=_custom_float(mesh_object, "ackee_cloth_damping", defaults.damping),
        max_distance=_custom_float(
            mesh_object, "ackee_cloth_max_distance", defaults.max_distance
        ),
        self_collision=defaults.self_collision
        if self_collision is None
        else bool(self_collision),
        wind=_custom_float(mesh_object, "ackee_cloth_wind", defaults.wind),
    )


def hair_params(hair_object) -> HairParams:
    """Hair parameters from the object's `ackee_hair_*` custom properties."""
    defaults = HairParams()
    return HairParams(
        root_width=_custom_float(hair_object, "ackee_hair_root_width", defaults.root_width),
        tip_width=_custom_float(hair_object, "ackee_hair_tip_width", defaults.tip_width),
        clump=_custom_float(hair_object, "ackee_hair_clump", defaults.clump),
        frizz=_custom_float(hair_object, "ackee_hair_frizz", defaults.frizz),
        children=int(_custom_float(hair_object, "ackee_hair_children", defaults.children)),
        root_colour=_custom_colour(
            hair_object, "ackee_hair_root_colour", defaults.root_colour
        ),
        tip_colour=_custom_colour(
            hair_object, "ackee_hair_tip_colour", defaults.tip_colour
        ),
    )


def curves_strands(evaluated, to_character) -> list:
    """Guide strands of a hair curves object, in the character's space."""
    strands = []
    curves = evaluated.data
    matrix = to_character @ evaluated.matrix_world
    for curve in curves.curves:
        points = [
            to_gltf_space(matrix @ point.position) for point in curve.points
        ]
        if len(points) >= 2:
            strands.append(points)
    return strands


def particle_strands(evaluated, particle_system, to_character) -> list:
    """Guide strands of a legacy hair particle system, in the character's space.

    A hair key's `co` is in the emitter's local space, so it goes through the
    emitter's world matrix first. (`co_local` is something else: it is relative
    to the emitting face, and is not what we want here.)
    """
    strands = []
    matrix = to_character @ evaluated.matrix_world
    for particle in particle_system.particles:
        points = [to_gltf_space(matrix @ key.co) for key in particle.hair_keys]
        if len(points) >= 2:
            strands.append(points)
    return strands


def collect_grooms(context, armature) -> list:
    """Every groom of the character: `(name, strands, params)`, sorted by name.

    Hair comes in two kinds. A curves object (`CURVES`, the hair curves of 3.5
    and later) is read straight from its evaluated data: one glTF-space strand
    per curve. A mesh with hair particle systems is evaluated through the
    dependency graph, so modifiers and the particle settings have run, and every
    particle's hair keys become one strand.
    """
    depsgraph = context.evaluated_depsgraph_get()
    to_character = armature.matrix_world.inverted()
    grooms = []
    candidates = [armature] + character_objects(armature)
    for obj in sorted(set(candidates), key=lambda item: item.name):
        if obj.type == "CURVES":
            evaluated = obj.evaluated_get(depsgraph)
            strands = curves_strands(evaluated, to_character)
            if strands:
                grooms.append((obj.name, strands, hair_params(obj)))
        elif obj.type == "MESH" and obj.particle_systems:
            evaluated = obj.evaluated_get(depsgraph)
            hair_systems = [
                system
                for system in evaluated.particle_systems
                if system.settings is not None and system.settings.type == "HAIR"
            ]
            several = len(hair_systems) > 1
            for system in sorted(hair_systems, key=lambda item: item.name):
                strands = particle_strands(evaluated, system, to_character)
                if not strands:
                    continue
                name = f"{obj.name}_{system.name}" if several else obj.name
                grooms.append((name, strands, hair_params(obj)))
    return sorted(grooms, key=lambda groom: groom[0])


# ---------------------------------------------------------------------------
# Blender: the export itself
# ---------------------------------------------------------------------------


def _gltf_known_properties():
    """The property names `bpy.ops.export_scene.gltf` accepts, or None."""
    try:
        return {
            prop.identifier
            for prop in bpy.ops.export_scene.gltf.get_rna_type().properties
        }
    except Exception:  # pragma: no cover - older or newer Blender
        return None


def export_character(context, filepath: str, cloth_group: str, write_sidecars: bool):
    """Export the selected character. Returns a Report."""
    report = Report()
    armature = find_armature(context)
    if armature is None:
        report.error("no armature selected: select the character's armature")
        return report

    scene = context.scene
    directory = os.path.dirname(os.path.abspath(filepath))
    stem = os.path.splitext(os.path.basename(filepath))[0]
    if directory:
        os.makedirs(directory, exist_ok=True)

    meshes = character_meshes(armature)
    report.info(f"Ackee character export: {os.path.basename(filepath)}")
    report.info(f"  Armature: {armature.name}")

    bones = armature.data.bones
    bone_names = {bone.name for bone in bones}
    deform = sum(1 for bone in bones if bone.use_deform)
    report.info(f"  Bones: {len(bones)} ({deform} deform)")
    check_joint_count(report, len(bones))

    if not meshes:
        report.warn("the armature has no child meshes")
    report.info(
        "  Meshes: {count} ({names})".format(
            count=len(meshes),
            names=", ".join(obj.name for obj in meshes) or "none",
        )
    )

    scale = scene.unit_settings.scale_length
    if abs(scale - 1.0) > 1e-6:
        report.warn(
            f"the scene's unit scale is {fmt_float(scale)}: hair points are written "
            "in Blender units, so set it to 1.0 for metres"
        )

    influences = 0
    for mesh_object in meshes:
        groups = deform_group_indices(mesh_object, bone_names)
        influences = max(influences, max_influences(mesh_object, groups))
    report.info(f"  Max influences per vertex: {influences}")
    check_influences(report, influences)

    # Shape keys, across every mesh.
    shape_key_names = set()
    for mesh_object in meshes:
        keys = mesh_object.data.shape_keys
        if keys is None:
            continue
        for block in keys.key_blocks[1:]:  # the first block is the basis
            shape_key_names.add(block.name)
    matched, missing = match_arkit_shapes(shape_key_names)
    report.info(
        f"  Shape keys: {len(shape_key_names)}; ARKit shapes driven: "
        f"{len(ARKIT_SHAPES) - len(missing)} of {len(ARKIT_SHAPES)}"
    )

    # LOD groups.
    lod_input = []
    for mesh_object in meshes:
        override = mesh_object.get("ackee_screen_height")
        lod_input.append(
            (
                mesh_object.name,
                mesh_object.data.name,
                None if override is None else float(override),
            )
        )
    levels = group_lods(lod_input)
    if levels:
        for entry in levels:
            report.info(
                "  LOD {level}: {meshes} (screen height {height})".format(
                    level=entry["level"],
                    meshes=", ".join(entry["meshes"]),
                    height=fmt_float(entry["screen_height"]),
                )
            )
    else:
        report.info("  LOD levels: none (no _LOD<n> suffixes)")

    # Cloth paint, into the mesh attribute the exporter will carry.
    painted = []
    regions = []
    for mesh_object in meshes:
        if mesh_object.vertex_groups.get(cloth_group) is None:
            continue
        regions.append(cloth_region(mesh_object))
        if paint_cloth_attribute(mesh_object, cloth_group):
            painted.append(mesh_object.data)
    if regions:
        report.info(
            "  Cloth: {names} (weights from \"{group}\" into {attribute})".format(
                names=", ".join(sorted(region.mesh for region in regions)),
                group=cloth_group,
                attribute=CLOTH_ATTRIBUTE,
            )
        )
    else:
        report.info(f"  Cloth: none (no \"{cloth_group}\" vertex group)")

    # Hair, read before the export so the depsgraph is the one the user sees.
    grooms = collect_grooms(context, armature)
    for name, strands, _params in grooms:
        points = sum(len(strand) for strand in strands)
        report.info(f"  Groom {name}: {len(strands)} strands, {points} points")
    if not grooms:
        report.info("  Grooms: none")

    # The export. Selection is ours for the duration and then given back.
    previous_selection = [obj for obj in context.selected_objects]
    previous_active = context.view_layer.objects.active
    try:
        for obj in previous_selection:
            obj.select_set(False)
        armature.select_set(True)
        for obj in character_objects(armature):
            obj.select_set(True)
        context.view_layer.objects.active = armature

        settings, dropped = gltf_settings(_gltf_known_properties())
        for name in dropped:
            report.warn(f"this Blender's glTF exporter has no option {name}")
        bpy.ops.export_scene.gltf(filepath=filepath, **settings)
    finally:
        for mesh in painted:
            remove_cloth_attribute(mesh)
        for obj in list(context.selected_objects):
            obj.select_set(False)
        for obj in previous_selection:
            obj.select_set(True)
        context.view_layer.objects.active = previous_active

    written = [os.path.basename(filepath)]

    if write_sidecars:
        if matched:
            name = f"{stem}.shapes.ron"
            _write_text(os.path.join(directory, name), write_shapes_ron(matched, missing))
            written.append(name)
        if levels:
            name = f"{stem}.lods.ron"
            _write_text(os.path.join(directory, name), write_lods_ron(levels))
            written.append(name)
        if regions:
            name = f"{stem}.cloth.ron"
            _write_text(os.path.join(directory, name), write_cloth_ron(regions))
            written.append(name)
        for groom, strands, params in grooms:
            name = groom_file_name(stem, groom)
            with open(os.path.join(directory, name), "wb") as handle:
                handle.write(pack_ackhair(strands, params))
            written.append(name)

    report.info("  Wrote: " + ", ".join(written))
    report.info("  " + LICENCE_REMINDER)
    return report


def _write_text(path: str, text: str) -> None:
    """Write a side-car: UTF-8, LF endings, so two exports give one file."""
    with open(path, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(text)


# ---------------------------------------------------------------------------
# Blender: operator, panel and registration
# ---------------------------------------------------------------------------


class ACKEE_PG_character(PropertyGroup):
    """The panel's settings, on the scene."""

    cloth_group: StringProperty(
        name="Cloth Group",
        description="Vertex group whose weights become the _CLOTH attribute",
        default=CLOTH_GROUP,
    )
    write_sidecars: BoolProperty(
        name="Write Side-cars",
        description="Write the shapes, LODs, hair and cloth files beside the glTF",
        default=True,
    )


class ACKEE_OT_export_character(Operator):
    """Export the selected armature and its meshes for the Ackee engine"""

    bl_idname = "ackee.export_character"
    bl_label = "Export Ackee Character"
    bl_options = {"REGISTER"}

    filepath: StringProperty(
        name="File Path",
        description="Where to write the .glb; the side-cars take its stem",
        subtype="FILE_PATH",
        default="",
    )
    cloth_group: StringProperty(
        name="Cloth Group",
        description="Vertex group whose weights become the _CLOTH attribute",
        default=CLOTH_GROUP,
    )
    write_sidecars: BoolProperty(
        name="Write Side-cars",
        description="Write the shapes, LODs, hair and cloth files beside the glTF",
        default=True,
    )

    def invoke(self, context, _event):
        if not self.filepath:
            blend = bpy.data.filepath
            stem = os.path.splitext(os.path.basename(blend))[0] or "character"
            self.filepath = os.path.join(os.path.dirname(blend), stem + ".glb")
        context.window_manager.fileselect_add(self)
        return {"RUNNING_MODAL"}

    def execute(self, context):
        if not self.filepath:
            self.report({"ERROR"}, "no file path")
            return {"CANCELLED"}
        if not self.filepath.lower().endswith(".glb"):
            self.filepath = os.path.splitext(self.filepath)[0] + ".glb"

        report = export_character(
            context,
            bpy.path.abspath(self.filepath),
            self.cloth_group or CLOTH_GROUP,
            self.write_sidecars,
        )
        print(report.text())
        _LAST_REPORT[:] = report.lines

        if report.errors and not any(line.startswith("  Wrote:") for line in report.lines):
            self.report({"ERROR"}, report.lines[-1])
            return {"CANCELLED"}
        for line in report.lines:
            if line.startswith("ERROR: "):
                self.report({"ERROR"}, line[len("ERROR: "):])
            elif line.startswith("WARNING: "):
                self.report({"WARNING"}, line[len("WARNING: "):])
        self.report({"INFO"}, f"Ackee character written to {self.filepath}")
        return {"FINISHED"}


class ACKEE_PT_character(Panel):
    """The Ackee Character panel in the 3D viewport's sidebar."""

    bl_idname = "ACKEE_PT_character"
    bl_label = "Ackee Character"
    bl_space_type = "VIEW_3D"
    bl_region_type = "UI"
    bl_category = "Ackee"

    def draw(self, context):
        layout = self.layout
        settings = context.scene.ackee_character

        armature = find_armature(context)
        if armature is None:
            layout.label(text="Select the character's armature", icon="ERROR")
        else:
            layout.label(text=f"Armature: {armature.name}", icon="ARMATURE_DATA")
            layout.label(text=f"Meshes: {len(character_meshes(armature))}")

        layout.prop(settings, "cloth_group")
        layout.prop(settings, "write_sidecars")

        operator = layout.operator(
            ACKEE_OT_export_character.bl_idname, text="Export Character", icon="EXPORT"
        )
        operator.cloth_group = settings.cloth_group
        operator.write_sidecars = settings.write_sidecars

        if _LAST_REPORT:
            box = layout.box()
            box.label(text="Last export")
            for line in _LAST_REPORT:
                icon = "NONE"
                if line.startswith("ERROR: "):
                    icon = "ERROR"
                elif line.startswith("WARNING: "):
                    icon = "INFO"
                box.label(text=line.strip(), icon=icon)


_CLASSES = (ACKEE_PG_character, ACKEE_OT_export_character, ACKEE_PT_character)


def menu_export(self, _context):
    self.layout.operator(
        ACKEE_OT_export_character.bl_idname, text="Ackee Character (.glb)"
    )


def register() -> None:
    for cls in _CLASSES:
        bpy.utils.register_class(cls)
    bpy.types.Scene.ackee_character = bpy.props.PointerProperty(type=ACKEE_PG_character)
    bpy.types.TOPBAR_MT_file_export.append(menu_export)


def unregister() -> None:
    bpy.types.TOPBAR_MT_file_export.remove(menu_export)
    del bpy.types.Scene.ackee_character
    for cls in reversed(_CLASSES):
        bpy.utils.unregister_class(cls)


if __name__ == "__main__":  # pragma: no cover
    register()
