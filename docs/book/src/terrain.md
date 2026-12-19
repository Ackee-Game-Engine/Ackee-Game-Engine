# Terrain

A terrain is large heightmapped ground, split into square tiles so it can stream in pieces.
An entity with a `terrain` component places one, centered on the entity:

```ron
(
    name: Some("Island"),
    transform: (translation: (0.0, -4.0, 0.0)),
    terrain: Some((
        asset: "terrain/island.terrain.ron",
        world_size: 2000.0,
        height_scale: 200.0,
        layer: "ground",
        friction: 0.8,
        load_radius: 600.0,
        tile_budget: 40,
    )),
)
```

- `asset`: the terrain's manifest, relative to the asset directory.
- `world_size`: the size along X in meters. Tiles are square, so the size along Z follows from
  the tile grid (an 8 × 8 terrain 2000 m wide is 2000 m deep, with 250 m tiles).
- `height_scale`: the height in meters of the highest possible sample. Heights run from the
  entity's position up to `height_scale` above it.
- `layer` and `friction`: the collision layer (`default` unless set) and friction (0.7) of
  the ground (see [Collisions](#collisions)).
- `load_radius` and `tile_budget`: how far around cameras tiles stream in (500 m), and how many
  tiles stay loaded at most (36) (see [Streaming](#streaming)).

Only the entity's position applies: terrains are not rotated or scaled.

The [island sample](samples.md#island) (`samples/terrain_rust` and `samples/terrain_cpp`) is
all of this chapter at once: a 2 × 2 km terrain of 8 × 8 tiles, four painted layers, grass and
palms, height field collisions under a walking character, and footsteps chosen by the ground
underfoot.

## Editing terrain
The editor's **Terrain** panel (beside the inspector) creates terrains and edits the selected
one:

- **New terrain** writes a flat terrain (one `ground` layer) to `terrain/<name>.terrain.ron`
  with the tile grid, size and height scale you choose, and adds an entity placing it.
- Select a terrain and turn on **Paint in the viewport**. Holding the left button over the
  terrain applies the brush; the outline on the ground shows its radius and, inside, where it
  works at full strength (its hardness). Alt+drag still orbits the camera.
- **Sculpt:** raise, lower, smooth, flatten (toward the height where the stroke started), noise
  (with a size and seed) and ramp (a straight slope from where the stroke started to the brush).
- **Paint:** a splat layer, holes (and filling them), grass density, and trees of a tree layer
  the manifest lists, `spacing` meters apart. Painting trees where they already stand adds none;
  erasing removes them.
- **Heightmap:** import or export the whole terrain's heights as a 16-bit grayscale PNG or a
  16-bit RAW file (`.raw` or `.r16`), `tiles × 256 + 1` samples along each side. Rows start at
  the terrain's −Z edge and columns at its −X edge.

Each brush stroke, and each import, is one undo step. Edits stay in the editor until you save
the scene, which writes only the tiles that changed; play mode already uses them.

## Files
A terrain is a manifest plus one file per tile, in a directory named after it:

```text
terrain/
  island.terrain.ron
  island_tiles/
    0_0.tile
    1_0.tile
    ...
```

The manifest lists the tile grid, the layers painted on it, and a content hash for each tile:

```ron
(
    version: 1,
    tiles: (8, 8),
    layers: [
        (name: "grass", albedo_texture: Some("textures/grass.png")),
        (name: "sand", albedo: (0.62, 0.55, 0.38), roughness: 0.8),
        (name: "rock", size: 6.0, albedo_texture: Some("textures/rock.png")),
    ],
    hashes: [
        "5f0c3a9e81d2b467",
        ...
    ],
)
```

A larger terrain can store bigger tiles, or only some of its grid: see
[Large worlds](large-worlds.md#larger-terrains). Tools write the tiles and their hashes. The layer settings (see [Layers](#layers)) can be
edited by hand. Each tile holds:

- **Heights:** 257 × 257 16-bit samples. The last row and column repeat the neighbouring
  tile's first, so tiles meet without gaps. One sample step is `height_scale / 65535`, which
  is 3 mm for a 200 m range.
- **Splat weights:** eight layer weights at each sample, stored as two RGBA8 maps. Unpainted
  ground counts as the first layer.
- **Holes:** one bit per cell (256 × 256 cells). A hole has no ground to stand on, render or
  hit: use holes for cave entrances.
- **Foliage density:** one byte per cell, where grass grows (see [Foliage](#foliage)).
- **Trees:** the trees painted on the tile.

The hashes tie the files together. If a tile doesn't match the hash its manifest records, the
terrain refuses to load with "save the terrain again". Saving through the engine's terrain
API writes only the tiles that changed, then the manifest.

## Layers
Each layer can have up to three textures, named relative to the asset directory:

```ron
(
    name: "rock",
    size: 6.0,
    albedo_texture: Some("textures/rock_albedo.png"),
    normal_texture: Some("textures/rock_normal.png"),
    orm_texture: Some("textures/rock_orm.png"),
),
```

- `albedo_texture`: the colour. Its alpha is the layer's height map (see below); leave it
  opaque if you don't have one.
- `normal_texture`: a tangent-space normal map with green pointing up the image (the glTF and
  OpenGL convention).
- `orm_texture`: ambient occlusion in red, roughness in green, metallic in blue.
- `size`: how many meters one repeat of the textures covers (4 m by default).
- `albedo`, `roughness` and `normal_scale` multiply the textures (and give an untextured layer
  its colour and roughness).
- `albedo_parameter` and `roughness_parameter` name global material parameters that multiply the
  layer's colour (rgb) and roughness (x): one value can tint or wet the ground with everything
  else that names it.

All textures of one kind (every layer's albedo, say) are drawn at one size. Give them the same
size, or sizes that are powers of two apart (a 2048² texture next to 1024² ones is drawn from
its 1024² mip level). `ackee cook` refuses other sizes, and compresses the textures like
material textures.

These settings apply to the whole terrain:

- `height_blend` (0.2): where layers are painted over each other, the one with the higher
  height map shows first, and a layer more than this far below the top one disappears. Lower
  values give sharper, more detailed transitions; 1 blends almost evenly.
- `macro_variation` (0.25): large-scale brightness noise that hides texture repetition in the
  distance. 0 turns it off.
- `far_scale` (0, off): how many times larger the layers' textures are laid in the distance, so
  they do not repeat every few metres to the horizon. They are blended over 18 to 90 m. Pick a
  number that is not whole (5.3, say), so the two layings never line up.
- `specular` (1): how strongly the ground mirrors light. Grass and loose soil want a third or less;
  at 1 a low sun bleaches them white. Wet ground mirrors as water whatever this is.
- `ground_map` (none): a picture over the whole terrain, its top left in the (-X, -Z) corner, whose
  values are taken as stored (linear). rgb multiplies the layers' colour, and one half leaves it
  alone; alpha is how much of the sky the ground sees, and stands in for the shadows past the last
  cascade. Put in it what no tiling layer holds: a field's own colour, a damp hollow, the shade
  under a wood. It stays on the GPU whole: 2048 px is 16 MB, or 4 MB cooked.

Steep slopes are textured from the side as well as from above (triplanar mapping), so cliffs
don't smear. The Downlevel tier draws the first four layers only and uses side projections
near the camera only.

## Rendering
A scene's terrain is drawn as soon as it spawns in a game with a window (headless worlds skip
it). The renderer draws nearby ground in full detail and distant ground coarser:

- Each tile is a quadtree of patches of 32, 64, 128 and 256 cells, all drawn with one shared
  32 × 32 grid. Nearby patches use every height sample, distant ones every eighth.
- Near the end of its range, a patch's vertices slide smoothly onto the coarser grid, so
  detail changes without popping and patches of different detail meet without cracks.
- Normals and holes are shaded per pixel from the full-resolution tile, whatever detail the
  geometry has.
- Terrain casts and receives shadows (cascades use coarser patches), is lit by local lights,
  light probes and the sky, and works with ambient occlusion and TAA.
- [Decals](rendering.md#decals) paint it like any other surface, on the Full tier: a track, a
  scorch or a puddle is a decal entity over the ground rather than a layer painted into it. A
  decal's normal image leans the ground along world X and -Z, as a layer's normal map does, and
  rain and snow lie on top of what it painted.
- Both render tiers draw it the same way: heights are read in the vertex shader with
  `textureLoad`, which the Downlevel tier supports.

The GPU holds up to 128 tiles of a terrain at once; streaming decides which (see below).

Renderer code can draw terrains without scenes: `Renderer::create_terrain` makes a GPU
terrain, `upload_terrain_tile` and `remove_terrain_tile` add and remove tiles, and a
`TerrainRenderer` component on an entity draws it at the entity's translation.

## Foliage
Grass and trees are *foliage layers*, each described by a `*.foliage.ron` file:

```ron
(
    version: 1,
    lods: [
        (mesh: "foliage/grass.glb", distance: 25.0),
        (mesh: "foliage/grass_far.glb", distance: 50.0),
    ],
    density: 6.0,
    scale: (0.7, 1.2),
    max_tilt: 10.0,
    slope: (0.0, 35.0),
    cull_distance: 50.0,
    wind: (strength: 0.15, frequency: 0.8),
)
```

- `lods`: meshes from nearest to farthest (up to four), each drawn up to its `distance`. Each is
  a glTF file's first mesh with its material, so grass cards use a masked, double-sided material.
- `density`: grass blades per square meter where the terrain's foliage density is full.
- `scale`, `random_yaw` (on), `max_tilt` (degrees) and `align_to_ground` (0 upright, 1 along the
  ground): how instances vary.
- `slope` (degrees) and `height` (meters above the terrain's base): where they may grow.
- `cull_distance`: nothing farther from the camera is drawn.
- `wind`: how far tops sway per meter of height, and how often. Which way they lean is the
  world's wind, which the weather drives (on the Full tier, the wind where each stands: see
  [The wind field](weather-map.md#the-wind-field)); `strength` is what this layer scales it by, so
  a birch bends where a fir barely moves. The metres are quoted at ten metres a second with
  no gust — the wind a scene with no weather in it has — and a harder wind or a gust bends
  the layer further.
- `shadows`: whether the layer casts shadows (costly for dense grass; good for trees).
- `collider`: an upright capsule (`radius`, `height`) per painted instance, scaled with it.
- `fell`: what knocks a painted instance down (see [Felling trees](#felling-trees)).
- `tint_parameter`: a global material parameter whose rgb multiplies the layer's colour, such as
  a [season](weather-map.md#seasons)'s tint.
- `leaf`: how the leaves take the light, four shares from 0 (the default) to 1. `translucency` lets
  the sun behind a leaf through. `occlusion` darkens what sees little of the sky, read from the
  x of the mesh's second UV set (1 is open sky), so a mesh must have one. `variation` makes plants
  differ in brightness and hue. `ground` is how much of the terrain's `ground_map` colour a plant
  takes where it stands (the Full tier).
- `impostor`: distant instances drawn as
  [impostors](terrain-generation.md#impostors-in-the-distance).
- `virtual_geometry`: the layer drawn as
  [virtual geometry](virtual-geometry.md#foliage-as-virtual-geometry) where the device can.

The terrain manifest names its foliage:

```ron
    grass: [
        (foliage: "foliage/grass.foliage.ron", layer: Some("grass")),
        (foliage: "foliage/flowers.foliage.ron"),
    ],
    trees: [
        "foliage/pine.foliage.ron",
    ],
```

- **Grass** grows wherever a tile's foliage density is above zero, only on the named splat layer
  when `layer` is set. It isn't saved anywhere: every blade comes from a hash of its tile, cell
  and grass layer, so it's the same on every machine and every run, and painting density
  changes it immediately.
- **Trees** are painted: each tile stores its trees (position, rotation, scale and which entry of
  `trees` they are). They stand on the ground wherever it is, so sculpting under a tree moves it
  with the ground. Trees with a `collider` block characters and bodies.

### Felling trees
A tree with a `collider` stops everything, until its layer says what it falls to:

```ron
    collider: Some((radius: 0.25, height: 9.0)),
    fell: Some((momentum: 40000.0)),
```

- `momentum` (kg·m/s): a body that brings more fells the tree. 40,000 is a 60 t tank at 2.4 km/h,
  or a car of 1.5 t at 96 km/h.
- `loss` (kg·m/s): what the tree takes from the body, a tenth of `momentum` unless set.

Both are for a tree of scale 1 and grow with the square of its scale. The tree is felled in the
step before the body would touch it, so the body is never stopped: it slows by `loss` and no
more. Dynamic bodies fell trees, and kinematic ones that have a mass. A layer with `fell` and no
`collider` (a hedge, say) is flattened by what drives over it, as if it had a trunk two metres
tall and 15 cm thick.

A felled tree loses its collider and topples the way it was pushed, in 1.5 to 2.5 seconds by its
height, then lies where it fell. Nothing of the tile changes, so the [terrain
check](#terrain-in-a-networked-game) doesn't either. Saves keep which trees are down (the `felled`
list they write into the `terrain` section), and a load has them lying.

Gameplay fells trees too, and tells them from the ground (scripting API 1.57). Both languages
have these, and graphs under **Terrain**:

| Rust | C++ | |
|---|---|---|
| `ctx.terrain_tree_at(point, radius)` | `terrain_tree_at(point, radius)` | The standing tree whose trunk is nearest, within `radius`: its `layer`, `position`, `scale`, tile and index |
| `ctx.terrain_fell_trees(center, radius, direction, strength)` | the same | Fells the trees in a sphere, along `direction` or (for zero) away from the centre; `strength` in kg·m/s against each layer's `fell`. How many fell |
| `ctx.terrain_trees_felled()` | the same | The trees that started to fall this frame, whatever felled them, with the `direction` each goes |

```rust
// A shell that hit something.
if let Some(tree) = ctx.terrain_tree_at(hit.point, 0.2) {
    ctx.terrain_fell_trees(hit.point, 0.3, shell.direction, shell.mass * shell.speed);
} else {
    // The ground: a crater.
}

// In on_update, on every machine: what it sounds like.
for tree in ctx.terrain_trees_felled() {
    ctx.play_sound_at("sounds/tree_fall.ogg", tree.position, 1.0, Spatial::default());
}
```

In a networked game the server's trees are everyone's: `terrain_fell_trees` answers 0 on a client,
which sees the server's trees fall, and one that joins later finds them lying. A client fells what
its own predicted body runs into at once, and stands a tree up again if the server does not agree
within two seconds. The navigation mesh keeps its hole where a felled tree stood.

Foliage grows around the camera as tiles stream in, a few patches of grass a frame, and is
dropped again behind it. The Full tier culls every instance on the GPU; the Downlevel tier
culls on the CPU, so keep dense grass's `cull_distance` short there.

## Collisions
Terrain collides where something needs it: the tiles near a *streaming source* get height
field colliders, and tiles left behind lose them again.

- Cameras and character controllers are streaming sources: tiles within 64 m of them
  (horizontally) collide.
- Dynamic rigid bodies keep the tile under them (within 4 m) collidable, so a ball that rolls
  away from the player doesn't fall through the ground.
- Any other entity becomes a source with a `streaming_source` component, reaching as far as
  you like:

  ```ron
  (
      name: Some("Patrol"),
      streaming_source: Some((collider_radius: 120.0)),
  )
  ```

- A tile keeps its collider until every source is 16 m past its reach, so walking back and
  forth over a tile edge doesn't rebuild it.
- A dedicated server has no cameras; its players' character controllers keep the ground under
  them.

The colliders split cells along the same diagonal as terrain queries, so a raycast hits within
a millimeter or two of `height_at`, and holes have no collider: bodies and rays fall through.
Ray hits and contacts report the terrain entity. Gameplay code can change a streaming source's
`collider_radius` by name at runtime.

## Streaming
A terrain doesn't load all at once. When its scene spawns, only the manifest loads; tiles
stream in around the streaming sources every frame, and old ones are dropped:

- Around cameras, tiles within `load_radius` load in the background, nearest first, a few at a
  time, so the terrain appears ahead of the camera.
- The tiles every source needs for collisions (its collider reach plus 16 m) load before the
  frame's physics runs, even if the background reads are behind, so a character never walks
  onto ground that hasn't loaded.
- Once more than `tile_budget` tiles are loaded (each about 0.7 MB), the tiles that were needed
  longest ago and are out of reach are dropped. Tiles in reach are never dropped, so pick a
  budget that covers the camera's `load_radius`: with 250 m tiles, a 500 m radius needs about
  25 tiles.
- The renderer receives at most two new tiles a frame, nearest the camera first. The budget is
  limited to the 128 tiles the GPU holds.
- A dedicated server has no cameras, so it loads only the tiles under its players' colliders.
- In the editor, terrain streams around the editor camera.

Tiles stream from packs as well as loose files, and each is checked against its manifest's
hash as it loads; a tile that fails to load is logged and left out.

## Terrain in a networked game
Terrain is never replicated: server and client each walk on the tiles they loaded. So the
terrain is part of the [connect check](networking.md#the-terrain-check). Hosting or joining
hashes the level's terrains — every tile's content, plus the `world_size`, `height_scale`,
`layer` and `friction` the scene gives them — and a client whose ground hashes to something
else is refused with `Refusal::Terrain`, instead of joining and falling through it:

```text
WARN the server refused us refusal=terrain 186d537eebd5e956 (the server has ad6ff18ca13074ee)
```

Installing the game elsewhere, or streaming with a smaller `tile_budget` or `load_radius`,
changes nothing: neither the path nor the memory settings are part of the hash. Cooking the
terrain into a pack doesn't either, since the tiles are the same bytes. What does: editing a
tile, shipping a client an older terrain, and moving or scaling the terrain in the scene.

## Heights, normals and layers
`ackee_terrain::TerrainQuery` answers questions about the ground under a point, given in the
terrain entity's space:

```rust
use ackee_terrain::{TerrainAsset, TerrainQuery};

let asset = TerrainAsset::load(path)?;
let layout = terrain.layout(&asset.manifest);
let query = TerrainQuery::new(layout, &asset);
if let Some(height) = query.height_at(x, z) {
    // The ground is `height` meters above the terrain entity here.
}
let normal = query.normal_at(x, z);
let surface = query
    .layer_at(x, z)
    .map(|layer| asset.manifest.layers[layer].name.as_str()); // "grass", "sand", ...
```

Each cell of the grid is split into two triangles the same way physics splits heightfield
cells, so `height_at` gives the height a raycast would hit, and `normal_at` the normal of the
triangle under the point. A point off the terrain, over a hole, or on a tile that hasn't
loaded has no answer (`None`).

Gameplay modules ask the same questions in world space (scripting API 1.8), from whichever
terrain has ground under the point (the highest, where terrains overlap), for example to pick
footstep sounds:

```rust
fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
    let position = ctx.transform().translation;
    if let Some(layer) = ctx.terrain_layer_at(position.x, position.z) {
        self.footstep = match layer.name.as_str() {
            "sand" => "sounds/step_sand.ogg",
            _ => "sounds/step_grass.ogg",
        };
    }
    let ground = ctx.terrain_height_at(position.x, position.z);
}
```

```cpp
void on_tick(float) override {
    const ackee::Vec3 position = get_transform().translation;
    if (const auto layer = terrain_layer_at(position.x, position.z)) {
        footstep = layer->name == "sand" ? "sounds/step_sand.ogg" : "sounds/step_grass.ogg";
    }
    const std::optional<float> ground = terrain_height_at(position.x, position.z);
}
```

`terrain_height_at` gives the height a physics ray straight down would hit (within a
centimeter), and `terrain_normal_at` the ground's upward normal.

Gameplay code can read the `Terrain` component's `world_size` and `height_scale` by name like
other engine components. They can't be changed at runtime.

## Cooking
`ackee cook` loads every terrain manifest with its tiles. It fails if a tile is missing, a tile
doesn't match its recorded hash, or two neighbouring tiles differ along their shared edge.
Tiles are packed LZ4-compressed, and each pack entry's hash is the one the manifest records.

## Surface state
Weather doesn't reach the terrain by changing it — nothing ever writes tile data, which is what
keeps the [terrain check](#terrain-in-a-networked-game) stable through a storm. It reaches it
through two pieces of data beside the tiles.

[Weather and time of day](weather.md) is the chapter on the state that drives all of this: the
clock, the presets, the wind and what a game says to change them.

**The sky-exposure map** (`<terrain>.expo`, `ACKEXPO`) is baked by `ackee cook` with the light
bake's BVH: for every metre of ground, how much of the sky it can see, and whether water would
stand there.

- One byte of **exposure** and one of **puddle mask** a cell, on a one-metre grid — two metres
  for a terrain over 4 km across, which the header records. A 2 km terrain is 8 MB.
- Exposure is 32 cosine-weighted rays from 0.3 m above the ground, traced against the scene's
  static meshes and a coarse mesh of the terrain itself, so a cliff shades the valley under it.
  The rays are seeded, so two cooks produce the same bytes.
- The puddle mask marks cells that are flat *and* lie below the mean of the ground three cells
  out — a dish rather than a ramp — blurred once so a puddle's edge is not a cell's edge.
- The cook writes the map into the pack **and** beside the manifest, so a loose run and a
  packaged run read the same bytes. The bake is cached by what it depends on (the manifest's
  content hash, the terrain's placement and the scene's meshes), so a second cook is free.
- A terrain with no map is simply out in the open everywhere: nothing fails.

**The surface grid** (`ackee_engine::surface::SurfaceGrid`) is the live state, advanced every
fixed tick after the weather: 256 × 256 cells of 2 m, so 512 m around the active camera,
shifted by whole cells so the overlap keeps what it had and only new ground is seeded from the
weather's own `wetness` and `snow_cover`. Per cell:

| Field | Meaning | How it moves |
| --- | --- | --- |
| `wetness` | 0 to 1 | rises with `exposure × rain`, dries faster when it is warm, windy and not in shade |
| `snow` | depth in metres | gathers with `exposure × snowfall` at or below 0 °C, none above 50° of slope; melts above 0 °C, a full 0.5 m cover gone in two minutes at 5 °C |
| `track` | depression, 0 to 1 | pressed by `stamp_track`, filled back in by 30 s of full snowfall |

**Tracks.** A track is a depression *in snow*, so `stamp_track(position, radius, depth)` scales
what it presses into each cell by the snow lying in that cell and writes nothing at all on bare
ground — the stamping below costs a walk over a dozen cells and no state on a summer map. A stamp
is never narrower than a cell, because a boot print taken at its own width would fall between
cell centres and mark nothing. The `surface tracks` system, straight after `surface state`,
presses them each fixed tick:

- a **character controller** presses while it is `grounded`, at its collider's capsule radius and
  a fixed depth of 0.6 — a kinematic capsule has no mass to work one out from;
- a **dynamic rigid body** presses while it is awake, moving slower than 0.5 m/s up or down, and
  standing within a quarter of a metre of something below it (a short ray down from its origin,
  past its own footprint), at its collider's footprint radius and a depth of
  `clamp(mass / 200, 0.1, 1.0)` — 200 kg presses the full depth and everything lighter presses
  proportionally, never less than a tenth;
- either way the position is the entity's world XZ, and each entity presses once per **half metre
  travelled** (`ackee_engine::surface::TRACK_STRIDE`), so a walk is a line of prints rather than
  one smeared band. Where each entity last pressed is remembered in the `TrackStamps` resource, a
  `BTreeMap` so that the order the stamps reach the grid is the same on every machine.

A game that wants something else to leave a mark — a dragged crate, a landing ship — calls
`SurfaceGrid::stamp_track` itself.

In settled weather it costs next to nothing: the ground under the window is read again, a band of
rows a tick, only after a tile, a map or the water has changed, and a row of cells is stepped only
while something can change it (rain or snow falling, ground drying, snow melting, a puddle
evaporating). What is left runs across the worker threads. The state is the same, bit for bit,
as if every cell had been stepped.

Query it with `wetness_at(x, z)`, `snow_depth_at(x, z)` and `track_at(x, z)` (bilinear; ground
outside the window answers from the weather's globals). `SurfaceGrid::pack` renders the window
into one `Rgba8` image — R wetness, G snow over 0.5 m, B track, A the baked puddle mask — which
is the only thing the GPU sees; nothing is read back. The grid exists only in a scene with
`environment.weather`, and its hash goes into the report as `surface` beside `weather`, so two
runs that surfaced differently fail parity.

**Friction.** A terrain's `friction` is the ground's grip when it is dry. `layer_friction` gives
one per painted layer instead, in the manifest's layer order:

```ron
terrain: Some((
    asset: "terrain/island.terrain.ron",
    friction: 0.7,
    layer_friction: [0.9, 0.45],   // rock grips, sand does not
))
```

A tile takes the friction of whichever layer has the most weight at its centre, scaled down by
the mean wetness of the grid over that tile: soaked ground keeps half its grip. It is applied
to the collider rapier already has (`Physics::set_terrain_tile_friction`) and re-applied only
when it has moved by more than 0.02 — no tile is ever rebuilt and no tile data is read, so
`layer_friction`, the wetness and the weather are all outside the terrain hash by construction.
