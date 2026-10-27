"""Models Ackee Blaster's sprites in Blender, lights them and renders every frame orthographically.

    G:/Blender/blender.exe --background --factory-startup \\
        --python tools/blender_art/blaster/render.py -- --out tools/blender_art/blaster/export \\
        [--only ship,asteroids,laser,explosion,smoke,pickup,nebula,dust,icon]

Then `python tools/blender_art/blaster/sheets.py` packs the frames into the sprite sheets the game
reads (`samples/blaster_assets/textures`). Run with Blender 5.2.2: the frames are Cycles renders on
the CPU with a fixed seed, sample count and no denoiser, which is what makes a second run write
the same pixels (see README.md).

The game stays a 2D game: the camera looks straight down Blender's -Z at the XY plane, the
sprite's up is Blender's +Y, and nothing here changes what the game does. Every sprite with depth
also gets a **normal map** rendered in the same frame: the surface normal turned into the camera's
space (x right, y up, z towards the viewer, as Phase 58c's 2D lights read it) and written as
colour with the view transform off.

The geometry is built with the villa's mesh builder (`tools/blender_art/villa/lib.py`) and the
island's rocks (`tools/blender_art/island/shapes.py`); the materials are Blender's procedural
nodes, so nothing is painted by hand and nothing is downloaded.
"""

from __future__ import annotations

import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ART = os.path.dirname(HERE)
for path in (HERE, os.path.join(ART, "villa"), os.path.join(ART, "island")):
    if path not in sys.path:
        sys.path.insert(0, path)

import bpy  # noqa: E402
from mathutils import Vector  # noqa: E402

import lib  # noqa: E402
import shapes  # noqa: E402

SEED = 7
# A quick look while working: ACKEE_ART_PREVIEW=4 renders at a quarter of the size. Never set
# for the committed sheets.
PREVIEW = int(os.environ.get("ACKEE_ART_PREVIEW", "1"))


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


# ----- the stage ----------------------------------------------------------------------------------


def reset() -> None:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.seed = SEED
    scene.cycles.use_animated_seed = False
    scene.cycles.use_adaptive_sampling = False
    scene.cycles.use_denoising = False
    scene.cycles.max_bounces = 4
    scene.cycles.transparent_max_bounces = 8
    scene.cycles.volume_bounces = 0
    # Ray-marched volumes: the unbiased path's majorant grid underestimates distorted noise and
    # leaves blocks and wedges in the clouds where its cells meet.
    scene.cycles.volume_biased = True
    scene.cycles.pixel_filter_type = "BLACKMAN_HARRIS"
    scene.cycles.filter_width = 1.5
    scene.render.film_transparent = True
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    scene.render.image_settings.color_depth = "8"
    scene.render.image_settings.compression = 90
    scene.view_settings.view_transform = "Standard"
    scene.view_settings.look = "None"
    scene.view_settings.exposure = 0.0
    scene.view_settings.gamma = 1.0
    scene.render.use_persistent_data = False
    # Four threads: the renders share the machine. Cycles' result does not depend on the count.
    scene.render.threads_mode = "FIXED"
    scene.render.threads = 4
    world = bpy.data.worlds.new("World")
    world.use_nodes = True
    world.node_tree.nodes["Background"].inputs["Color"].default_value = (0.0, 0.0, 0.0, 1.0)
    world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.0
    scene.world = world


def camera(width: float, height: float, pixels: tuple[int, int]) -> None:
    """An orthographic camera over the origin looking down -Z, `width` x `height` units."""
    scene = bpy.context.scene
    data = bpy.data.cameras.new("Camera")
    data.type = "ORTHO"
    data.ortho_scale = max(width, height)
    data.sensor_fit = "AUTO"
    data.clip_start = 0.1
    data.clip_end = 100.0
    cam = bpy.data.objects.new("Camera", data)
    cam.location = (0.0, 0.0, 20.0)
    scene.collection.objects.link(cam)
    scene.camera = cam
    scene.render.resolution_x, scene.render.resolution_y = (pixels[0] // PREVIEW, pixels[1] // PREVIEW)
    scene.render.resolution_percentage = 100
    scene.render.pixel_aspect_x = scene.render.pixel_aspect_y = 1.0


def lights(key: float = 4.0) -> None:
    """A key from the upper left and above, a cool fill from the right and a warm rim low from
    below: the light the old flat sprites were drawn as if lit by."""
    scene = bpy.context.scene
    for name, energy, rot, colour in (("Key", key, (math.radians(-35), math.radians(-30), 0.0), (1.0, 0.97, 0.92)),
                                      ("Fill", key * 0.25, (math.radians(-50), math.radians(55), 0.0), (0.7, 0.8, 1.0)),
                                      ("Rim", key * 0.4, (math.radians(70), math.radians(10), 0.0), (1.0, 0.75, 0.55))):
        data = bpy.data.lights.new(name, "SUN")
        data.energy = energy
        data.color = colour
        data.angle = math.radians(3.0)
        obj = bpy.data.objects.new(name, data)
        obj.rotation_euler = rot
        scene.collection.objects.link(obj)


def render(path: str, samples: int) -> None:
    scene = bpy.context.scene
    scene.cycles.samples = samples
    scene.render.filepath = path
    bpy.ops.render.render(write_still=True)
    print("rendered", path)


def render_normals(path: str, samples: int = 16) -> None:
    """The same frame again with every surface replaced by its camera-space normal, written as
    colour with no view transform."""
    scene = bpy.context.scene
    mat = bpy.data.materials.get("NormalPass") or _normal_material()
    saved = {}
    for obj in scene.objects:
        if obj.type == "MESH":
            saved[obj.name] = [slot.material for slot in obj.material_slots]
            if not obj.material_slots:
                obj.data.materials.append(mat)
            for slot in obj.material_slots:
                slot.material = mat
    scene.view_settings.view_transform = "Raw"
    render(path, samples)
    scene.view_settings.view_transform = "Standard"
    for obj in scene.objects:
        if obj.name in saved:
            for slot, original in zip(obj.material_slots, saved[obj.name]):
                slot.material = original


def _normal_material():
    mat = bpy.data.materials.new("NormalPass")
    mat.use_nodes = True
    nt = mat.node_tree
    nt.nodes.clear()
    geo = nt.nodes.new("ShaderNodeNewGeometry")
    xf = nt.nodes.new("ShaderNodeVectorTransform")
    xf.vector_type = "NORMAL"
    xf.convert_from = "WORLD"
    xf.convert_to = "CAMERA"
    scale = nt.nodes.new("ShaderNodeVectorMath")
    scale.operation = "MULTIPLY_ADD"
    scale.inputs[1].default_value = (0.5, 0.5, -0.5)
    scale.inputs[2].default_value = (0.5, 0.5, 0.5)
    emit = nt.nodes.new("ShaderNodeEmission")
    emit.inputs["Strength"].default_value = 1.0
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    nt.links.new(geo.outputs["Normal"], xf.inputs["Vector"])
    nt.links.new(xf.outputs["Vector"], scale.inputs[0])
    nt.links.new(scale.outputs["Vector"], emit.inputs["Color"])
    nt.links.new(emit.outputs["Emission"], out.inputs["Surface"])
    return mat


# ----- materials ----------------------------------------------------------------------------------


def principled(name: str, colour, roughness: float, metallic: float = 0.0, emission=None,
               strength: float = 0.0):
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    bsdf = mat.node_tree.nodes["Principled BSDF"]
    bsdf.inputs["Base Color"].default_value = (*colour, 1.0)
    bsdf.inputs["Roughness"].default_value = roughness
    bsdf.inputs["Metallic"].default_value = metallic
    if emission is not None:
        bsdf.inputs["Emission Color"].default_value = (*emission, 1.0)
        bsdf.inputs["Emission Strength"].default_value = strength
    return mat


def hull_material():
    """Painted hull plates: a pale grey with panel seams (a brick texture's mortar, as bump)
    and a little grime in the seams."""
    mat = principled("Hull", (0.62, 0.64, 0.68), 0.38, 0.35)
    nt = mat.node_tree
    bsdf = nt.nodes["Principled BSDF"]
    coord = nt.nodes.new("ShaderNodeTexCoord")
    brick = nt.nodes.new("ShaderNodeTexBrick")
    brick.inputs["Scale"].default_value = 1.6
    brick.inputs["Mortar Size"].default_value = 0.008
    brick.inputs["Brick Width"].default_value = 1.2
    brick.inputs["Row Height"].default_value = 0.5
    brick.inputs["Color1"].default_value = (0.62, 0.64, 0.68, 1.0)
    brick.inputs["Color2"].default_value = (0.6, 0.62, 0.66, 1.0)
    brick.inputs["Mortar"].default_value = (0.42, 0.43, 0.46, 1.0)
    bump = nt.nodes.new("ShaderNodeBump")
    bump.inputs["Strength"].default_value = 0.15
    nt.links.new(coord.outputs["Object"], brick.inputs["Vector"])
    nt.links.new(brick.outputs["Color"], bsdf.inputs["Base Color"])
    nt.links.new(brick.outputs["Fac"], bump.inputs["Height"])
    nt.links.new(bump.outputs["Normal"], bsdf.inputs["Normal"])
    return mat


def rock_material(name: str, tint, seed: float):
    """Asteroid rock: dark, dusty, mottled, its surface broken by small craters (a Voronoi's
    distance as bump) and the noise of the regolith."""
    mat = principled(name, tint, 0.88)
    nt = mat.node_tree
    bsdf = nt.nodes["Principled BSDF"]
    coord = nt.nodes.new("ShaderNodeTexCoord")
    noise = nt.nodes.new("ShaderNodeTexNoise")
    noise.noise_dimensions = "4D"
    noise.inputs["Scale"].default_value = 2.5
    noise.inputs["Detail"].default_value = 8.0
    noise.inputs["W"].default_value = seed
    ramp = nt.nodes.new("ShaderNodeValToRGB")
    ramp.color_ramp.elements[0].position = 0.35
    ramp.color_ramp.elements[0].color = (tint[0] * 0.45, tint[1] * 0.45, tint[2] * 0.45, 1.0)
    ramp.color_ramp.elements[1].position = 0.75
    ramp.color_ramp.elements[1].color = (*tint, 1.0)
    vor = nt.nodes.new("ShaderNodeTexVoronoi")
    vor.voronoi_dimensions = "4D"
    vor.inputs["Scale"].default_value = 4.0
    vor.inputs["W"].default_value = seed
    crater = nt.nodes.new("ShaderNodeMath")
    crater.operation = "POWER"
    crater.inputs[1].default_value = 0.5
    mix = nt.nodes.new("ShaderNodeMath")
    mix.operation = "MULTIPLY_ADD"
    mix.inputs[1].default_value = 0.6
    bump = nt.nodes.new("ShaderNodeBump")
    bump.inputs["Strength"].default_value = 0.8
    nt.links.new(coord.outputs["Object"], noise.inputs["Vector"])
    nt.links.new(coord.outputs["Object"], vor.inputs["Vector"])
    nt.links.new(noise.outputs["Fac"], ramp.inputs["Fac"])
    nt.links.new(ramp.outputs["Color"], bsdf.inputs["Base Color"])
    nt.links.new(vor.outputs["Distance"], crater.inputs[0])
    nt.links.new(crater.outputs["Value"], mix.inputs[0])
    nt.links.new(noise.outputs["Fac"], mix.inputs[2])
    nt.links.new(mix.outputs["Value"], bump.inputs["Height"])
    nt.links.new(bump.outputs["Normal"], bsdf.inputs["Normal"])
    return mat


def glow_material(name: str, colour, strength: float, falloff: bool = True):
    """Light itself: emission whose edge fades to transparent where the surface turns away
    from the camera (a Layer Weight's facing term), so a glowing body has a soft rim."""
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    nt.nodes.clear()
    emit = nt.nodes.new("ShaderNodeEmission")
    emit.inputs["Color"].default_value = (*colour, 1.0)
    emit.inputs["Strength"].default_value = strength
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    if falloff:
        lw = nt.nodes.new("ShaderNodeLayerWeight")
        lw.inputs["Blend"].default_value = 0.6
        clear = nt.nodes.new("ShaderNodeBsdfTransparent")
        mix = nt.nodes.new("ShaderNodeMixShader")
        nt.links.new(lw.outputs["Facing"], mix.inputs["Fac"])
        nt.links.new(emit.outputs["Emission"], mix.inputs[1])
        nt.links.new(clear.outputs["BSDF"], mix.inputs[2])
        nt.links.new(mix.outputs["Shader"], out.inputs["Surface"])
    else:
        nt.links.new(emit.outputs["Emission"], out.inputs["Surface"])
    return mat


def volume_material(name: str, colour, density: float, emission, strength: float, scale: float,
                    seed: float, hollow: float = 0.0, contrast: float = 1.0):
    """A cloud in a unit sphere (object space): fractal noise, distorted so it billows, shaped by
    a soft falloff to the sphere's edge, scattering `colour` and glowing `emission` where it is
    thickest. `hollow` thins the middle out, for a ring of smoke breaking up."""
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    nt.nodes.clear()

    def math_node(op, a=None, b=None):
        node = nt.nodes.new("ShaderNodeMath")
        node.operation = op
        for i, v in enumerate((a, b)):
            if isinstance(v, (int, float)):
                node.inputs[i].default_value = v
            elif v is not None:
                nt.links.new(v, node.inputs[i])
        return node.outputs["Value"]

    coord = nt.nodes.new("ShaderNodeTexCoord")
    noise = nt.nodes.new("ShaderNodeTexNoise")
    noise.noise_dimensions = "4D"
    noise.inputs["Scale"].default_value = scale
    noise.inputs["Detail"].default_value = 8.0
    noise.inputs["Roughness"].default_value = 0.62
    noise.inputs["Distortion"].default_value = 0.8
    noise.inputs["W"].default_value = seed
    nt.links.new(coord.outputs["Object"], noise.inputs["Vector"])
    length = nt.nodes.new("ShaderNodeVectorMath")
    length.operation = "LENGTH"
    nt.links.new(coord.outputs["Object"], length.inputs[0])
    edge = nt.nodes.new("ShaderNodeMapRange")
    edge.interpolation_type = "SMOOTHERSTEP"
    edge.inputs["From Min"].default_value = 1.0
    edge.inputs["From Max"].default_value = 0.15
    nt.links.new(length.outputs["Value"], edge.inputs["Value"])
    shape = edge.outputs["Result"]
    if hollow > 0.0:
        ring = nt.nodes.new("ShaderNodeMapRange")
        ring.interpolation_type = "SMOOTHSTEP"
        ring.inputs["From Min"].default_value = 0.0
        ring.inputs["From Max"].default_value = 0.75
        ring.inputs["To Min"].default_value = 1.0 - hollow
        nt.links.new(length.outputs["Value"], ring.inputs["Value"])
        shape = math_node("MULTIPLY", shape, ring.outputs["Result"])
    # Noise pushed apart about its middle (`contrast`), then cut by the shape: thick in the
    # billows, clear between them, nothing past the edge.
    billow = math_node("MULTIPLY_ADD", noise.outputs["Fac"], 2.0 * contrast)
    billow.node.inputs[2].default_value = 0.5 - contrast
    field = math_node("SUBTRACT", math_node("MULTIPLY", billow, shape), 0.18)
    dens = math_node("MULTIPLY", math_node("MAXIMUM", field, 0.0), density)
    vol = nt.nodes.new("ShaderNodeVolumePrincipled")
    vol.inputs["Color"].default_value = (*colour, 1.0)
    vol.inputs["Emission Color"].default_value = (*emission, 1.0)
    nt.links.new(dens, vol.inputs["Density"])
    nt.links.new(math_node("MULTIPLY", dens, strength), vol.inputs["Emission Strength"])
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    nt.links.new(vol.outputs["Volume"], out.inputs["Volume"])
    return mat


def mesh_object(builder: lib.Builder, materials: list, name: str):
    """A builder (engine coordinates: +Y up, so a sprite's up is its -Z) as a Blender object."""
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([lib.to_blender(v) for v in builder.verts], [], [list(f) for f in builder.faces])
    mesh.validate(clean_customdata=False)
    uv_layer = mesh.uv_layers.new(name="UVMap")
    loop_uvs = []
    for f_uv in builder.uvs:
        for uv in f_uv:
            loop_uvs.extend((uv[0], 1.0 - uv[1]))
    uv_layer.data.foreach_set("uv", loop_uvs)
    mesh.polygons.foreach_set("material_index", builder.mats)
    mesh.polygons.foreach_set("use_smooth", [True] * len(builder.faces))
    mesh.update()
    for mat in materials:
        mesh.materials.append(mat)
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    return obj


# ----- the ship -----------------------------------------------------------------------------------


def ship_builder() -> lib.Builder:
    """The ship in the engine's frame with its nose along -Z and its back up +Y (which is what
    the camera looks down on): a fuselage turned on a lathe, swept wings with fins at their
    tips, a canopy, and twin engines in nacelles. Material slots: 0 hull, 1 trim, 2 canopy,
    3 nozzles."""
    b = lib.Builder("ship")

    def lathe_along_z(profile, segments, centre, slot, flip_y=False):
        tmp = lib.Builder("tmp")
        lib.lathe(tmp, profile, segments, centre=(0.0, 0.0, 0.0), axis="z", tile=1.0)
        base = len(b.verts)
        for v in tmp.verts:
            b.vert((v[0] + centre[0], v[1] * (0.6 if flip_y else 1.0) + centre[1], v[2] + centre[2]))
        for f, uv in zip(tmp.faces, tmp.uvs):
            b.faces.append(tuple(i + base for i in f))
            b.uvs.append(uv)
            b.mats.append(slot)

    # Fuselage: the lathe's height runs along +Z, from the tail (z = +0.7) to the nose (-0.75).
    fuselage = [(0.0, -0.78), (0.05, -0.74), (0.11, -0.6), (0.16, -0.38), (0.19, -0.1),
                (0.2, 0.2), (0.18, 0.5), (0.14, 0.66), (0.0, 0.7)]
    lathe_along_z(fuselage, 16, (0.0, 0.0, 0.0), 0, flip_y=True)
    # Canopy: a flattened teardrop on the back, ahead of the wings.
    canopy = [(0.0, -0.45), (0.06, -0.4), (0.09, -0.25), (0.08, -0.08), (0.0, 0.02)]
    lathe_along_z(canopy, 12, (0.0, 0.09, 0.0), 2)
    # Wings: thin swept slabs, each with its fin.
    for side in (-1.0, 1.0):
        root_f, root_b, tip_f, tip_b = -0.05, 0.45, 0.32, 0.58
        span = 0.72
        t = 0.03
        top = [(side * 0.15, t, root_f), (side * span, t, tip_f), (side * span, t, tip_b), (side * 0.15, t, root_b)]
        bot = [(p[0], -t, p[2]) for p in top]
        lib.poly_facing(b, top, (0.0, 1.0, 0.0))
        lib.poly_facing(b, bot, (0.0, -1.0, 0.0))
        for a, c in ((0, 1), (1, 2), (2, 3)):
            pts = [top[a], top[c], bot[c], bot[a]]
            mid = lib.mul(lib.add(top[a], top[c]), 0.5)
            lib.poly_facing(b, pts, (mid[0], 0.0, mid[2] - 0.25))
        # A red stripe along the leading edge, and the fin.
        b.material = 1
        stripe = [(side * 0.2, t + 0.002, root_f + 0.04), (side * (span - 0.04), t + 0.002, tip_f + 0.03),
                  (side * (span - 0.04), t + 0.002, tip_f + 0.1), (side * 0.2, t + 0.002, root_f + 0.13)]
        lib.poly_facing(b, stripe, (0.0, 1.0, 0.0))
        lib.oriented_box(b, (side * (span - 0.02), 0.09, (tip_f + tip_b) * 0.5 + 0.02), (0.018, 0.08, 0.13), 0.0)
        b.material = 0
        # Engine nacelle under each wing root, its nozzle at the back.
        lathe_along_z([(0.0, -0.1), (0.07, -0.05), (0.085, 0.2), (0.08, 0.5), (0.065, 0.56)], 12,
                      (side * 0.3, -0.02, 0.0), 0)
        lathe_along_z([(0.065, 0.54), (0.075, 0.62), (0.05, 0.62), (0.04, 0.58), (0.0, 0.58)], 12,
                      (side * 0.3, -0.02, 0.0), 3)
    return b


def flame_builder(length: float) -> lib.Builder:
    """An exhaust flame behind each nozzle, `length` long, as cones of light."""
    b = lib.Builder("flame")
    for side in (-1.0, 1.0):
        tmp = lib.Builder("tmp")
        lib.lathe(tmp, [(0.0, 0.6), (0.05, 0.62), (0.04, 0.62 + length * 0.4), (0.0, 0.62 + length)], 10,
                  axis="z", tile=1.0)
        base = len(b.verts)
        for v in tmp.verts:
            b.vert((v[0] + side * 0.3, v[1] - 0.02, v[2]))
        for f, uv in zip(tmp.faces, tmp.uvs):
            b.faces.append(tuple(i + base for i in f))
            b.uvs.append(uv)
            b.mats.append(0)
    return b


def ship(out: str) -> None:
    """Four frames, 128 pixels a side over 1.6 units (the sprite's size): idle, then three of
    thrust with the nozzles white hot and short flames of different lengths (the exhaust
    particles behind the ship are the long flame)."""
    for frame, flame in enumerate((0.0, 0.13, 0.18, 0.15)):
        reset()
        camera(1.6, 1.6, (128, 128))
        lights()
        mats = [hull_material(), principled("Trim", (0.55, 0.06, 0.04), 0.4),
                principled("Canopy", (0.02, 0.06, 0.12), 0.05, 0.0, (0.2, 0.6, 1.0), 0.6),
                principled("Nozzle", (0.08, 0.08, 0.09), 0.3, 1.0, (1.0, 0.45, 0.15), 4.0 if flame else 0.2)]
        mesh_object(ship_builder(), mats, "Ship")
        if flame > 0.0:
            mesh_object(flame_builder(flame), [glow_material("Flame", (1.0, 0.55, 0.2), 6.0)], "Flame")
            mesh_object(flame_builder(flame * 0.55), [glow_material("Core", (0.7, 0.85, 1.0), 12.0)], "Core")
        render(os.path.join(out, f"ship_{frame}.png"), 64)
        if frame == 0:
            render_normals(os.path.join(out, "ship_normal_0.png"))
        else:
            # The flames are light, not surface: the thrust frames' normals are the idle one's
            # hull with the flames left out.
            for obj in list(bpy.data.objects):
                if obj.name in ("Flame", "Core"):
                    bpy.data.objects.remove(obj, do_unlink=True)
            render_normals(os.path.join(out, f"ship_normal_{frame}.png"))


def icon(out: str) -> None:
    """The lives icon: the ship, idle, at 64 pixels."""
    reset()
    camera(1.6, 1.6, (64, 64))
    lights(5.0)
    mats = [hull_material(), principled("Trim", (0.55, 0.06, 0.04), 0.4),
            principled("Canopy", (0.02, 0.06, 0.12), 0.05, 0.0, (0.2, 0.6, 1.0), 0.6),
            principled("Nozzle", (0.08, 0.08, 0.09), 0.3, 1.0)]
    mesh_object(ship_builder(), mats, "Ship")
    render(os.path.join(out, "ship_icon.png"), 64)


# ----- asteroids ----------------------------------------------------------------------------------

ASTEROIDS = [  # seed, size (x, y, z), tint, noise seed
    (101, (1.5, 1.25, 1.35), (0.34, 0.3, 0.27), 1.3),
    (211, (1.55, 1.05, 1.2), (0.3, 0.29, 0.3), 4.7),
    (307, (1.35, 1.2, 1.5), (0.36, 0.27, 0.22), 8.1),
]
SPIN_FRAMES = 8


def asteroid_builder(seed: int, size) -> lib.Builder:
    b = shapes.rock(f"asteroid_{seed}", seed, size, subdivisions=4, bumps=0.2, frequency=1.8,
                    cuts=6, cut_depth=0.8, flat_base=-10.0, tile=1.0)
    # Centre it: the rock is built standing on y = 0.
    ys = [v[1] for v in b.verts]
    mid = 0.5 * (min(ys) + max(ys))
    b.verts = [(v[0], v[1] - mid, v[2]) for v in b.verts]
    return b


def asteroids(out: str) -> None:
    """Three asteroids, eight frames of a tumble each, 128 pixels over 2 units (the sprite's
    size, with the 0.8-unit collider inside the rock)."""
    for index, (seed, size, tint, noise_seed) in enumerate(ASTEROIDS):
        for frame in range(SPIN_FRAMES):
            reset()
            camera(2.0, 2.0, (128, 128))
            lights()
            obj = mesh_object(asteroid_builder(seed, size), [rock_material("Rock", tint, noise_seed)], "Rock")
            turn = math.tau * frame / SPIN_FRAMES
            # A tumble about an axis tipped out of the screen, so the faces change as it turns.
            obj.rotation_mode = "XYZ"
            obj.rotation_euler = (0.35 * math.sin(turn) + 0.4 * index, turn, 0.3 * index)
            render(os.path.join(out, f"asteroid_{index}_{frame}.png"), 48)
            render_normals(os.path.join(out, f"asteroid_normal_{index}_{frame}.png"))


# ----- the laser, the pickup ---------------------------------------------------------------------------


def laser(out: str) -> None:
    """The bolt: a white-hot core in a softer sheath, drawn white so the sprite's HDR tint
    colours it. Four frames of it pulsing, 32 x 128 over 0.3 x 1.2 units."""
    for frame in range(4):
        reset()
        camera(0.3, 1.2, (32, 128))
        pulse = 1.0 + 0.12 * math.sin(math.tau * frame / 4)
        core = lib.Builder("core")
        lib.lathe(core, [(0.0, -0.5), (0.03 * pulse, -0.42), (0.035 * pulse, 0.0), (0.03 * pulse, 0.42), (0.0, 0.5)],
                  12, axis="z", tile=1.0)
        sheath = lib.Builder("sheath")
        lib.lathe(sheath, [(0.0, -0.58), (0.09 * pulse, -0.4), (0.11 * pulse, 0.0), (0.09 * pulse, 0.4), (0.0, 0.58)],
                  16, axis="z", tile=1.0)
        mesh_object(core, [glow_material("Core", (1.0, 1.0, 1.0), 3.0, False)], "Core")
        mesh_object(sheath, [glow_material("Sheath", (0.85, 0.85, 0.9), 1.2)], "Sheath")
        render(os.path.join(out, f"laser_{frame}.png"), 32)


def pickup(out: str) -> None:
    """A pickup for the game to use when it has some: a shield crystal (an octahedron of glass
    round a glowing core) in a turning ring. Eight frames, 128 pixels over 1.2 units.
    The game does not spawn it yet; adding pickups is gameplay, which Phase 71 leaves alone."""
    for frame in range(SPIN_FRAMES):
        reset()
        camera(1.2, 1.2, (128, 128))
        lights()
        turn = math.tau * frame / SPIN_FRAMES
        gem = lib.Builder("gem")
        top, bottom = (0.0, 0.0, -0.42), (0.0, 0.0, 0.42)
        ring = [(0.26 * math.cos(math.tau * k / 6), 0.26 * math.sin(math.tau * k / 6), 0.0) for k in range(6)]
        for k in range(6):
            a, c = ring[k], ring[(k + 1) % 6]
            lib.poly_facing(gem, [top, a, c], lib.mul(lib.add(lib.add(top, a), c), 1.0 / 3.0))
            lib.poly_facing(gem, [bottom, c, a], lib.mul(lib.add(lib.add(bottom, a), c), 1.0 / 3.0))
        g = mesh_object(gem, [principled("Gem", (0.3, 0.8, 1.0), 0.08, 0.0, (0.2, 0.7, 1.0), 1.5)], "Gem")
        g.rotation_euler = (0.0, 0.0, turn)
        halo = lib.Builder("halo")
        lib.tube(halo, [(0.46 * math.cos(math.tau * k / 32), 0.0, 0.46 * math.sin(math.tau * k / 32)) for k in range(32)],
                 0.035, 8, closed=True)
        h = mesh_object(halo, [principled("Ring", (0.8, 0.65, 0.25), 0.25, 1.0)], "Ring")
        h.rotation_euler = (math.radians(60), 0.0, turn * 0.5)
        render(os.path.join(out, f"pickup_{frame}.png"), 48)
        render_normals(os.path.join(out, f"pickup_normal_{frame}.png"))


# ----- explosions and smoke ---------------------------------------------------------------------------


def _cloud(radius: float, mat) -> None:
    bpy.ops.mesh.primitive_uv_sphere_add(radius=1.0, segments=32, ring_count=16, location=(0, 0, 0))
    obj = bpy.context.active_object
    obj.scale = (radius, radius, radius)
    obj.data.materials.append(mat)


def explosion(out: str) -> None:
    """The fireball at the heart of an explosion: eight frames of a ball of flame that swells,
    cools from white through orange to red and breaks up into a ring. 128 pixels over 3 units."""
    for frame in range(8):
        t = frame / 7.0
        reset()
        camera(3.0, 3.0, (128, 128))
        heat = (1.0, 0.9 - 0.55 * t, 0.6 - 0.55 * t)
        mat = volume_material("Fire", (0.2, 0.15, 0.12), 14.0 * (1.0 - 0.6 * t), heat, 8.0 * (1.0 - t) ** 1.5 + 0.3,
                              3.0, 11.0 + frame * 0.35, hollow=0.85 * t)
        _cloud(0.7 + 0.75 * t ** 0.5, mat)
        render(os.path.join(out, f"explosion_{frame}.png"), 48)


def smoke(out: str) -> None:
    """The smoke an explosion's sparks leave: eight frames of a puff swelling and thinning, for
    the particles' 4 x 2 flipbook (which tints it). 128 pixels over 2 units."""
    for frame in range(8):
        t = frame / 7.0
        reset()
        camera(2.0, 2.0, (128, 128))
        lights(3.0)
        mat = volume_material("Smoke", (0.85, 0.85, 0.85), 10.0 * (1.0 - 0.7 * t), (1.0, 0.5, 0.2),
                              2.0 * max(0.0, 0.3 - t), 2.2, 21.0 + frame * 0.3, hollow=0.3 * t)
        _cloud(0.7 + 0.25 * t, mat)
        render(os.path.join(out, f"smoke_{frame}.png"), 48)


# ----- the nebula ---------------------------------------------------------------------------------


def nebula(out: str) -> None:
    """The background, 1280 x 720 over the game's 32 x 18 units: glowing clouds of gas, violet
    on the left and teal low on the right with a warm knot between, threaded by dark dust, in
    front of a field of stars of every size."""
    reset()
    scene = bpy.context.scene
    scene.render.film_transparent = False
    camera(32.0, 18.0, (1280, 720))
    scene.cycles.volume_step_rate = 2.0
    # Stars: points of light on a plane behind everything; the game's bloom gives the bright
    # ones their glow.
    stars = lib.Builder("stars")
    for k in range(1100):
        x = (lib.hash01(901, k) - 0.5) * 33.0
        y = (lib.hash01(907, k) - 0.5) * 19.0
        r = 0.01 + 0.045 * lib.hash01(911, k) ** 8
        sides = 6
        ring = [(x + r * math.cos(math.tau * i / sides), -8.0, -y + r * math.sin(math.tau * i / sides)) for i in range(sides)]
        lib.poly_facing(stars, ring, (0.0, 1.0, 0.0))
    mesh_object(stars, [glow_material("Stars", (0.85, 0.9, 1.0), 4.0, False)], "Stars")
    clouds = (
        # name, centre, half-size, scatter colour, glow, glow strength, noise scale, seed, density
        ("Violet", (-6.0, 1.5, 0.0), (14.0, 9.0, 5.0), (0.5, 0.3, 0.7), (0.42, 0.16, 0.72), 1.0, 1.2, 3.0, 0.45),
        ("Violet wisps", (-1.0, 4.5, 1.0), (16.0, 6.0, 3.0), (0.5, 0.3, 0.7), (0.3, 0.12, 0.6), 0.9, 2.6, 5.0, 0.35),
        ("Teal", (8.5, -3.5, 0.0), (12.0, 8.0, 5.0), (0.2, 0.5, 0.55), (0.06, 0.48, 0.55), 1.0, 1.5, 7.0, 0.45),
        ("Ember", (2.5, -1.0, 1.5), (5.0, 4.0, 3.0), (0.7, 0.4, 0.3), (0.9, 0.38, 0.15), 1.2, 2.2, 9.0, 0.5),
        ("Dust", (0.5, 0.5, 3.0), (20.0, 5.0, 1.5), (0.02, 0.02, 0.025), (0.0, 0.0, 0.0), 0.0, 2.0, 13.0, 3.0),
    )
    for name, pos, size, colour, emission, strength, scale, seed, density in clouds:
        mat = volume_material(name, colour, density, emission, strength, scale, seed, contrast=1.7)
        bpy.ops.mesh.primitive_uv_sphere_add(radius=1.0, segments=32, ring_count=16, location=pos)
        obj = bpy.context.active_object
        obj.scale = size
        obj.data.materials.append(mat)
    render(os.path.join(out, "nebula.png"), 64)


def main() -> None:
    out, only = args()
    os.makedirs(out, exist_ok=True)
    for job in (ship, icon, asteroids, laser, pickup, explosion, smoke, nebula):
        if not only or job.__name__ in only:
            job(out)


main()
