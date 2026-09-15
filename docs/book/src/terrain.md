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
    )),
)
```

- `asset`: the terrain's manifest, relative to the asset directory.
- `world_size`: the size along X in meters. Tiles are square, so the size along Z follows from
  the tile grid (an 8 × 8 terrain 2000 m wide is 2000 m deep, with 250 m tiles).
- `height_scale`: the height in meters of the highest possible sample. Heights run from the
  entity's position up to `height_scale` above it.

Only the entity's position applies: terrains are not rotated or scaled.

> Collisions, streaming, textured layers, foliage and the editor's terrain tools are being
> added through Phase 12 (see the roadmap). So far, a terrain's data loads, cooks and renders,
> and the component is available to gameplay code.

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
        (name: "grass", albedo: (0.18, 0.32, 0.08)),
        (name: "sand", albedo: (0.62, 0.55, 0.38), roughness: 0.8),
        (name: "rock"),
    ],
    hashes: [
        "5f0c3a9e81d2b467",
        ...
    ],
)
```

Tools write these files; you don't edit them by hand. Each tile holds:

- **Heights:** 257 × 257 16-bit samples. The last row and column repeat the neighbouring
  tile's first, so tiles meet without gaps. One sample step is `height_scale / 65535`, which
  is 3 mm for a 200 m range.
- **Splat weights:** eight layer weights at each sample, stored as two RGBA8 maps. Unpainted
  ground counts as the first layer.
- **Holes:** one bit per cell (256 × 256 cells). A hole has no ground to stand on, render or
  hit: use holes for cave entrances.
- **Foliage density:** one byte per cell, read by grass and other foliage.

Until layers get textures, each layer has a linear RGB `albedo` (grey by default) and a
`roughness` (0.9 by default); the renderer blends them by the painted weights.

The hashes tie the files together. If a tile doesn't match the hash its manifest records, the
terrain refuses to load with "save the terrain again". Saving through the engine's terrain
API writes only the tiles that changed, then the manifest.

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

The GPU holds up to 64 tiles of a terrain at once. Until streaming arrives, a larger terrain
draws the 64 tiles nearest its center and logs a warning.

Renderer code can draw terrains without scenes: `Renderer::create_terrain` makes a GPU
terrain, `upload_terrain_tile` and `remove_terrain_tile` add and remove tiles, and a
`TerrainRenderer` component on an entity draws it at the entity's translation.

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
loaded has no answer (`None`). C++ and Rust gameplay code will get the same queries in
scripting API 1.8.

Gameplay code can read the `Terrain` component's `world_size` and `height_scale` by name like
other engine components. They can't be changed at runtime.

## Cooking
`ackee cook` loads every terrain manifest with its tiles. It fails if a tile is missing, a tile
doesn't match its recorded hash, or two neighbouring tiles differ along their shared edge.
Tiles are packed LZ4-compressed, and each pack entry's hash is the one the manifest records.
