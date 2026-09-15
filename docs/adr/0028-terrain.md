# ADR 0028: Terrain

- **Status:** Accepted
- **Date:** 2026-09-15

## Context
Phase 12 adds open-world ground: a 2 × 2 km island in the sample, with a walking character,
physics, streaming, painted layers and foliage. The terrain has to render on both render tiers
(ADR 0015), including Downlevel, which has no compute and cannot sample textures in the vertex
stage. It has to collide exactly where it renders, and gameplay has to ask for the height and
surface under a point from C++, Rust and graphs.

The options for the data were:
1. **One heightmap per terrain.** It is simple, but a 2 km island at one-meter cells is an
   8193² image that has to load and upload whole, and every edit rewrites all of it.
2. **Meshes cooked per chunk.** They render quickly, but sculpting would re-cook meshes,
   collisions would need triangle meshes, and level of detail would need separate meshes.
3. **Fixed-size heightmap tiles** that stream on their own and are drawn with one shared grid
   mesh displaced in the vertex shader.

The options for level of detail were geomipmapping (stitching strips between levels),
geometry clipmaps (a stack of rings around the camera, hard to cull and to shadow), and CDLOD
(a quadtree of instanced grid patches that morph toward the next level near their edges).

## Decision
Terrains are tiles of 257 × 257 height samples, described by a manifest that records each
tile's content hash, and they are drawn with CDLOD.

### Data (Phase 12a, `crates/ackee_terrain`)
- **Manifest** `*.terrain.ron`, format version 1:
  - the tile grid (`tiles: (x, z)`, up to 64 along each side);
  - up to eight splat layers by name;
  - `hashes`: every tile's 64-bit FNV-1a content hash (`ackee_vfs::content_hash`, the hash
    packs store for their entries), row by row, as 16 hexadecimal digits.
- The manifest is written in a canonical layout, so saving twice gives the same bytes, and its
  own hash (`TerrainManifest::content_hash`) identifies the whole terrain. Networking compares
  that hash when a client connects.
- **Tiles** sit beside the manifest: `island.terrain.ron` keeps tile `(x, z)` in
  `island_tiles/<x>_<z>.tile`. Nothing lists the files, so a manifest cannot point outside its
  directory.
- **Tile file** `ACKTTILE` version 1, 1.47 MB before LZ4:
  - 257 × 257 little-endian `u16` heights;
  - two RGBA8 splat maps of 257 × 257 texels (layers 0–3 and 4–7);
  - a hole mask with one bit per cell (256 × 256);
  - a foliage density map with one byte per cell.
- Heights and splat weights sit on vertices, so neighbouring tiles repeat their shared edge.
  Holes and density belong to cells. Cooking refuses mismatched edges.
- **Loading checks the hashes.** A tile whose bytes don't match the manifest fails to load
  ("save the terrain again"). This catches a tile copied from another terrain, or an edit that
  saved the tile but not the manifest. Tools save through `TerrainAsset::save`, which writes
  only the tiles whose hashes changed and then the manifest.
- **Placement.** The `Terrain { asset, world_size, height_scale }` component centers the grid
  on its entity:
  - `world_size` meters along X, with square tiles, so the size along Z follows from the grid;
  - heights from 0 to `height_scale` meters above the entity;
  - only the entity's translation applies. Rotated terrains would complicate every query, the
    quadtree and the heightfields, for no use in the sample.
- **Queries.** Each cell is split into two triangles along the diagonal from its (−X, +Z)
  corner to its (+X, −Z) corner, which is how rapier (parry) triangulates heightfield cells by
  default.
  - `TerrainQuery::height_at` interpolates within that triangle, and `normal_at` returns the
    triangle's normal, so both agree with physics raycasts.
  - Bilinear interpolation would differ from the collider by up to half a cell's height
    change.
  - Layer weights are blended bilinearly, as the renderer samples the splat maps.
  - A query over a hole, off the terrain, or on a tile that isn't loaded answers `None`.
  - Queries read tiles through the `TileSource` trait, so a whole `TerrainAsset` (tools, tests)
    and a streamer's loaded tiles answer the same way.
- **Precision.** 16-bit heights give `height_scale / 65535` steps: 3 mm for a 200 m range. The
  sampling code works in `f64`, so positions 2 km from the origin still land in the right
  cell.
- **Cooking.** A manifest is cooked by loading it with every tile (which checks the hashes)
  and checking the seams. Tiles are checked and stored LZ4-compressed. The pack entry of each
  tile carries the same hash as the manifest records.

### Rendering (Phase 12b, `ackee_terrain::lod` and `ackee_render::terrain`)
- **Quadtree.** Each tile is a quadtree of four levels: nodes of 32, 64, 128 and 256 cells,
  all drawn with the same 32 × 32 grid mesh.
  - Level 0 reaches `detail` level-0 nodes from the camera (at least 2; the game uses 3), and
    each coarser level reaches twice as far. The root reaches everywhere.
  - Selection walks each tile from its root and splits a node while the camera is within the
    next finer level's range. Children outside that range are still drawn at their own size,
    fully morphed, so a split node never leaves a gap.
  - With ranges doubling and `detail` ≥ 2, neighbouring nodes differ by at most one level.
  - Node boxes use per-node height ranges (`TileBounds`) for view-frustum culling.
- **Geomorphing.** Between 70 % and 98 % of a level's range (beyond the finer level's), the
  vertex shader slides every odd vertex onto its even neighbour, so a node reaches the next
  coarser grid before a coarser node takes over.
  - A vertex that has finished morphing goes on morphing with the next coarser level, measuring
    the distance from the sample it landed on. A coarser node's vertex at that sample does the
    same, so where nodes of two levels meet, both place the shared edge's vertices identically.
  - Morphing only by the node's own level left single-pixel cracks in the crack test: a coarser
    neighbour's edge vertices could already be morphing while the finer node's matching
    vertices had not moved.
- **Downlevel-safe GPU data.** Each terrain keeps texture arrays with one slot per uploaded
  tile: `R16Uint` heights, `R8Uint` holes and two `Rgba8Unorm` splat maps. There are at most 64
  slots.
  - The vertex shader reads heights with `textureLoad` and filters them by hand, so it never
    samples a texture in the vertex stage.
  - Per-node data (tile, first cell, level, slot, skirt sides, morph ranges for three levels) is
    a 56-byte instanced vertex buffer, not a storage buffer. GL has no first-instance offset, so
    each draw binds its slice of the buffer.
- **Surface.** Grid cells split along the physics diagonal. Normals come per pixel from the
  finest samples, whatever level is drawn.
  - Until layers get textures (12c), each manifest layer has an `albedo` and `roughness`.
    Pixels blend them by the splat weights and are lit like materials: shadows, local lights,
    probes and the environment.
  - Holes are discarded per pixel in every pass.
- **Skirts** hang below node edges only where a node meets another tile, one grid step of the
  node deep (the cell size × 2^level), to hide gaps while neighbouring tiles stream at
  different times. The terrain's outer
  edge has none. Terrain draws without back-face culling so skirts show from either side.
- **Passes.** Terrain draws in the forward pass before meshes, into the depth and motion
  pre-pass when ambient occlusion or TAA is on, and into every shadow cascade. Cascades select
  nodes from the camera with half the detail (`SHADOW_DETAIL_SCALE`).
- **Game integration.** Until streaming (12e), the game plugin loads a scene's terrain when it
  spawns, uploads the tiles nearest its center until the slots run out, and frees the GPU
  terrain when the entity despawns.

### Later milestones
This record gets an addendum as each part lands:
- **Materials:** height-blended splat layers from texture arrays, triplanar on steep slopes.
  Downlevel uses four layers.
- **Physics:** one rapier heightfield per tile near each streaming source, with removed cells
  for holes.
- **Streaming:** priority rings, asynchronous VFS reads, at most two GPU uploads per frame,
  and least-recently-used eviction.
- **Foliage:** procedural grass seeded per cell from the density map; painted trees stored per
  tile.
- **ABI 1.8:** `terrain_height_at`, `terrain_normal_at` and `terrain_layer_at`.
- **Editor tools:** undo patches per tile rectangle.

## Consequences
- The 257-sample tile size is fixed by the format version. Other sizes would need a new version,
  and every tool, the renderer and physics would have to handle them.
- A terrain always has every tile of its grid. Islands that aren't rectangular are water or
  holes at the edges, not missing tiles.
- Editing one vertex on a tile edge changes two tiles, or four at a corner, and the tools must
  write all of them.
- The manifest changes whenever any tile does, so merging terrain edits from two branches
  conflicts in the manifest as well as the tiles.
