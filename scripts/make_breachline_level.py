#!/usr/bin/env python3
"""Writes Breachline's level and the layout tables its code reads.

    python scripts/make_breachline_level.py [--dev]

With `--dev` it also writes `level_dev.ron`, the same ship with the `dev_mode` global set: every
shot is aimed for you and nothing hurts. It is what the replays in `replays/` are played
against, since a replay is keys alone and cannot aim; it is not checked in.

Two files come out, from one description, so that they cannot disagree:

    samples/breachline_assets/level.ron      the scene
    samples/breachline_rust/src/layout.rs    where things start, for a new game

and, beside the scene, the models that are made to measure for it: every deck, wall and beam is
a box of its own size with UVs in metres, which `make_breachline_art.py` writes as this asks
for them. That script makes the textures and the rest of the models; run it first.

The freighter is five sectors in a line along -Z, with a door between each pair. Everything
that moves is in the scene already, named and parked below the deck: the game places enemies,
bolts, tracers and effects by name and never spawns anything.
"""

import random
from pathlib import Path

import make_breachline_art as art

ROOT = Path(__file__).resolve().parent.parent
SCENE = ROOT / "samples" / "breachline_assets" / "level.ron"
DEV_SCENE = ROOT / "samples" / "breachline_assets" / "level_dev.ron"
LAYOUT = ROOT / "samples" / "breachline_rust" / "src" / "layout.rs"

PARK_Y = -50.0
DOOR_HALF_WIDTH = 1.75
DOOR_HEIGHT = 3.4

# Interior bounds. z0 is the end the player comes in by, z1 the far end.
SECTORS = [
    dict(name="Docking Ring", x0=-7.0, x1=7.0, z0=6.0, z1=-14.0, h=5.0, tint=(0.75, 0.85, 1.0)),
    dict(name="Cargo Bay", x0=-16.0, x1=16.0, z0=-15.0, z1=-49.0, h=7.0, tint=(1.0, 0.72, 0.4)),
    dict(name="The Spine", x0=-5.0, x1=5.0, z0=-50.0, z1=-90.0, h=4.5, tint=(1.0, 0.25, 0.2)),
    dict(name="Crew Deck", x0=-15.0, x1=15.0, z0=-91.0, z1=-123.0, h=6.0, tint=(0.6, 1.0, 0.7)),
    dict(name="Reactor", x0=-17.0, x1=17.0, z0=-124.0, z1=-160.0, h=10.0, tint=(0.35, 0.85, 1.0)),
]
# Doors 1-4 lead out of sectors 1-4; door 5 is the way off the ship.
DOOR_Z = [-14.5, -49.5, -90.5, -123.5, -160.5]
CORE = (0.0, 4.5, -142.0)

# What the machines and the guns are made of. The ship itself is textured: see `textured`.
DARK = "(base_color: (0.07, 0.07, 0.08, 1.0), roughness: 0.55, metallic: 0.85)"
GUNMETAL = "(base_color: (0.2, 0.21, 0.24, 1.0), roughness: 0.6, metallic: 0.5)"

# Kinds, as the code numbers them.
SCOUT, TURRET, CRAWLER, BULWARK = 0, 1, 2, 3
POOL = {SCOUT: 8, TURRET: 5, CRAWLER: 6, BULWARK: 2}
KIND_NAME = {SCOUT: "Scout", TURRET: "Turret", CRAWLER: "Crawler", BULWARK: "Bulwark"}
# The part of each kind that glows: what swells before it fires, and where a shot counts double.
# The child's name after the machine's own, and where it is in the machine (for a turret, in its
# head, which sits HEAD_HEIGHT up and is the part that turns).
EYE_PART = {SCOUT: "Eye", TURRET: "Eye", CRAWLER: "Charge", BULWARK: "Visor"}
EYE_AT = {SCOUT: (0.0, 0.0, -0.4), TURRET: (0.0, 0.17, -0.34), CRAWLER: (0.0, 0.18, 0.05), BULWARK: (0.0, 1.17, -0.24)}
HEAD_HEIGHT = 0.3
# What a destroyed machine can leave behind: this many of each, health and ammunition.
DROPS = 6
# Bolts in the scene. Two of the Warden's rings are twenty-eight of them, and a bulwark's fan,
# its aimed volleys and the scouts' fire can be in the air with them; a bolt there is none left
# for is a shot that silently never happens.
BOLTS = 56

# (sector, kind, x, z). What is in each sector when the player first walks in.
SPAWNS = [
    (0, SCOUT, -3.0, -8.0), (0, SCOUT, 3.5, -11.0),
    (1, SCOUT, -9.0, -26.0), (1, SCOUT, 8.0, -30.0), (1, SCOUT, 0.0, -42.0), (1, SCOUT, -11.0, -44.0),
    (1, TURRET, 12.5, -45.0), (1, TURRET, -12.5, -36.0), (1, CRAWLER, 4.0, -38.0),
    (2, CRAWLER, -2.0, -62.0), (2, CRAWLER, 2.0, -70.0), (2, CRAWLER, 0.0, -78.0), (2, CRAWLER, -2.5, -86.0),
    (2, TURRET, 3.0, -76.0), (2, TURRET, -3.0, -87.5), (2, SCOUT, 0.0, -66.0),
    (3, SCOUT, -8.0, -100.0), (3, SCOUT, 8.0, -103.0), (3, SCOUT, 0.0, -112.0), (3, SCOUT, -10.0, -118.0),
    (3, SCOUT, 10.0, -119.0), (3, CRAWLER, -4.0, -108.0), (3, CRAWLER, 4.0, -114.0), (3, CRAWLER, 0.0, -120.0),
    (3, BULWARK, 0.0, -117.0), (3, TURRET, 12.0, -121.0),
    (4, TURRET, -14.0, -157.0), (4, TURRET, 14.0, -157.0),
]

# (kind, x, z): 0 health, 1 ammunition, 2 the scattergun, 3 the rail lance.
PICKUPS = [
    (0, -5.0, -12.0), (1, 5.0, -12.0),
    (2, 0.0, -46.5), (0, -14.0, -20.0), (1, 14.0, -20.0), (0, 13.0, -47.0), (1, -13.0, -47.0),
    (3, 0.0, -71.0), (0, -3.5, -58.5), (1, 3.5, -83.0), (0, 3.5, -88.0),
    (0, -13.0, -93.0), (1, 13.0, -93.0), (0, 13.0, -121.5), (1, -13.0, -121.5),
    (0, -15.0, -126.0), (1, 15.0, -126.0), (0, -15.0, -158.0), (1, 15.0, -158.0), (1, 0.0, -127.0),
]

# Shipping containers: (x, z, long axis is z?, colour index).
CONTAINERS = [
    (-9.0, -22.0, True, 0), (-4.0, -24.0, False, 1), (6.0, -21.0, True, 2), (11.0, -27.0, False, 0),
    (-11.0, -32.0, False, 2), (-2.0, -33.0, True, 0), (5.0, -35.0, True, 1), (11.0, -38.0, True, 2),
    (-8.0, -41.0, True, 1), (0.0, -44.0, False, 2), (7.0, -45.0, False, 0),
]
CONTAINER_COLOURS = [(0.6, 0.2, 0.1), (0.1, 0.42, 0.45), (0.42, 0.43, 0.46)]

CRATES = [
    (-6.0, -19.0), (-5.2, -19.3), (-5.6, -19.1), (2.0, -28.0), (2.7, -28.4), (9.0, -33.0),
    (-13.0, -27.0), (-3.0, -39.0), (3.5, -41.0), (13.0, -42.0),
]
BARRELS = [
    (-7.0, -28.0), (8.5, -24.0), (2.0, -40.0), (-3.5, -64.0), (3.5, -80.0),
    (-9.0, -105.0), (9.0, -110.0), (0.0, -100.0),
]


def fmt(value):
    text = f"{value:.4f}".rstrip("0")
    return text + "0" if text.endswith(".") else text


def vec(values):
    return "(" + ", ".join(fmt(v) for v in values) + ")"


def textured(name, base=(1.0, 1.0, 1.0), roughness=1.0, metallic=1.0, extra=""):
    """A material from one of `make_breachline_art.py`'s texture sets. The maps carry the
    roughness and the metal, and these two numbers only scale them."""
    maps = (
        f'texture: Some("textures/{name}_color.png"), normal_map: Some("textures/{name}_normal.png"), '
        f'metallic_roughness_map: Some("textures/{name}_orm.png"), occlusion_map: Some("textures/{name}_orm.png")'
    )
    return f"(base_color: {vec(list(base) + [1.0])}, roughness: {fmt(roughness)}, metallic: {fmt(metallic)}, {maps}{extra})"


def kit(base=(1.0, 1.0, 1.0), glow=(0.5, 0.9, 1.0), strength=2.0, roughness=1.0):
    """The kit sheet, with what glows on it - light strips, screens - in a colour of its own."""
    emissive = [c * strength for c in glow]
    extra = f', emissive: {vec(emissive)}, emissive_map: Some("textures/kit_emissive.png")'
    return textured("kit", base, roughness, 1.0, extra)


HULL = textured("hull")


def rail(tint):
    """The kit sheet lit in a sector's colour: the guide rail along its walls, and whatever else
    of it should say which part of the ship this is."""
    return kit(glow=tint, strength=1.3)


# Still polished, since the deck is where the ship's reflections are, but no longer a mirror from
# wall to wall: the texture's seams, scuffs and tread roughen it in patches, and those are what
# make it a floor. 0.4 keeps the clean plate near a roughness of 0.13.
DECK = textured("deck", roughness=0.4)
CEILING = textured("ceiling")
KIT = kit()
KIT_AMBER = kit(glow=(1.0, 0.6, 0.15), strength=1.5)
CRATE = kit(base=(0.95, 0.82, 0.55))
BARREL = kit(base=(0.8, 0.13, 0.08), glow=(1.0, 0.5, 0.05), strength=3.0)


LAMP, FRAME, CONSOLE, DOOR_LEAF = art.lamp_mesh(), art.door_frame_mesh(), art.console_mesh(), art.door_mesh()
BARRIER, PLANTER, PILLAR = art.barrier_mesh(), art.planter_mesh(), art.pillar_mesh()
COVERS = {True: art.cover_mesh(True), False: art.cover_mesh(False)}
CONTAINER_SKIN, CONTAINER_FRAME = art.container_meshes()


class Scene:
    def __init__(self):
        self.lines = []
        # What stands still and shares a material is merged, a sector at a time: `(group,
        # material)` to the mesh it has become so far. A rib, a beam and a skirting drawn one at
        # a time cost far more than their triangles do - three hundred of them were a third of
        # the frame - and nothing in the game ever asks for one of them by name.
        self.batches = {}

    def add(self, text):
        self.lines.append(text)

    def batch(self, group, material):
        return self.batches.setdefault((group, material), art.Mesh())

    def flush(self):
        """Writes each batch as a model and puts it in the scene, where it was built: at the origin."""
        counts = {}
        for (group, material), mesh in self.batches.items():
            counts[group] = counts.get(group, 0) + 1
            name = f"{group}Dressing{counts[group]}"
            path = mesh.write(f"built_{name}")
            self.add(entity([f'name: Some("{name}")', f'mesh: Some(Gltf("{path}"))', f"material: Some({material})"]))
        self.batches.clear()

    def block(self, name, centre, size):
        """Something to walk into, and nothing to see: the collider of a thing a batch draws."""
        self.add(entity([f'name: Some("{name}")', f"transform: (translation: {vec(centre)})"] + self.collider(size)))

    def collider(self, size, layer=None):
        half = [s / 2 for s in size]
        layer_text = f', layer: "{layer}"' if layer else ""
        return [
            "rigid_body: Some((kind: Fixed))",
            f"collider: Some((shape: Cuboid(half_extents: {vec(half)}){layer_text}))",
        ]

    def box(self, name, centre, size, material, layer=None, collide=True):
        """A box with a tiling texture on it, its UVs in metres, and a fixed collider the same
        size. The ship's structure: decks, walls, ceilings, bulkheads."""
        parts = [
            f'name: Some("{name}")',
            f'mesh: Some(Gltf("{art.box_model(size)}"))',
            f"material: Some({material})",
            f"transform: (translation: {vec(centre)})",
        ]
        if collide:
            parts += self.collider(size, layer)
        self.add(entity(parts))

    def trim(self, group, name, centre, size, strip, material=None, collide=False, bevel=0.03):
        """A chamfered box off the kit sheet: a beam, a rib, a skirting, a housing. Dressing, so
        nothing collides with it unless asked, and merged into its sector's batch."""
        self.batch(group, material or KIT).box(centre, size, strip, bevel)
        if collide:
            self.block(name, centre, size)

    def piece(self, group, mesh, at, material=None, quarter_turn=False):
        """One of the kit's meshes, merged into its sector's batch where it stands."""
        self.batch(group, material or KIT).merge(mesh, at, quarter_turn)

    def glow(self, group, centre, size, colour, strength):
        """A box that is nothing but light: a panel, a strip, a planter's bed."""
        emissive = [c * strength for c in colour]
        material = f"(base_color: {vec(list(colour) + [1.0])}, roughness: 0.6, emissive: {vec(emissive)})"
        self.batch(group, material).box(centre, size)

    def light(self, name, at, colour, intensity, reach, shadows=False):
        shadow = ", shadows: true" if shadows else ""
        self.add(entity([
            f'name: Some("{name}")',
            f"transform: (translation: {vec(at)})",
            f"point_light: Some((color: {vec(colour)}, intensity: {fmt(intensity)}, range: {fmt(reach)}{shadow}))",
        ]))

    def decal(self, name, at, size, image, rotation, colour=(1.0, 1.0, 1.0, 1.0), roughness=0.6, color_blend=1.0):
        """A decal projects along its own -Z: `rotation` (-90, 0, 0) looks down at a deck."""
        self.add(entity([
            f'name: Some("{name}")',
            f"transform: (translation: {vec(at)}, rotation: {vec(rotation)}, scale: {vec(size)})",
            f'decal: Some((image: Some("decals/{image}.png"), base_color: {vec(colour)}, roughness: {fmt(roughness)}, '
            f"color_blend: {fmt(color_blend)}, surface_blend: 1.0, edge_fade: 0.04))",
        ]))

    def sign(self, name, number, at, tint, faces_forward=False):
        """A sector's name on a lit plate. They face back down the ship (+Z) unless told not to."""
        glow = [c * 1.6 for c in tint]
        material = (
            f'(base_color: (1.0, 1.0, 1.0, 1.0), roughness: 0.45, metallic: 0.0, texture: Some("textures/sign_{number}.png"), '
            f'emissive: {vec(glow)}, emissive_map: Some("textures/sign_{number}.png"))'
        )
        turn = ", rotation: (0.0, 180.0, 0.0)" if faces_forward else ""
        self.add(entity([
            f'name: Some("{name}")',
            f'mesh: Some(Gltf("{art.plate_model((2.4, 0.6, 0.05))}"))',
            f"material: Some({material})",
            f"transform: (translation: {vec(at)}{turn})",
        ]))


def entity(parts, indent=2):
    pad = "    " * indent
    inner = "".join(f"{pad}    {part},\n" for part in parts)
    return f"{pad}(\n{inner}{pad}),\n"


def child(parts):
    return entity(parts, indent=4)


def children(items, indent=3):
    pad = "    " * indent
    return "children: [\n" + "".join(items) + pad + "]"


def mesh_child(name, mesh, material, at, scale, rotation=None):
    turn = f", rotation: {vec(rotation)}" if rotation else ""
    return child([
        f'name: Some("{name}")',
        f"mesh: Some({mesh})",
        f"material: Some({material})",
        f"transform: (translation: {vec(at)}{turn}, scale: {vec(scale)})",
    ])


def emissive(colour, strength, rough=0.6):
    glow = [c * strength for c in colour]
    return f"(base_color: {vec(list(colour) + [1.0])}, roughness: {fmt(rough)}, emissive: {vec(glow)})"


def build_shell(scene):
    for index, s in enumerate(SECTORS):
        n = index + 1
        width = s["x1"] - s["x0"]
        depth = s["z0"] - s["z1"] + 1.0  # half a metre into each divider
        cx = (s["x0"] + s["x1"]) / 2
        cz = (s["z0"] + s["z1"]) / 2
        h = s["h"]
        walls, lit = HULL, rail(s["tint"])
        group = f"Sector{n}"
        scene.box(f"Deck{n}", (cx, -0.5, cz), (width + 2.0, 1.0, depth), DECK)
        scene.box(f"Ceiling{n}", (cx, h + 0.5, cz), (width + 2.0, 1.0, depth), CEILING)
        scene.box(f"WallWest{n}", (s["x0"] - 0.5, h / 2, cz), (1.0, h, depth + 1.0), walls)
        scene.box(f"WallEast{n}", (s["x1"] + 0.5, h / 2, cz), (1.0, h, depth + 1.0), walls)
        inner = depth - 1.0
        for side, x, inward in (("W", s["x0"], 1.0), ("E", s["x1"], -1.0)):
            # Strips of light along both walls, under the ceiling, in the sector's colour. Wide
            # and not very bright: a strip a few pixels across and several times brighter than
            # white is what temporal anti-aliasing shimmers on and what a reflection ray rarely
            # finds, so these are panels, and the bloom does the glowing. Each sits in a housing.
            scene.glow(group, (x + inward * 0.1, h - 0.75, cz), (0.1, 0.45, depth - 3.0), s["tint"], 1.6)
            scene.trim(group, f"StripHousing{n}{side}", (x + inward * 0.04, h - 0.75, cz), (0.14, 0.7, depth - 2.6), "dark")
            # Where the wall meets the deck, and a cable run where it meets the ceiling.
            scene.trim(group, f"Skirting{n}{side}", (x + inward * 0.06, 0.14, cz), (0.12, 0.28, inner), "dark", bevel=0.04)
            scene.trim(group, f"Coving{n}{side}", (x + inward * 0.2, h - 0.12, cz), (0.4, 0.24, inner), "vent", bevel=0.05)
            # A lit rail at waist height in the sector's colour: the line a crew follows to
            # know what part of the ship they are in.
            scene.trim(group, f"Rail{n}{side}", (x + inward * 0.05, 1.1, cz), (0.1, 0.16, inner), "dark", bevel=0.03)
            scene.trim(group, f"RailLight{n}{side}", (x + inward * 0.105, 1.1, cz), (0.02, 0.05, inner), "light", lit, bevel=0.0)
            # A tall wall is a lot of the same plate: a ledge at the height of the doors' heads
            # gives it a second storey to be.
            if h > 5.5:
                scene.trim(group, f"Ledge{n}{side}", (x + inward * 0.17, DOOR_HEIGHT + 0.5, cz), (0.34, 0.3, inner), "dark", bevel=0.06)
                scene.trim(group, f"LedgeStripe{n}{side}", (x + inward * 0.35, DOOR_HEIGHT + 0.5, cz), (0.03, 0.18, inner), "hazard", bevel=0.0)
        # Pipes down the west side, under the lights.
        for k, (y, radius) in enumerate(((h - 1.35, 0.09), (h - 1.62, 0.06))):
            scene.piece(group, art.pipe_mesh(radius, inner - 1.0, "z"), (s["x0"] + 0.16 + k * 0.05, y, cz))
        # The ship's frames: a rib up each wall and a beam across between them, every few metres,
        # which is what gives a long room its rhythm and a wall its depth.
        frames = max(2, round(inner / 5.0))
        for k in range(frames + 1):
            z = s["z0"] - 0.5 - k * (inner - 1.0) / frames
            scene.trim(group, f"Beam{n}_{k + 1}", (cx, h - 0.2, z), (width, 0.4, 0.5), "dark", bevel=0.05)
            for side, x, inward in (("W", s["x0"], 1.0), ("E", s["x1"], -1.0)):
                scene.trim(group, f"Rib{n}{side}_{k + 1}", (x + inward * 0.14, (h - 0.4) / 2, z), (0.28, h - 0.4, 0.5), "panel", bevel=0.06)
                scene.trim(group, f"RibFoot{n}{side}_{k + 1}", (x + inward * 0.19, 0.3, z), (0.38, 0.6, 0.66), "dark", bevel=0.05)
        # No reflection probe: the engine's probes are 32-pixel cube maps whose coarse mips are
        # filtered a face at a time, and in a room lit this starkly a rough wall shows the faces'
        # seams. Without one, a rough surface reflects the sky's ambient term and nothing else.
        # Lamps down the middle, each in a fixture. The first one in each sector casts shadows.
        count = max(2, int(depth // 10))
        # A lamp twice as far from the deck lights it a quarter as well, so the lamps of a tall
        # room are brighter by the square of how tall it is.
        reach = (h / 5.0) ** 2
        for k in range(count):
            z = s["z0"] - (k + 0.5) * (depth - 1.0) / count
            scene.light(f"Lamp{n}_{k + 1}", (cx, h - 0.9, z), s["tint"], 2300.0 * reach, 12.0 + h * 1.5, shadows=(k == 0))
            scene.glow(group, (cx, h - 0.2, z), (2.4, 0.12, 1.0), s["tint"], 2.2)
            scene.piece(group, LAMP, (cx, h - 0.16, z))
            # A wide room wants more than a row down the middle: the corners of the cargo bay
            # were somewhere nothing could be seen, which is a different thing from moody.
            if width > 20.0:
                for side, x in (("W", cx - width / 4), ("E", cx + width / 4)):
                    scene.light(f"Lamp{n}_{k + 1}{side}", (x, h - 0.9, z), s["tint"], 1500.0 * reach, 10.0 + h * 1.5)
                    scene.glow(group, (x, h - 0.2, z), (2.4, 0.12, 1.0), s["tint"], 1.6)
                    scene.piece(group, LAMP, (x, h - 0.16, z))

    # The wall behind the start, with the airlock the boarding party came in by, shut behind it.
    first = SECTORS[0]
    scene.box("WallAft", (0.0, first["h"] / 2, first["z0"] + 0.5), (first["x1"] - first["x0"] + 2.0, first["h"], 1.0), HULL)
    scene.piece("Sector1", DOOR_LEAF, (0.0, DOOR_HEIGHT / 2, first["z0"] + 0.12), KIT_AMBER)
    scene.piece("Sector1", FRAME, (0.0, 0.0, first["z0"] + 0.5), KIT_AMBER)
    # The dividers between sectors, each with a doorway.
    for index, z in enumerate(DOOR_Z):
        n = index + 1
        near = SECTORS[index]
        far = SECTORS[index + 1] if index + 1 < len(SECTORS) else near
        x0 = min(near["x0"], far["x0"]) - 1.0
        x1 = max(near["x1"], far["x1"]) + 1.0
        top = max(near["h"], far["h"]) + 1.0
        bulkhead = HULL
        group = f"Sector{n}"
        scene.box(f"Divider{n}West", ((x0 - DOOR_HALF_WIDTH) / 2, top / 2, z), (-DOOR_HALF_WIDTH - x0, top, 1.0), bulkhead)
        scene.box(f"Divider{n}East", ((x1 + DOOR_HALF_WIDTH) / 2, top / 2, z), (x1 - DOOR_HALF_WIDTH, top, 1.0), bulkhead)
        scene.box(f"Divider{n}Lintel", (0.0, (top + DOOR_HEIGHT) / 2, z), (DOOR_HALF_WIDTH * 2, top - DOOR_HEIGHT, 1.0), bulkhead)
        # The door itself slides up into the lintel. Kinematic, so the game can move it.
        scene.add(entity([
            f'name: Some("Door{n}")',
            'mesh: Some(Gltf("models/door.gltf"))',
            f"material: Some({KIT_AMBER})",
            f"transform: (translation: {vec((0.0, DOOR_HEIGHT / 2, z))})",
            "rigid_body: Some((kind: Kinematic))",
            f"collider: Some((shape: Cuboid(half_extents: {vec((DOOR_HALF_WIDTH, DOOR_HEIGHT / 2, 0.25))})))",
        ]))
        scene.piece(group, FRAME, (0.0, 0.0, z), KIT_AMBER)
        # What is through it, on a plate beside it, lit in that sector's colour; and chevrons on
        # the deck in front, where the shutter comes down.
        scene.sign(f"Sign{n}", n + 1, (-3.7, 2.35, z + 0.53), far["tint"] if far is not near else (0.2, 1.0, 0.4))
        scene.decal(f"Chevrons{n}", (0.0, 0.0, z + 1.25), (3.4, 0.9, 0.5), "chevrons", (-90.0, 0.0, 0.0), roughness=0.55)
        # A console beside it on the side the player arrives from, and a light that the game
        # turns from red to green by swapping which of the two is parked.
        scene.piece(group, CONSOLE, (2.75, 0.0, z + 0.95))
        scene.block(f"Console{n}", (2.75, 0.6, z + 0.95), (0.56, 1.2, 0.46))
        scene.light(f"DoorLocked{n}", (0.0, DOOR_HEIGHT + 0.3, z + 0.9), (1.0, 0.15, 0.1), 160.0, 6.0)
        scene.light(f"DoorOpen{n}", (0.0, PARK_Y, z + 0.9), (0.2, 1.0, 0.35), 160.0, 6.0)
    # Where the ring was boarded: the first sector's own name, facing the airlock.
    scene.sign("Sign0", 1, (3.7, 2.35, DOOR_Z[0] + 0.53), SECTORS[0]["tint"])


def container(scene, name, at, along_z, rgb):
    """A shipping container: a collider, and in the cargo bay's batches its corrugated skin, in
    its own colour, and its frame."""
    skin = textured("container", base=rgb, roughness=1.0, metallic=1.0)
    size = (2.4, 2.6, 6.0) if along_z else (6.0, 2.6, 2.4)
    scene.block(name, at, size)
    scene.piece("Sector2", CONTAINER_SKIN, at, skin, quarter_turn=not along_z)
    scene.piece("Sector2", CONTAINER_FRAME, at, quarter_turn=not along_z)


def build_dressing(scene):
    stains = random.Random(7)
    for i, (x, z, along_z, colour_index) in enumerate(CONTAINERS):
        container(scene, f"Container{i + 1:02}", (x, 1.3, z), along_z, CONTAINER_COLOURS[colour_index])
    # Two are stacked, for height.
    container(scene, "ContainerTop1", (-9.0, 3.9, -22.0), True, CONTAINER_COLOURS[2])
    container(scene, "ContainerTop2", (11.0, 3.9, -38.0), True, CONTAINER_COLOURS[0])

    # The Spine: barricades that alternate sides, and conduits overhead.
    group = "Sector3"
    for i, (x, z) in enumerate([(-2.6, -58.0), (2.6, -64.0), (-2.6, -72.0), (2.6, -80.0), (-2.6, -86.0)]):
        scene.piece(group, BARRIER, (x, 0.7, z))
        scene.block(f"Barrier{i + 1}", (x, 0.7, z), (4.4, 1.4, 0.7))
    for side, x in (("West", -3.6), ("East", 3.6)):
        scene.trim(group, f"Conduit{side}", (x, 4.05, -70.0), (0.5, 0.5, 38.0), "vent", bevel=0.06)

    # Crew deck: two rows of columns, planters glowing green, a low dais in the middle.
    group, k = "Sector4", 0
    columns = kit(glow=SECTORS[3]["tint"], strength=0.45)
    for x in (-8.0, 8.0):
        for z in (-98.0, -107.0, -116.0):
            k += 1
            scene.piece(group, PILLAR, (x, 3.0, z), columns)
            scene.block(f"Pillar{k}", (x, 3.0, z), (1.5, 6.0, 1.5))
    for i, (x, z) in enumerate([(-12.5, -102.0), (12.5, -102.0), (-12.5, -112.0), (12.5, -112.0), (0.0, -95.5)]):
        scene.piece(group, PLANTER, (x, 0.45, z))
        scene.block(f"Planter{i + 1}", (x, 0.45, z), (3.0, 0.9, 1.4))
        scene.glow(group, (x, 0.93, z), (2.7, 0.06, 1.1), (0.2, 1.0, 0.35), 1.6)
    scene.trim(group, "Dais", (0.0, 0.15, -107.0), (7.0, 0.3, 7.0), "panel", collide=True, bevel=0.06)
    scene.trim(group, "DaisEdge", (0.0, 0.05, -107.0), (7.3, 0.1, 7.3), "hazard", bevel=0.03)

    # Reactor: a plinth under the core, a ring of low cover, four pylons.
    group = "Sector5"
    scene.trim(group, "CorePlinth", (CORE[0], 0.5, CORE[2]), (4.0, 1.0, 4.0), "dark", collide=True, bevel=0.12)
    scene.trim(group, "CorePlinthFoot", (CORE[0], 0.1, CORE[2]), (4.6, 0.2, 4.6), "hazard", bevel=0.05)
    scene.glow(group, (CORE[0], 1.03, CORE[2]), (3.4, 0.06, 3.4), (0.35, 0.85, 1.0), 4.0)
    ring = [(9.0, 0.0), (-9.0, 0.0), (0.0, 9.0), (0.0, -9.0), (6.4, 6.4), (-6.4, 6.4), (6.4, -6.4), (-6.4, -6.4)]
    for i, (dx, dz) in enumerate(ring):
        wide = abs(dx) < abs(dz) or (dx != 0.0 and dz != 0.0 and i % 2 == 0)
        size = (3.2, 1.3, 0.8) if wide else (0.8, 1.3, 3.2)
        at = (CORE[0] + dx, 0.65, CORE[2] + dz)
        scene.piece(group, COVERS[wide], at)
        scene.block(f"ReactorCover{i + 1}", at, size)
    for i, (dx, dz) in enumerate([(13.0, 13.0), (-13.0, 13.0), (13.0, -13.0), (-13.0, -13.0)]):
        at = (CORE[0] + dx, 5.0, CORE[2] + dz)
        scene.trim(group, f"Pylon{i + 1}", at, (1.6, 10.0, 1.6), "dark", collide=True, bevel=0.15)
        scene.trim(group, f"Pylon{i + 1}Foot", (at[0], 0.4, at[2]), (2.1, 0.8, 2.1), "hazard", bevel=0.08)
        scene.glow(group, at, (1.7, 9.0, 0.2), (0.35, 0.85, 1.0), 2.5)

    # Stains on the decks: a ship that has been worked in. The engine draws sixteen decals at
    # most and every one of them is looked at for every pixel, so there are a few, not a lot;
    # the doors' chevrons are five more.
    for i in range(6):
        s = SECTORS[1 + i % 4]
        x = stains.uniform(s["x0"] + 1.5, s["x1"] - 1.5)
        z = stains.uniform(s["z1"] + 3.0, s["z0"] - 3.0)
        size = stains.uniform(1.6, 3.4)
        scene.decal(f"Stain{i + 1:02}", (x, 0.0, z), (size, size * stains.uniform(0.6, 1.0), 0.5), "stain",
                    (-90.0, stains.uniform(0.0, 360.0), 0.0), colour=(0.25, 0.22, 0.2, 0.85), roughness=0.25, color_blend=0.6)

    for i, (x, z) in enumerate(CRATES):
        scene.add(entity([
            f'name: Some("Crate{i + 1:02}")',
            'mesh: Some(Gltf("models/crate.gltf"))',
            f"material: Some({CRATE})",
            f"transform: (translation: {vec((x, 0.4, z))}, scale: (0.8, 0.8, 0.8))",
            "rigid_body: Some((mass: Some(14.0)))",
            'collider: Some((shape: Cuboid(half_extents: (0.4, 0.4, 0.4)), layer: "debris"))',
        ]))
    for i, (x, z) in enumerate(BARRELS):
        scene.add(entity([
            f'name: Some("Barrel{i + 1:02}")',
            'mesh: Some(Gltf("models/barrel.gltf"))',
            f"material: Some({BARREL})",
            f"transform: (translation: {vec((x, 0.6, z))})",
            "rigid_body: Some((mass: Some(30.0)))",
            'collider: Some((shape: Cylinder(half_height: 0.6, radius: 0.38), layer: "debris"))',
        ]))


def build_player(scene):
    def gun(name, parts):
        return entity([
            f'name: Some("{name}")',
            "transform: (translation: (0.0, -100.0, 0.0))",
            children(parts, indent=5),
        ], indent=5)

    def part(name, material, at, scale):
        return entity([
            f'name: Some("{name}")',
            "mesh: Some(Cube)",
            f"material: Some({material})",
            f"transform: (translation: {vec(at)}, scale: {vec(scale)})",
        ], indent=6)

    cyan, amber, violet = (0.2, 0.9, 1.0), (1.0, 0.6, 0.1), (0.8, 0.3, 1.0)
    guns = [
        gun("GunCarbine", [
            part("CarbineBody", GUNMETAL, (0, 0, 0), (0.045, 0.07, 0.4)),
            part("CarbineBarrel", DARK, (0, 0.015, -0.3), (0.03, 0.03, 0.22)),
            part("CarbineCell", emissive(cyan, 1.4), (0, 0.038, 0.02), (0.02, 0.008, 0.18)),
            part("CarbineGrip", DARK, (0, -0.08, 0.1), (0.045, 0.1, 0.06)),
        ]),
        gun("GunScatter", [
            part("ScatterBody", GUNMETAL, (0, 0, 0), (0.075, 0.08, 0.36)),
            part("ScatterBarrelL", DARK, (-0.022, 0.01, -0.28), (0.04, 0.04, 0.24)),
            part("ScatterBarrelR", DARK, (0.022, 0.01, -0.28), (0.04, 0.04, 0.24)),
            part("ScatterCell", emissive(amber, 1.4), (0, 0.043, 0.04), (0.03, 0.008, 0.14)),
            part("ScatterGrip", DARK, (0, -0.085, 0.1), (0.05, 0.1, 0.06)),
        ]),
        gun("GunLance", [
            part("LanceBody", GUNMETAL, (0, 0, 0), (0.05, 0.065, 0.5)),
            part("LanceRailTop", DARK, (0, 0.04, -0.42), (0.018, 0.018, 0.5)),
            part("LanceRailLow", DARK, (0, -0.02, -0.42), (0.018, 0.018, 0.5)),
            part("LanceCell", emissive(violet, 2.0), (0, 0.01, -0.42), (0.008, 0.02, 0.46)),
            part("LanceGrip", DARK, (0, -0.08, 0.14), (0.045, 0.1, 0.06)),
        ]),
    ]
    camera = child([
        'name: Some("Camera")',
        "transform: (translation: (0.0, 0.7, 0.0))",
        "camera: Some((fov_degrees: 78.0, near: 0.05, clear_color: (0.004, 0.005, 0.008, 1.0)))",
        children([
            entity([
                'name: Some("Flashlight")',
                "transform: (translation: (-0.22, -0.05, -0.3))",
                "spot_light: Some((color: (0.9, 0.95, 1.0), intensity: 3600.0, range: 34.0, inner_angle: 14.0, outer_angle: 28.0, shadows: true))",
            ], indent=5),
            entity([
                'name: Some("MuzzleFlash")',
                "transform: (translation: (0.0, -100.0, 0.0))",
                "point_light: Some((color: (0.5, 0.85, 1.0), intensity: 1400.0, range: 11.0))",
            ], indent=5),
        ] + guns, indent=4),
    ])
    scene.add(entity([
        'name: Some("Player")',
        "transform: (translation: (0.0, 1.0, 3.0))",
        'collider: Some((shape: Capsule(half_height: 0.5, radius: 0.4), layer: "player"))',
        "character_controller: Some((step_height: 0.35, max_slope_degrees: 50.0, snap_to_ground: 0.3))",
        'components: [(type: "Game")]',
        children([camera]),
    ]))


def enemy_root(name, shape, parts):
    return entity([
        f'name: Some("{name}")',
        f"transform: (translation: {vec((0.0, PARK_Y, 0.0))})",
        "rigid_body: Some((kind: Kinematic))",
        f'collider: Some((shape: {shape}, layer: "enemy"))',
        children(parts),
    ])


def build_enemies(scene):
    red, orange, yellow = (1.0, 0.12, 0.08), (1.0, 0.45, 0.08), (1.0, 0.8, 0.1)
    plate = "(base_color: (0.2, 0.21, 0.24, 1.0), roughness: 0.3, metallic: 0.9)"
    for i in range(POOL[SCOUT]):
        n = f"Scout{i + 1:02}"
        scene.add(enemy_root(n, "Ball(radius: 0.55)", [
            mesh_child(f"{n}Hull", "Sphere", plate, (0, 0, 0), (1.0, 0.8, 1.0)),
            mesh_child(f"{n}Eye", "Sphere", emissive(red, 6.0), EYE_AT[SCOUT], (0.34, 0.34, 0.34)),
            mesh_child(f"{n}Wing", "Cube", DARK, (0, 0, 0.05), (1.7, 0.05, 0.4)),
            mesh_child(f"{n}Fin", "Cube", DARK, (0, 0.3, 0.25), (0.05, 0.5, 0.4)),
            child([f'name: Some("{n}Light")', "transform: (translation: (0.0, 0.0, -0.7))",
                   "point_light: Some((color: (1.0, 0.2, 0.12), intensity: 45.0, range: 4.0))"]),
        ]))
    for i in range(POOL[TURRET]):
        n = f"Turret{i + 1:02}"
        head = child([
            f'name: Some("{n}Head")',
            f"transform: (translation: {vec((0.0, HEAD_HEIGHT, 0.0))})",
            children([
                entity([f'name: Some("{n}Dome")', "mesh: Some(Sphere)", f"material: Some({plate})",
                        "transform: (scale: (0.85, 0.7, 0.85))"], indent=5),
                entity([f'name: Some("{n}Barrel")', "mesh: Some(Cube)", f"material: Some({DARK})",
                        "transform: (translation: (0.0, 0.0, -0.62), scale: (0.16, 0.16, 0.8))"], indent=5),
                entity([f'name: Some("{n}Eye")', "mesh: Some(Cube)", f"material: Some({emissive(orange, 6.0)})",
                        f"transform: (translation: {vec(EYE_AT[TURRET])}, scale: (0.3, 0.07, 0.12))"], indent=5),
            ], indent=4),
        ])
        scene.add(enemy_root(n, "Capsule(half_height: 0.5, radius: 0.5)", [
            mesh_child(f"{n}Base", "Cube", DARK, (0, -0.55, 0), (1.0, 0.9, 1.0)),
            mesh_child(f"{n}Collar", "Cube", emissive(orange, 1.5), (0, -0.08, 0), (0.7, 0.06, 0.7)),
            head,
        ]))
    for i in range(POOL[CRAWLER]):
        n = f"Crawler{i + 1:02}"
        scene.add(enemy_root(n, "Ball(radius: 0.45)", [
            mesh_child(f"{n}Body", "Cube", plate, (0, -0.1, 0), (0.95, 0.4, 1.15)),
            mesh_child(f"{n}Charge", "Sphere", emissive(yellow, 5.0), EYE_AT[CRAWLER], (0.5, 0.5, 0.5)),
            mesh_child(f"{n}LegsFront", "Cube", DARK, (0, -0.3, -0.35), (1.3, 0.12, 0.14)),
            mesh_child(f"{n}LegsBack", "Cube", DARK, (0, -0.3, 0.35), (1.3, 0.12, 0.14)),
            child([f'name: Some("{n}Light")', "transform: (translation: (0.0, 0.5, 0.0))",
                   "point_light: Some((color: (1.0, 0.7, 0.1), intensity: 70.0, range: 4.5))"]),
        ]))
    for i in range(POOL[BULWARK]):
        n = f"Bulwark{i + 1:02}"
        scene.add(enemy_root(n, "Capsule(half_height: 0.7, radius: 0.7)", [
            mesh_child(f"{n}Torso", "Cube", plate, (0, 0.25, 0), (1.35, 1.3, 0.9)),
            mesh_child(f"{n}Head", "Sphere", DARK, (0, 1.15, 0), (0.55, 0.5, 0.55)),
            mesh_child(f"{n}Visor", "Cube", emissive(red, 7.0), EYE_AT[BULWARK], (0.36, 0.08, 0.1)),
            mesh_child(f"{n}ArmL", "Cube", DARK, (-0.95, 0.3, -0.15), (0.4, 0.45, 1.1)),
            mesh_child(f"{n}ArmR", "Cube", DARK, (0.95, 0.3, -0.15), (0.4, 0.45, 1.1)),
            mesh_child(f"{n}LegL", "Cube", DARK, (-0.4, -0.9, 0), (0.45, 1.0, 0.55)),
            mesh_child(f"{n}LegR", "Cube", DARK, (0.4, -0.9, 0), (0.45, 1.0, 0.55)),
            mesh_child(f"{n}Reactor", "Cube", emissive(orange, 4.0), (0, 0.3, 0.46), (0.5, 0.5, 0.06)),
        ]))

    # The Warden: the ship's mind, in a shell that four nodes keep shut.
    cyan, magenta = (0.3, 0.9, 1.0), (1.0, 0.2, 0.8)
    scene.add(entity([
        'name: Some("Warden")',
        f"transform: (translation: {vec(CORE)})",
        "rigid_body: Some((kind: Kinematic))",
        'collider: Some((shape: Ball(radius: 1.7), layer: "enemy"))',
        children([
            mesh_child("WardenCore", "Sphere", emissive(cyan, 7.0), (0, 0, 0), (2.6, 2.6, 2.6)),
            mesh_child("WardenShell", "Sphere", "(base_color: (0.05, 0.055, 0.07, 1.0), roughness: 0.18, metallic: 1.0)", (0, 0, 0), (3.4, 3.4, 3.4)),
            mesh_child("WardenBandA", "Cube", emissive(cyan, 3.0), (0, 0, 0), (3.6, 0.12, 3.6)),
            mesh_child("WardenBandB", "Cube", emissive(cyan, 3.0), (0, 0, 0), (0.12, 3.6, 3.6)),
            child(['name: Some("WardenLight")', "transform: (translation: (0.0, 0.0, 0.0))",
                   "point_light: Some((color: (0.3, 0.85, 1.0), intensity: 2600.0, range: 30.0, shadows: true))"]),
        ]),
    ]))
    for i in range(4):
        n = f"WardenNode{i + 1}"
        scene.add(entity([
            f'name: Some("{n}")',
            f"transform: (translation: {vec((CORE[0], PARK_Y, CORE[2]))})",
            "rigid_body: Some((kind: Kinematic))",
            'collider: Some((shape: Cuboid(half_extents: (0.55, 0.55, 0.55)), layer: "enemy"))',
            children([
                mesh_child(f"{n}Cube", "Cube", emissive(magenta, 5.0), (0, 0, 0), (0.9, 0.9, 0.9)),
                mesh_child(f"{n}Cage", "Cube", DARK, (0, 0, 0), (1.1, 0.2, 1.1)),
                child([f'name: Some("{n}Light")', "transform: (translation: (0.0, 0.0, 0.0))",
                       "point_light: Some((color: (1.0, 0.25, 0.8), intensity: 220.0, range: 7.0))"]),
            ]),
        ]))


def build_pools(scene):
    orange = (1.0, 0.42, 0.08)
    for i in range(BOLTS):
        n = f"Bolt{i + 1:02}"
        scene.add(entity([
            f'name: Some("{n}")',
            f"transform: (translation: {vec((0.0, PARK_Y, 0.0))}, scale: (0.24, 0.24, 0.24))",
            "mesh: Some(Sphere)",
            f"material: Some({emissive(orange, 9.0)})",
            "point_light: Some((color: (1.0, 0.45, 0.12), intensity: 90.0, range: 4.5))" if i < 16 else None,
        ]))
    for i in range(8):
        scene.add(entity([
            f'name: Some("Tracer{i + 1:02}")',
            f"transform: (translation: {vec((0.0, PARK_Y, 0.0))}, scale: (0.02, 0.02, 1.0))",
            "mesh: Some(Cube)",
            f"material: Some({emissive((0.5, 0.9, 1.0), 10.0)})",
        ]))
    spark = (
        "particles: Some((rate: 0.0, burst: 0, max_particles: 60, lifetime: (0.15, 0.45), speed: (2.0, 7.0), "
        "direction: (0.0, 1.0, 0.0), spread_degrees: 180.0, gravity: (0.0, -9.0, 0.0), drag: 1.5, size: (0.07, 0.0), "
        "color_start: (1.0, 0.75, 0.35, 1.0), color_end: (1.0, 0.25, 0.05, 0.0), additive: true, emitting: false))"
    )
    boom = (
        "particles: Some((rate: 0.0, burst: 0, max_particles: 160, lifetime: (0.35, 0.9), speed: (1.5, 9.0), "
        "direction: (0.0, 1.0, 0.0), spread_degrees: 180.0, gravity: (0.0, 1.5, 0.0), drag: 2.5, size: (0.55, 0.05), "
        "color_start: (1.0, 0.7, 0.3, 1.0), color_end: (0.9, 0.15, 0.02, 0.0), additive: true, emitting: false))"
    )
    for i in range(8):
        scene.add(entity([f'name: Some("FxSpark{i + 1:02}")', f"transform: (translation: {vec((0.0, PARK_Y, 0.0))})", spark]))
    for i in range(5):
        scene.add(entity([f'name: Some("FxBoom{i + 1:02}")', f"transform: (translation: {vec((0.0, PARK_Y, 0.0))})", boom]))
    for i in range(3):
        scene.light(f"BoomLight{i + 1}", (0.0, PARK_Y, 0.0), (1.0, 0.55, 0.2), 5200.0, 16.0)


def build_pickups(scene):
    looks = {
        0: ((0.15, 1.0, 0.3), [("Cube", (0.5, 0.16, 0.16)), ("Cube", (0.16, 0.5, 0.16))]),
        1: ((0.2, 0.55, 1.0), [("Cube", (0.42, 0.28, 0.28)), ("Cube", (0.46, 0.06, 0.32))]),
        2: ((1.0, 0.6, 0.1), [("Cube", (0.75, 0.12, 0.14)), ("Cube", (0.2, 0.22, 0.1))]),
        3: ((0.8, 0.3, 1.0), [("Cube", (0.95, 0.08, 0.1)), ("Cube", (0.2, 0.2, 0.1))]),
    }
    for i, (kind, x, z) in enumerate(PICKUPS):
        n = f"Pickup{i + 1:02}"
        colour, shapes = looks[kind]
        parts = [mesh_child(f"{n}Part{k + 1}", mesh, emissive(colour, 3.0), (0, 0, 0), scale)
                 for k, (mesh, scale) in enumerate(shapes)]
        parts.append(child([f'name: Some("{n}Light")', "transform: (translation: (0.0, 0.0, 0.0))",
                            f"point_light: Some((color: {vec(colour)}, intensity: 60.0, range: 3.5))"]))
        scene.add(entity([
            f'name: Some("{n}")',
            f"transform: (translation: {vec((x, 0.9, z))})",
            children(parts),
        ]))
    # What machines leave behind: smaller than a pickup, and parked until something dies.
    for kind, prefix in ((0, "DropHealth"), (1, "DropAmmo")):
        colour, shapes = looks[kind]
        for i in range(DROPS):
            n = f"{prefix}{i + 1:02}"
            parts = [mesh_child(f"{n}Part{k + 1}", mesh, emissive(colour, 3.5), (0, 0, 0), [v * 0.55 for v in scale])
                     for k, (mesh, scale) in enumerate(shapes)]
            if i < 3:
                parts.append(child([f'name: Some("{n}Light")', "transform: (translation: (0.0, 0.0, 0.0))",
                                    f"point_light: Some((color: {vec(colour)}, intensity: 30.0, range: 2.5))"]))
            scene.add(entity([
                f'name: Some("{n}")',
                f"transform: (translation: {vec((0.0, PARK_Y, 0.0))})",
                children(parts),
            ]))
    # Where the way out is, once the core is dead.
    scene.glow("Pod", (0.0, 2.2, DOOR_Z[4] - 3.0), (2.4, 0.2, 0.2), (0.2, 1.0, 0.4), 6.0)
    pod = HULL
    scene.box("PodDeck", (0.0, -0.5, DOOR_Z[4] - 3.5), (8.0, 1.0, 6.0), DECK)
    scene.box("PodBack", (0.0, 2.5, DOOR_Z[4] - 6.5), (8.0, 6.0, 1.0), pod)
    scene.box("PodWest", (-4.0, 2.5, DOOR_Z[4] - 3.5), (1.0, 6.0, 6.0), pod)
    scene.box("PodEast", (4.0, 2.5, DOOR_Z[4] - 3.5), (1.0, 6.0, 6.0), pod)
    scene.box("PodRoof", (0.0, 5.0, DOOR_Z[4] - 3.5), (8.0, 1.0, 6.0), CEILING)
    scene.light("PodLamp", (0.0, 3.8, DOOR_Z[4] - 3.5), (0.3, 1.0, 0.5), 500.0, 9.0)


def write_scene(path=SCENE, dev=False):
    scene = Scene()
    build_shell(scene)
    build_dressing(scene)
    build_player(scene)
    build_enemies(scene)
    build_pools(scene)
    build_pickups(scene)
    scene.flush()
    body = "".join(scene.lines)
    # `None` parts are optional fields left out.
    body = "\n".join(line for line in body.split("\n") if line.strip() != "None,")
    dev_mode = "1.0" if dev else "0.0"
    text = f"""// Breachline: the freighter Halcyon Drift. For samples/breachline_rust.
// Generated by scripts/make_breachline_level.py - change that, not this.
(
    // `base_exposure` is the exposure below, where the brightness option can find it.
    globals: {{ "saved": 0.0, "base_exposure": 1.35, "dev_mode": {dev_mode} }},
    environment: (
        exposure: 1.35,
        bloom_threshold: 1.0,
        bloom_intensity: 0.3,
        ambient_occlusion: Some((radius: 0.6, intensity: 1.1)),
        anti_aliasing: Taa,
        dynamic_gi: true,
        reflections: Some((mode: Auto, resolution: Half, distance: 60.0, max_roughness: 0.45)),
        seed: 2187,
    ),
    entities: [
        (
            // No sun reaches the inside of a ship: this is only the ambient term.
            name: Some("Fill"),
            transform: (rotation: (-60.0, 20.0, 0.0)),
            directional_light: Some((color: (0.6, 0.7, 1.0), intensity: 0.0, ambient: (0.06, 0.066, 0.085))),
        ),
{body}    ],
)
"""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")


def write_layout():
    def rows(items, render):
        return "".join(f"    {render(item)},\n" for item in items)

    sectors = rows(SECTORS, lambda s: (
        f'Sector {{ name: "{s["name"]}", x0: {fmt(s["x0"])}, x1: {fmt(s["x1"])}, '
        f'z0: {fmt(s["z0"])}, z1: {fmt(s["z1"])}, height: {fmt(s["h"])} }}'))
    spawns = rows(SPAWNS, lambda s: f"Spawn {{ sector: {s[0]}, kind: {s[1]}, x: {fmt(s[2])}, z: {fmt(s[3])} }}")
    pickups = rows(PICKUPS, lambda p: f"PickupSpot {{ kind: {p[0]}, x: {fmt(p[1])}, z: {fmt(p[2])} }}")
    eye_names = "[" + ", ".join(f'"{EYE_PART[k]}"' for k in (SCOUT, TURRET, CRAWLER, BULWARK)) + "]"
    eyes = [list(EYE_AT[k]) for k in (SCOUT, TURRET, CRAWLER, BULWARK)]
    text = f"""//! Where things start. Generated by scripts/make_breachline_level.py with the scene, so the
//! two cannot disagree - change that, not this.

pub struct Sector {{
    pub name: &'static str,
    pub x0: f32,
    pub x1: f32,
    /// The end the player comes in by.
    pub z0: f32,
    pub z1: f32,
    pub height: f32,
}}

pub struct Spawn {{
    pub sector: usize,
    pub kind: usize,
    pub x: f32,
    pub z: f32,
}}

pub struct PickupSpot {{
    /// 0 health, 1 ammunition, 2 the scattergun, 3 the rail lance.
    pub kind: usize,
    pub x: f32,
    pub z: f32,
}}

pub const PARK_Y: f32 = {fmt(PARK_Y)};
pub const DOOR_HEIGHT: f32 = {fmt(DOOR_HEIGHT)};
pub const START: [f32; 3] = [0.0, 1.0, 3.0];
pub const CORE: [f32; 3] = {list(CORE)};
/// Doors 1 to 4 lead out of sectors 1 to 4; the fifth is the way off the ship.
pub const DOOR_Z: [f32; 5] = {DOOR_Z};
/// How many of each kind the scene holds: scouts, turrets, crawlers, bulwarks.
pub const POOL: [usize; 4] = {[POOL[k] for k in (SCOUT, TURRET, CRAWLER, BULWARK)]};
pub const KIND_NAMES: [&str; 4] = ["Scout", "Turret", "Crawler", "Bulwark"];
pub const BOLTS: usize = {BOLTS};
pub const TRACERS: usize = 8;
pub const SPARKS: usize = 8;
pub const BOOMS: usize = 5;
pub const BOOM_LIGHTS: usize = 3;
/// Health drops and ammunition drops in the scene: this many of each.
pub const DROPS: usize = {DROPS};
/// The glowing part of each kind: its name after the machine's, and where it is in the machine.
/// A turret's is in its head, which sits `HEAD_HEIGHT` up and is the part that turns.
pub const EYE_NAMES: [&str; 4] = {eye_names};
pub const EYES: [[f32; 3]; 4] = {eyes};
pub const HEAD_HEIGHT: f32 = {fmt(HEAD_HEIGHT)};

pub const SECTORS: [Sector; {len(SECTORS)}] = [
{sectors}];

pub const SPAWNS: [Spawn; {len(SPAWNS)}] = [
{spawns}];

pub const PICKUPS: [PickupSpot; {len(PICKUPS)}] = [
{pickups}];

pub const CRATES: [[f32; 2]; {len(CRATES)}] = {[list(c) for c in CRATES]};
pub const BARRELS: [[f32; 2]; {len(BARRELS)}] = {[list(b) for b in BARRELS]};
"""
    LAYOUT.parent.mkdir(parents=True, exist_ok=True)
    LAYOUT.write_text(text, encoding="utf-8", newline="\n")


def check():
    """No sector may need more of a kind than the pool holds, the boss's scouts included."""
    for sector in range(len(SECTORS)):
        for kind, size in POOL.items():
            wanted = sum(1 for s in SPAWNS if s[0] == sector and s[1] == kind)
            reserve = 4 if (sector == 4 and kind == SCOUT) else 0
            assert wanted + reserve <= size, (SECTORS[sector]["name"], KIND_NAME[kind], wanted, size)


if __name__ == "__main__":
    import sys

    check()
    # The made-to-measure models are this script's to write, so last run's are its to clear
    # out: a size nothing asks for any more should not be left lying in the sample.
    for prefix in ("slab_", "plate_", "built_"):
        for stale in art.MODELS.glob(f"{prefix}*.gltf"):
            stale.unlink()
    write_scene()
    write_layout()
    if "--dev" in sys.argv:
        write_scene(DEV_SCENE, dev=True)
    print(f"wrote {SCENE.relative_to(ROOT)} and {LAYOUT.relative_to(ROOT)}")
