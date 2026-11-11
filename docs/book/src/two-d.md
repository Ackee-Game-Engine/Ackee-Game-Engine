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
  empty cell. You rarely type them by hand: the editor's Tiles panel paints them (below),
  MCP's `tilemap.paint` paints them with a brush, a rectangle, a fill, a terrain or the
  rule-aware eraser and `tilemap.read` reads them back, and a generator writes them through
  `ackee_2d`, as the platformer's does.
- **Drawing.** A map draws chunk by chunk through the sprite batches, on both tiers. Only the
  chunks on screen are drawn, so a map of a million cells costs what its visible part costs.
- **Layer order.** Layers draw in the order of their `layer`, as sprites do.
- **Animated tiles.** These show their frames, and the map is redrawn only when one of them
  turns a frame.

A layer with **`collision`** turns its full tiles into closed chains. Neighbouring tiles merge,
so there is no gap and no edge counted twice. Each polygon tile adds its own outline. These
outlines are the static colliders of 2D physics and the occluders of 2D lights.

### Painting in the editor

**Window ▸ Tiles** opens the Tiles panel. Select an entity with a tilemap and it shows:

- the **palette**, the tile set's sheet cut into its tiles (click one to choose it; hovering
  shows its terrain, collision, tags and animation), with a zoom;
- the **layer** to paint, and the brush's **size** (1 to 16 cells a side);
- the **terrains** of the tile set, each a chip that picks it for terrain painting;
- the **tools**: *Brush*, *Rectangle*, *Fill*, *Terrain*, *Erase* and *Pick*.

With *Paint in the viewport* on, the tool works under the pointer, the cells it would touch
outlined. The brush, terrain and eraser paint every cell the pointer crosses while the button
is held (Erase empties cells and lets their terrain neighbours retile, so an edge appears);
the rectangle is dragged out and painted when the button comes up; the fill floods the region
under the pointer, inside the layer's tiles grown by one cell; Pick takes the tile under the
pointer (and its terrain). Esc lets go of a stroke unfinished, and Alt leaves the button to
the camera.

Each stroke is one undo step. The map on screen is changed in place and drawn again through
its chunk cache, so a stroke on a large map costs the chunks it touched. The panel paints
through `ackee_editor_core::tile_painter`, the code MCP's `tilemap.paint` uses.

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

Each light adds its colour, falling off smoothly to its radius. Lighting is worked out for
every pixel of the scene's sprites, tiles and skeleton meshes, on both tiers:

- **Shadows.** Where a tilemap's collision outline (or any `Occluder2d`) stands between the
  light and a point, that point gets only the ambient. Each light that casts shadows has a
  mask: the polygon it sees past the occluders (`ackee_2d::light::visibility`), drawn into a
  texture centred on it. The light reaches `penetration` world units (default 0.5) into the
  walls it falls on, so the faces of walls toward it are lit.
- **Soft edges.** The mask is read over a disc that grows from nothing at the light to
  `softness` world units (default 0.4) at its radius, so a shadow's edge sharpens near what
  casts it and softens with distance.
- **Normal maps.** A sprite's `normal_map` (or a tile set's `normal_sheet`) is an image in the
  texture's layout, green up as OpenGL's are. A light at `height` world units above the plane
  (default 1) shades it by how its normals face the light, turned and flipped with the sprite.
  A sprite without one is lit flat, as before.

```ron
(name: Some("Rock"), sprite: Some((texture: Some("rock.png"), normal_map: Some("rock_n.png")))),
light_2d: Some((radius: 6.0, height: 1.5, softness: 0.6, penetration: 0.25)),
```

A frame shades with at most 16 lights; with more on, the 16 nearest the camera. A scene
without `ambient_2d` draws its sprites exactly as it always has.

Gameplay changes a light's shape with `ctx.set_light_2d_shape(light, height, softness,
penetration)` (C++ `set_light_2d_shape`, the graph node **Set Light 2D Shape** under 2D|Lights;
ABI 1.51). It answers false for an entity without a 2D light or a value that is negative or not
finite.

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

- the first armature's bones (with their lengths) and slots;
- the default skin's first display of each slot: an image, or a **mesh** of it (vertices,
  UVs and triangles; a skinned mesh's vertices weighted to their bones as its `bonePose`
  binds them), drawn as triangles among the sprites;
- **IK** constraints of one bone (it points at its target) or two (they bend, `bendPositive`
  or the other way, so the end bone's tip reaches the target, or lie straight toward one out
  of reach), taken by their `weight`;
- the translate, rotate and scale frames, and meshes' deform (`ffd`) frames. A frame with a
  `curve` tweens along its Bézier, one with `tweenEasing` eases as DragonBones eases (0 is
  straight, below 0 eases in, up to 1 eases out, above 1 both), and one with neither holds;
- the animation's **events** and sounds. The ones a step passes are on the skeleton's
  `Skeleton2d::fired` for that frame, every loop of a looping clip.

It does not read IK, colour or slot timelines, armature displays or skews other than
rotations. Sound events are reported, not played.

Gameplay reads the events of the frame (ABI 1.51): `ctx.skeleton2d_events(entity)` in Rust and
`skeleton2d_events(entity)` in C++ give each one's name and kind (`Skeleton2dEventKind::Event`
or `Sound`), and the pure node **Skeleton 2D Events** under 2D|Skeletons gives them as two
arrays, `names` and `kinds`. They stand for the frame, so every component that reads them sees
the same list.

## Sprite atlases

An atlas file asks the cook to pack images onto pages:

```ron
// sprites/sprites.atlas.ron: every PNG in sprites/ (and below, with recursive: true).
(source: Folder(), padding: 2, extrude: 1, max_size: 2048)
// Or the images one scene draws: its sprites, its tilemaps' sheets, its skeletons' slots.
(source: Scene("level.ron"), exclude: ["sprites/huge_backdrop.png"])
```

`ackee_2d::atlas::pack` packs them shelf by shelf, tallest first. It leaves padding between
images and copies each image's edge texels outward into that padding, so a filtered sample at
an image's edge never picks up its neighbour. The same images always give the same atlas.

The cook writes the pages (`sprites/sprites.atlas.0.png`, ...) and `atlas.index.ron`, which
says where every packed image went, and leaves the images themselves out of the pack. A
packaged game looks each image a sprite names up in the index: a sprite, a sprite sheet's
frames, a nine-slice, a tilemap's sheet and a 2D skeleton's slots draw their region of the
page, pixel for pixel as the loose image draws. An image a material samples is cooked as well,
and the images of sprites and tile sets with normal maps are not packed (the two images share
their UVs). A game run from loose files has no index and draws the images themselves.
