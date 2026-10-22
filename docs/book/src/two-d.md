# Tilemaps, 2D physics and 2D lights

Phase 58 adds what a 2D game needs beyond sprites: tilemaps, physics in the plane, lights
with shadows, nine-slices and 2D skeletons. The 2D camera, sprites and sheets are described in
[2D games and sprites](sprites.md).

The plane is the world's XY: x right, y up. A 2D entity keeps an ordinary transform, and 2D
systems read and write its x, its y and its angle about z.

The platformer (`samples/platformer_rust` and `samples/platformer_cpp`) puts all of it together.
It has a level painted by rule, a skeletal hero who runs and jumps as a 2D character and
takes coins by emptying their tiles, a crate, and lights. Its C++ and Rust runs give the same
report. Its assets come from `cargo run -p ackee_2d --example make_platformer_assets`.

## Tile sets

A tile set is a `*.tileset.ron` file beside its sheet. It cuts the sheet into tiles and says
what each tile is beyond its picture:

```ron
(
    sheet: "tiles.png",
    tile_size: (16, 16),
    columns: 8,
    count: 64,
    spacing: 0,
    margin: 0,
    tiles: {
        1: (collision: Full, tags: ["ground"]),
        2: (collision: Polygon([(0.0, 1.0), (1.0, 1.0), (1.0, 0.0)])),  // a slope, y down
        9: (animation: Some((frames: [9, 10, 11], fps: 6.0))),
    },
    terrains: [(name: "grass", rule: Blob, first: 16), (name: "water", rule: Wang, first: 63)],
)
```

A **terrain** is painted by rule. Its tiles are a run of the sheet, in the rule's order:

- **`Blob`** uses 47 tiles. A tile is chosen from all eight neighbours, and a corner counts
  only when both edges beside it do. Tile `i` is drawn for the `i`-th reduced mask in
  increasing order (`ackee_2d::autotile::BLOB_MASKS`).
- **`Wang`** uses 16 tiles. A tile is chosen from the four edge neighbours, with N 1, E 2,
  S 4 and W 8.

## Tilemaps

A `tilemap` section puts a map on an entity. It names the tile set, gives the size of a cell
in world units, and holds one or more layers:

```ron
(name: Some("Level"), tilemap: Some((
    tileset: "tiles.tileset.ron",
    cell_size: (1.0, 1.0),
    layers: [(name: "ground", layer: 0, collision: true, navigation: true, chunks: [...])],
))),
```

How a map is stored and drawn:

- **Cells.** Cells are `(x, y)`, with rows growing downward from the entity. They may be
  negative.
- **Chunks.** Cells are stored in chunks of 32 × 32, as runs of tile indices; `65535` is an
  empty cell. You rarely type them by hand. MCP's `tilemap.paint` paints them with a brush,
  a rectangle, a fill, a terrain or the rule-aware eraser, and `tilemap.read` reads them back.
  A generator writes them through `ackee_2d`, as the platformer's does. The editor has no
  painting UI yet: the painter it will use is `ackee_editor_core::tile_painter`.
- **Drawing.** A map draws chunk by chunk through the sprite batches, on both tiers. Only the
  chunks on screen are drawn, so a map of a million cells costs what its visible part costs.
- **Layer order.** Layers draw in the order of their `layer`, as sprites do.
- **Animated tiles.** These show their frames, and the map is redrawn only when one of them
  turns a frame.

A layer with **`collision`** turns its full tiles into closed chains. Neighbouring tiles merge,
so there is no gap and no edge counted twice. Each polygon tile adds its own outline. These
outlines are the static colliders of 2D physics and the occluders of 2D lights.

A layer with **`navigation`** marks its colliding tiles as walls of a navigation grid
(`ackee_2d::navgrid::NavGrid::from_tilemap`). Paths across the grid use A* over eight
neighbours and never cut a blocked corner.

## In gameplay (ABI 1.39)

Both SDKs give a module these calls:

- a 2D body's velocity and impulse;
- rays in the plane;
- character moves (moved, grounded);
- tiles read, set (`None` erases and retiles the neighbours) and painted by terrain;
- skeleton clips;
- a 2D light's colour, intensity and radius.

Graph nodes give the same calls under **2D**. A tile change redraws the map, rebuilds its
outline and updates its colliders.

## 2D physics

2D physics is chosen for each scene. It runs only when the scene's environment has a
`physics_2d` section, so a 3D game is untouched:

```ron
environment: (physics_2d: Some((gravity: (0.0, -9.81)))),
```

An entity takes part with a `physics_2d` section. The section can hold a body, a collider, a
joint and a character controller, in any combination:

```ron
(name: Some("Crate"), transform: (translation: (5.0, 3.0, 0.0)),
 physics_2d: Some((
    body: Some((kind: Dynamic)),
    collider: Some((shape: Box(half_extents: (0.25, 0.25)), friction: 0.6)),
 ))),
```

The available kinds and options:

- **Shapes:** `Box`, `Circle`, `Capsule` (along y), `Polygon` (the convex hull of its points)
  and `Chain`.
- **Joints:** `Fixed`, `Revolute` and `Prismatic`, to another entity by scene id or to the
  world. Revolute and prismatic joints take optional limits.
- **Layers:** colliders use the project's `[physics.layers]`, as 3D colliders do.

The simulation steps on the fixed tick, after gameplay's own frameworks.

The world hash (`Physics2d::world_hash`) covers every body's position, rotation and
velocities, in entity order. Snapshots copy the whole simulation, so rollback and replays
give the same bits. Physics runs in the host, so a C++ module and a Rust module see the same
simulation.

## 2D lights

To light a scene's sprites and tiles with 2D lights, give its environment an `ambient_2d`, the
light everything has:

```ron
environment: (ambient_2d: Some((0.1, 0.1, 0.15))),
```

Then add `light_2d` sections:

```ron
(name: Some("Torch"), transform: (translation: (2.0, 2.0, 0.0)),
 light_2d: Some((color: (1.0, 0.8, 0.5), intensity: 1.5, radius: 6.0, shadows: true))),
```

Each light adds its colour, falling off smoothly to its radius. Where a tilemap's collision
outline (or any `Occluder2d`) stands between the light and a point, that point gets only the
ambient. Lighting is worked out at each sprite vertex, which works on both tiers. A tile's
shadow edge therefore falls on tile corners. Normal-mapped sprites are not built.

## Nine-slices

A sprite with `nine_slice: Some((left, top, right, bottom))` keeps those borders at their size
as it stretches. The borders are given in texels of one frame. The edges stretch along one
axis and the middle along both, which suits panels, buttons and frames.

## 2D skeletons

A `skeleton_2d` section reads a DragonBones JSON file (format 5.x) and adds one sprite for each
slot, as children of the entity, posed every frame by the clip that is playing:

```ron
skeleton_2d: Some((file: "hero/hero_ske.json", images: "hero/parts", clip: Some("walk"),
                   pixels_per_unit: 100.0, layer: 5)),
```

The importer reads:

- the first armature's bones and slots;
- the default skin's first display of each slot;
- the translate, rotate and scale frames, which tween linearly when they have `tweenEasing`
  and hold their value when they don't.

It does not read meshes, IK, curves, events or skews other than rotations.

## Sprite atlases

`ackee_2d::atlas::pack` packs sprites into pages, shelf by shelf with the tallest first. It
leaves padding between sprites and copies each sprite's edge texels outward into that padding,
so a filtered sample at a sprite's edge never picks up its neighbour. The same sprites always
give the same atlas. The cook does not yet pack a scene's sprites by itself.
