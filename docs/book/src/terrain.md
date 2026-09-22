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

Tools write the tiles and their hashes. The layer settings (see [Layers](#layers)) can be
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

All textures of one kind (every layer's albedo, say) are drawn at one size. Give them the same
size, or sizes that are powers of two apart (a 2048² texture next to 1024² ones is drawn from
its 1024² mip level). `ackee cook` refuses other sizes, and compresses the textures like
material textures.

Two settings apply to the whole terrain:

- `height_blend` (0.2): where layers are painted over each other, the one with the higher
  height map shows first, and a layer more than this far below the top one disappears. Lower
  values give sharper, more detailed transitions; 1 blends almost evenly.
- `macro_variation` (0.25): large-scale brightness noise that hides texture repetition in the
  distance. 0 turns it off.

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
- Both render tiers draw it the same way: heights are read in the vertex shader with
  `textureLoad`, which the Downlevel tier supports.

The GPU holds up to 64 tiles of a terrain at once; streaming decides which (see below).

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
  world's one wind, which the weather drives; `strength` is what this layer scales it by, so
  a birch bends where a fir barely moves. The metres are quoted at ten metres a second with
  no gust — the wind a scene with no weather in it has — and a harder wind or a gust bends
  the layer further.
- `shadows`: whether the layer casts shadows (costly for dense grass; good for trees).
- `collider`: an upright capsule (`radius`, `height`) per painted instance, scaled with it.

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
  limited to the 64 tiles the GPU holds.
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
