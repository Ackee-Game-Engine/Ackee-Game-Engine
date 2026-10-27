"""The starter pack's mannequin (Phase 91d): a jointed figure 1.8 m tall, rigged and animated.

The templates' heroes and enemies are this one model in different materials (the pack's `hero`,
`ally` and `enemy`). It is built of rounded blocks, each bound wholly to one bone, which is
what a mannequin is; the clips are keyed by hand here:

| Clip | Frames (30 a second) | What it is |
|---|---|---|
| `Idle` | 0-60, looping | Standing, breathing, the arms hanging and swaying a little |
| `Walk` | 0-32, looping | An easy walk |
| `Run` | 0-20, looping | A run, the arms pumping |
| `Attack` | 0-15 | A right-handed overhead swing and its follow-through |
| `Hit` | 0-12 | Knocked back a step |

Its origin is the middle of its capsule (0.9 m up, where the templates' character controllers
put it), so its feet are at -0.9 and its head's top at +0.9; it faces -Z. Everything here is
CC0 (`samples/starter_assets/LICENSES.md`).
"""

from __future__ import annotations

import math

import lib

FPS = 30

# Bones in engine coordinates (x right, y up, z towards the viewer; the figure faces -Z): name,
# head, tail, parent.
BONES = [
    ("hips", (0.0, -0.08, 0.0), (0.0, 0.12, 0.0), None),
    ("spine", (0.0, 0.12, 0.0), (0.0, 0.5, 0.0), "hips"),
    ("head", (0.0, 0.54, 0.0), (0.0, 0.86, 0.0), "spine"),
    ("upper_arm.R", (0.21, 0.46, 0.0), (0.27, 0.17, 0.0), "spine"),
    ("forearm.R", (0.27, 0.17, 0.0), (0.29, -0.1, 0.0), "upper_arm.R"),
    ("upper_arm.L", (-0.21, 0.46, 0.0), (-0.27, 0.17, 0.0), "spine"),
    ("forearm.L", (-0.27, 0.17, 0.0), (-0.29, -0.1, 0.0), "upper_arm.L"),
    ("thigh.R", (0.1, -0.06, 0.0), (0.11, -0.47, 0.0), "hips"),
    ("shin.R", (0.11, -0.47, 0.0), (0.11, -0.84, 0.0), "thigh.R"),
    ("thigh.L", (-0.1, -0.06, 0.0), (-0.11, -0.47, 0.0), "hips"),
    ("shin.L", (-0.11, -0.47, 0.0), (-0.11, -0.84, 0.0), "thigh.L"),
]


def _rounded(b: lib.Builder, centre, half, segments: int = 8) -> None:
    """A block with its vertical edges rounded: a lathe of a rounded rectangle, squashed."""
    cx, cy, cz = centre
    hx, hy, hz = half
    profile = [(0.0, -hy), (0.7, -hy), (0.95, -hy * 0.85), (1.0, -hy * 0.5), (1.0, hy * 0.5),
               (0.95, hy * 0.85), (0.7, hy), (0.0, hy)]
    tmp = lib.Builder("tmp")
    lib.lathe(tmp, profile, segments, tile=1.0)
    for f, uv in zip(tmp.faces, tmp.uvs):
        pts = [(cx + tmp.verts[i][0] * hx, cy + tmp.verts[i][1], cz + tmp.verts[i][2] * hz) for i in f]
        lib.poly(b, pts, 1.0)


def _limb(b: lib.Builder, p0, p1, r0: float, r1: float) -> None:
    lib.tube(b, [p0, lib.lerp(p0, p1, 0.5), p1], [r0, (r0 + r1) * 0.5, r1], 8, tile=1.0)


def parts() -> list[tuple[str, lib.Builder]]:
    """The figure's blocks, each with the bone it is bound to."""
    out = []

    def part(bone: str):
        b = lib.Builder(bone)
        out.append((bone, b))
        return b

    _rounded(part("hips"), (0.0, 0.02, 0.0), (0.17, 0.11, 0.11))
    torso = part("spine")
    _rounded(torso, (0.0, 0.33, 0.0), (0.2, 0.19, 0.12))
    _rounded(torso, (0.0, 0.16, 0.0), (0.15, 0.06, 0.1))
    head = part("head")
    lib.lathe(head, [(0.0, 0.56), (0.05, 0.57), (0.05, 0.62)], 8, tile=1.0)
    _rounded(head, (0.0, 0.75, 0.0), (0.11, 0.12, 0.12), 10)
    # A visor, so which way it faces is plain.
    lib.box(head, (-0.08, 0.73, -0.125), (0.08, 0.78, -0.105), 0.2)
    for side, sx in (("R", 1.0), ("L", -1.0)):
        _limb(part(f"upper_arm.{side}"), (0.21 * sx, 0.46, 0.0), (0.27 * sx, 0.17, 0.0), 0.065, 0.055)
        fore = part(f"forearm.{side}")
        _limb(fore, (0.27 * sx, 0.17, 0.0), (0.29 * sx, -0.06, 0.0), 0.05, 0.045)
        _rounded(fore, (0.295 * sx, -0.11, 0.0), (0.045, 0.05, 0.035), 6)
        _limb(part(f"thigh.{side}"), (0.1 * sx, -0.06, 0.0), (0.11 * sx, -0.47, 0.0), 0.085, 0.07)
        shin = part(f"shin.{side}")
        _limb(shin, (0.11 * sx, -0.47, 0.0), (0.11 * sx, -0.83, 0.0), 0.065, 0.05)
        lib.box(shin, (0.11 * sx - 0.055, -0.9, -0.17), (0.11 * sx + 0.055, -0.83, 0.07), 0.2)
    return out


def _keys(pose, bone: str, keys: list[tuple[int, tuple[float, float, float]]]) -> None:
    """Keys a pose bone's rotation (degrees about its own X, Y and Z) at frames."""
    pb = pose.bones[bone]
    pb.rotation_mode = "XYZ"
    for frame, (x, y, z) in keys:
        pb.rotation_euler = (math.radians(x), math.radians(y), math.radians(z))
        pb.keyframe_insert("rotation_euler", frame=frame)


def _loop(frames: int, swing: float, phase: float = 0.0, offset: float = 0.0, steps: int = 8):
    """Keys for a sine swing over a loop of `frames`, `steps` keys a cycle."""
    return [
        (round(frames * k / steps), offset + swing * math.sin(math.tau * k / steps + phase))
        for k in range(steps + 1)
    ]


def clips(rig) -> None:
    """Keys the clips, each into an action pushed onto an NLA track of its own name, which is
    what the glTF exporter makes one animation of."""
    import bpy

    pose = rig.pose
    rig.animation_data_create()

    def clip(name: str, build) -> None:
        action = bpy.data.actions.new(name)
        rig.animation_data.action = action
        for pb in pose.bones:
            pb.rotation_mode = "XYZ"
            pb.rotation_euler = (0.0, 0.0, 0.0)
            pb.location = (0.0, 0.0, 0.0)
        build()
        track = rig.animation_data.nla_tracks.new()
        track.name = name
        strip = track.strips.new(name, int(action.frame_range[0]), action)
        strip.name = name
        rig.animation_data.action = None

    def idle() -> None:
        n = 60
        _keys(pose, "spine", [(f, (-a, 0, 0)) for f, a in _loop(n, 1.5, steps=4)])
        _keys(pose, "head", [(f, (a, 0, 0)) for f, a in _loop(n, 1.5, math.pi / 2, steps=4)])
        for side, s in (("R", 1), ("L", -1)):
            _keys(pose, f"upper_arm.{side}", [(f, (a, 0, s * 4)) for f, a in _loop(n, 3.0, steps=4)])
            _keys(pose, f"forearm.{side}", [(0, (8, 0, 0)), (n, (8, 0, 0))])

    def gait(n: int, leg: float, arm: float, knee: float, lean: float, elbow: float) -> None:
        _keys(pose, "spine", [(f, (-lean + a, 0, 0)) for f, a in _loop(n, 2.0, steps=4)])
        for side, phase in (("R", 0.0), ("L", math.pi)):
            _keys(pose, f"thigh.{side}", [(f, (a, 0, 0)) for f, a in _loop(n, leg, phase)])
            # The knee bends most as the leg swings through, behind the body.
            shin = [(f, -knee * 0.5 * (1.0 - math.cos(math.tau * k / 8 + phase + math.pi * 0.5)))
                    for k, (f, _) in enumerate(_loop(n, 1.0))]
            _keys(pose, f"shin.{side}", [(f, (a, 0, 0)) for f, a in shin])
            _keys(pose, f"upper_arm.{side}", [(f, (a, 0, 0)) for f, a in _loop(n, arm, phase + math.pi)])
            _keys(pose, f"forearm.{side}", [(0, (elbow, 0, 0)), (n, (elbow, 0, 0))])

    def walk() -> None:
        gait(32, 28.0, 22.0, 40.0, 3.0, 15.0)

    def run() -> None:
        gait(20, 42.0, 40.0, 80.0, 10.0, 70.0)

    def attack() -> None:
        _keys(pose, "upper_arm.R", [(0, (0, 0, 0)), (4, (-150, 0, 10)), (8, (60, 0, -10)), (15, (0, 0, 0))])
        _keys(pose, "forearm.R", [(0, (10, 0, 0)), (4, (40, 0, 0)), (8, (5, 0, 0)), (15, (10, 0, 0))])
        _keys(pose, "spine", [(0, (0, 0, 0)), (4, (5, 25, 0)), (8, (-15, -30, 0)), (15, (0, 0, 0))])
        _keys(pose, "upper_arm.L", [(0, (0, 0, 0)), (4, (20, 0, -10)), (8, (-20, 0, 0)), (15, (0, 0, 0))])
        _keys(pose, "thigh.R", [(0, (0, 0, 0)), (8, (25, 0, 0)), (15, (0, 0, 0))])
        _keys(pose, "shin.R", [(0, (0, 0, 0)), (8, (-20, 0, 0)), (15, (0, 0, 0))])

    def hit() -> None:
        _keys(pose, "spine", [(0, (0, 0, 0)), (3, (20, 0, 0)), (12, (0, 0, 0))])
        _keys(pose, "head", [(0, (0, 0, 0)), (3, (25, 0, 0)), (12, (0, 0, 0))])
        for side in ("R", "L"):
            _keys(pose, f"upper_arm.{side}", [(0, (0, 0, 0)), (3, (-35, 0, 0)), (12, (0, 0, 0))])

    for name, build in (("Idle", idle), ("Walk", walk), ("Run", run), ("Attack", attack), ("Hit", hit)):
        clip(name, build)


def build():
    """Makes the armature and the skinned mesh in the open scene; returns both."""
    import bpy

    arm_data = bpy.data.armatures.new("mannequin_rig")
    rig = bpy.data.objects.new("mannequin_rig", arm_data)
    bpy.context.scene.collection.objects.link(rig)
    bpy.context.view_layer.objects.active = rig
    bpy.ops.object.mode_set(mode="EDIT")
    for name, head, tail, parent in BONES:
        eb = arm_data.edit_bones.new(name)
        eb.head = lib.to_blender(head)
        eb.tail = lib.to_blender(tail)
        eb.roll = 0.0
        if parent:
            eb.parent = arm_data.edit_bones[parent]
            eb.use_connect = False
    bpy.ops.object.mode_set(mode="OBJECT")

    merged = lib.Builder("mannequin")
    groups: list[tuple[str, int, int]] = []
    for bone, part in parts():
        start = len(merged.verts)
        merged.extend(part)
        groups.append((bone, start, len(merged.verts)))
    mesh = lib.make_object(merged, [("Mannequin", (0.6, 0.62, 0.66, 1.0), 0.55, 0.0)])
    for bone, start, end in groups:
        group = mesh.vertex_groups.new(name=bone)
        group.add(list(range(start, end)), 1.0, "REPLACE")
    mesh.parent = rig
    modifier = mesh.modifiers.new("Armature", "ARMATURE")
    modifier.object = rig
    clips(rig)
    return rig, mesh, merged.triangles()


def export(rig, mesh, path: str, copyright_line: str) -> None:
    """Writes the rig, the skinned mesh and every clip as a binary glTF."""
    import bpy

    bpy.context.scene.render.fps = FPS
    bpy.ops.object.select_all(action="DESELECT")
    rig.select_set(True)
    mesh.select_set(True)
    bpy.context.view_layer.objects.active = rig
    bpy.ops.export_scene.gltf(
        filepath=path,
        export_format="GLB",
        use_selection=True,
        export_yup=True,
        export_apply=False,
        export_texcoords=True,
        export_normals=True,
        export_tangents=False,
        export_materials="EXPORT",
        export_image_format="NONE",
        export_skins=True,
        export_animations=True,
        export_animation_mode="NLA_TRACKS",
        export_force_sampling=True,
        export_frame_step=1,
        export_cameras=False,
        export_lights=False,
        export_extras=False,
        export_copyright=copyright_line,
        export_draco_mesh_compression_enable=False,
        will_save_settings=False,
    )
