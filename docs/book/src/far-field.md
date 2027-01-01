# Long views

A world several kilometres across does not fit in memory, and most of it is a few pixels at a
time. Phase 77 cuts a world into a **streaming grid**, draws the cells that are not loaded as
**HLOD**, switches content on and off with **data layers**, shows the world as a whole in the
editor's **World** panel, and paints instanced **foliage** onto any surface. The decisions are
[ADR 0116](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0116-long-views.md); the terrain sample's `far_field.ron` is a 4 × 4 km
example.

## The world partition

One entity of the scene carries a `world_partition` section:

```ron
(
    name: Some("World"),
    world_partition: Some((
        cell_size: 256.0,
        layers: [(name: "main", range: 640.0), (name: "detail", range: 192.0)],
        prefetch: 128.0,
        hlod: Some((layer: "main", fade: 64.0, triangles: 6000)),
        data_layers: [(name: "night", active: false)],
        bookmarks: [(name: "The middle", position: (2048.0, 0.0, 2048.0), yaw: 45.0)],
    )),
),
```

A top-level entity streams when it names a grid layer — `grid_layer: Some("main")` — and is
kept in the world while a streaming source (an entity with `streaming_source`, or else the
active camera) is within the layer's `range` of its cell's square. Anything without a grid
layer stays in the persistent scene: put the player, the game's managers and anything
gameplay must always find there.

## How cells stream

- Within `range + prefetch` a cell is read and its models decoded on the I/O workers.
- Within `range` it is due, and joins the world as an added scene (its entities' ids in a
  namespace of its own, as [sub-levels](streaming.md) are).
- Past `range + prefetch` it leaves.

**No frame waits for the disk.** If a due cell is still loading, the grid holds the game's
clock instead: frames are drawn and input is read, but the game's delta is zero and the fixed
step does not run, so the world simply waits a few frames. Every tick of the game is the same
whether the disk was fast or slow (the engine's `world_grid` test walks 4 km on both and
compares every tick). A game that would rather keep moving sets `hold_clock: false`; then a
late cell's entities arrive when it has loaded. A networked session never holds the clock;
its clients take the server's cells.

Gameplay that spawns into a cell should check that the cell is in first (ABI 1.51):
`ctx.world_ready_at(position)` answers whether the cells there are in the world,
`ctx.grid_cell(layer, position)` gives a cell's state (`GridCell::None`, `Idle`, `Loading`,
`Loaded` or `InWorld`; `ACKEE_GRID_CELL_*`) and `ctx.world_streaming_held()` whether the grid is
holding the clock. C++ has the same names; graphs have **World Ready At**, **Grid Cell State**
and **World Streaming Held** under World|Streaming. Positions are the world's, relative to a
moved origin, as every other position gameplay gives is.

## Building the partition

The cook partitions every scene with a `world_partition` section and packs the cells, their
HLOD and an index (`<scene>.cells/`). To stream from the disk while running from the source
tree, press **Build partition** in the World panel (or call `world.build` over MCP): it writes
the same files beside the scene. A partition whose index no longer matches the scene is
ignored and the scene is partitioned in memory as it loads (without HLOD), with a warning.

## Crossing it fast

```toml
# ackee.toml
[streaming]
look_ahead = 2.0
```

With `look_ahead`, cells, sub-levels and terrain are also read where each streaming source will be
in up to that many seconds at the speed it has now, 30 at most. Only the reading is early: what is
in the world, and when, stays as it was, so a replay does the same with it and without it. In the
engine's own test, a flight on a disk that takes 20 ms a read, the clock was held for 35 ticks without
it and 3 with it. A source under 8 m/s needs none and gets none. A disk slower than the travel still holds it. Two or three seconds
suit a car; ask for more in an aircraft.

## HLOD

With an `hlod` section, each cell of that grid layer gets:

- **a proxy**: its meshes merged and simplified to `triangles` (shared between materials by
  their triangle counts), wearing a small baked texture of one `swatch`-texel square per
  material — the material's colour as seen from far away;
- **an impostor layer**: its props that have an `impostor` section, drawn as their octahedral
  impostors.

A cell whose content is not in the world draws its HLOD (out to `distance`, or always when it
is 0). When the content arrives, over `fade` metres the content dithers in while the proxy
dithers out, each pixel drawn by exactly one of the two, and then the HLOD goes. HLOD is
drawing only: it is never saved, never sent to a client, and a server without a renderer has
none.

## Data layers

```ron
(name: Some("Lantern"), data_layer: Some("night"), ...)
```

While a layer is off its entities are not in the world — not hidden, gone — and come back with
the same ids when it is switched on, wherever they had been moved to. Switch a layer in the
World panel (whether it starts on) or while playing (`ackee_engine::data_layers::set_active`,
MCP `world.set_data_layer`, and from gameplay `ctx.set_data_layer("night", true)`, C++
`set_data_layer`, the graph node **Set Data Layer** under World|Layers; ABI 1.51). In networked
play only the server switches; each client switches on the same tick. A save keeps the switches
and the held-back entities. Gameplay's switch is made at the end of the frame, since it spawns
and despawns entities; `ctx.data_layer(name)` (`Option<bool>`, the node **Data Layer**) answers
with the switch asked for at once.

## The World panel

**Window › World** shows every cell of a grid layer as a square, shaded by triangles, memory or
entities; the camera's position is the red dot. Click a cell to fly there; **Shift-drag** a
rectangle to make it the loading region (streamed entities outside it are hidden in the scene
view, so a large world edits like a small one); **Show every cell** clears it. Bookmarks are
saved in the section. The MCP tools are `world.cells`, `world.region`, `world.bookmark`,
`world.set_data_layer` and `world.build`.

## Painting foliage

An entity with a `painted_foliage: Some((file: "far_field.painted.ron"))` section draws the
file's instances: every foliage *type* is a `*.foliage.ron` layer (meshes, levels of detail,
impostor, wind, cull distance) with the rules the brush places it by:

```ron
(types: [
    (name: "palm", foliage: "foliage/palm.foliage.ron", density: 0.3, spacing: 4.0,
     slope: (0.0, 30.0), height: (0.0, 80.0), scale: (0.9, 1.25), align_to_normal: 0.2),
])
```

In the World panel, name the file, tick the types, set the radius, strength and seed, and
press **Paint**: drag in the viewport to paint onto whatever is under the pointer (terrain,
rocks, roofs), with **Ctrl** to erase. Each stroke is one undo step. Placement comes from a
lattice fixed in the world, so painting over the same spot again adds nothing. A
`foliage_volume` section (a box, a file, the types and a seed) is filled with **Fill selected
volume** or `foliage.fill_volume`; filling again replaces exactly what it placed. Instances are
rows of the file, never entities. Keep the entity that holds the file in the persistent scene
(no `grid_layer`): its file and layers are read when it spawns, which a cell joining the world
must not do; the GPU culls its instances by each type's distance.

## Reference

| Section | Where | What |
|---|---|---|
| `world_partition` | one entity | grid layers, prefetch, `hold_clock`, HLOD, data layers, bookmarks |
| `grid_layer` | top-level entity | the grid layer it streams in |
| `data_layer` | any entity | the data layer it belongs to |
| `painted_foliage` | any entity | the painted foliage file it draws |
| `foliage_volume` | any entity | a box the editor fills with painted foliage |
