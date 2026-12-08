# ADR 0028: Terrain

- **Status:** Accepted (extended by [ADR 0088](0088-procedural-terrain.md): procedural terrain; Phase 55 added sparse grids and larger stored tiles ([ADR 0092](0092-a-floating-origin.md) covers the larger tiles), with 128 GPU tile slots; Phase 36 the graph nodes for the height, normal and layer queries)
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
- **Tile file** `ACKTTILE` version 1, 0.73 MB before LZ4 (`tile::ENCODED_SIZE`):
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
  - Pixels are lit like materials: shadows, local lights, probes and the environment. (12c
    replaced the flat per-layer colours with textured layers; see Materials.)
  - Holes are discarded per pixel in every pass.
- **Skirts** hang below node edges only where a node meets another tile, one grid step of the
  node deep (the cell size × 2^level), to hide gaps while neighbouring tiles stream at
  different times. The terrain's outer
  edge has none. Terrain draws without back-face culling so skirts show from either side.
- **Passes.** Terrain draws in the forward pass before meshes, into the depth and motion
  pre-pass when ambient occlusion or TAA is on, and into every shadow cascade. Cascades select
  nodes from the camera with half the detail (`SHADOW_DETAIL_SCALE`).
- **Game integration.** The game plugin creates the GPU terrain when a scene terrain spawns and
  frees it when the entity despawns; streaming (12e) uploads and removes the tiles.

### Materials (Phase 12c, `ackee_terrain::material` and the terrain shader)
- **Layer fields.** Each manifest layer has an `albedo` multiplier (white by default),
  `roughness` and `normal_scale` multipliers, a `size` in meters per texture repeat (4 m by
  default) and three optional textures named relative to the asset directory, like material
  textures:
  - `albedo_texture`: sRGB colour, with the height layers blend by in alpha;
  - `normal_texture`: tangent-space X and Y, green up the image as in glTF (BC5-friendly);
  - `orm_texture`: occlusion, roughness and metallic in red, green and blue, as a packed glTF
    map.
  The manifest adds `height_blend` (0.2) and `macro_variation` (0.25). Defaults are not written,
  so 12a and 12b manifests read and save unchanged. Untextured layers draw with a plain texel:
  white albedo at full height, a flat normal, no occlusion, full roughness, no metal.
- **Texture arrays.** Each kind of layer texture is one `D2Array` per terrain with a layer per
  splat layer (at least two, since GL can't bind a one-layer array).
  - The array size is the size the most textures of that kind reach by halving (ties go to the
    larger). Larger textures join with their smaller mip levels. Any other size is left out
    and reported (`TerrainTextureMisfit`); cooking refuses it.
  - When the GPU supports BC and every texture of the kind is cooked in its compressed encoding
    (BC7 albedo and ORM, BC5 normals), the array stays compressed; plain layers repeat one
    encoded block. Otherwise everything is decoded to RGBA8 on the CPU.
  - Mip levels are the cooked ones, or the CPU box-filtered chain for images, as for materials.
  - A repeating, trilinear, anisotropic sampler is added to the terrain bind group, which keeps
    the Downlevel fragment stage at 14 of 16 textures and 4 samplers.
- **Height blending.** Weights come from the splat maps, then each layer's weight plus its
  albedo alpha is compared with the highest: layers more than `height_blend` below it drop out.
  Painted gradients turn into height-shaped transitions (stones show through sand first).
- **Triplanar mapping.** Every pixel projects along X, Y and Z with weights from the fourth
  power of the per-pixel normal; projections under 5 % are skipped. Flat ground samples only the
  top projection, so the cost appears on slopes. Tangent frames are right-handed around each
  axis, so side textures aren't mirrored. Normal maps are applied as offsets along each
  projection's tangent and bitangent (a UDN blend) around the geometric normal.
  - Sampling uses `textureSampleGrad` with the world position's derivatives taken before the
    hole discard, so the branches that skip layers and projections stay valid WGSL.
- **Tiers.** Full blends all eight layers. Downlevel reads only the first splat map (layers 0–3)
  and fades the side projections out between 75 % and 100 % of the level-0 range, so triplanar
  mapping is limited to the nearest level of detail.
- **Macro variation** multiplies albedo by two octaves of value noise (47 m and 173 m) hashed in
  integer arithmetic, so every GPU draws the same pattern.
- **Engine and cooking.** The game plugin loads layer textures when the terrain spawns (a missing
  or ill-sized texture is logged and drawn plain). Cooking treats them as material textures
  (albedo as colour, normals as normal maps, ORM as data), checks that they exist, and checks
  their sizes.

### Physics (Phase 12d, `ackee_physics::terrain` and `ackee_engine::terrain_physics`)
- **One fixed height field per tile.** `Physics::insert_terrain_tile` builds a rapier
  `HeightField` from a tile's 257 × 257 samples (stored column by column, rows along Z),
  scaled to the tile size and `height_scale` and centered on the tile, with
  `FIX_INTERNAL_EDGES` so bodies don't catch on triangle edges. Cells under holes get
  `CELL_REMOVED`.
  - The collider has no rigid body and is owned by the terrain entity: ray hits and contact
    events report it. `remove_terrain_tile`, `remove_terrain` and `terrain_tiles` manage them.
  - Tiles are part of snapshots, so rolling back client prediction restores the tiles that
    existed at the snapshot. They are removed when the terrain entity despawns or physics is
    cleared, and regrouped when the collision layers change.
  - The physics API takes plain slices, not `ackee_terrain` types, so the physics crate doesn't
    depend on terrain.
- **Collision matches queries.** rapier's default cell split is the diagonal `TerrainQuery`
  already uses. A test casts 10,000 rays straight down across tile boundaries and holes and
  checks the hit height within 1 cm and the normal of `height_at` and `normal_at`.
- **Streaming sources.** Before each physics step, the `terrain colliders` fixed-update system
  gives tiles within reach of a source colliders and removes those no source reaches within a
  16 m hysteresis. Sources are:
  - entities with a `StreamingSource { collider_radius }` component (scene field
    `streaming_source`);
  - cameras and character controllers, reaching 64 m (`DEFAULT_COLLIDER_RADIUS`);
  - dynamic rigid bodies, reaching 4 m, so bodies away from players keep ground under them.
  Only the tiles under each source's reach are examined, so many bodies stay cheap.
- **Tile data.** Colliders are built from the tiles the terrain's streamer has loaded (12e); a
  tile that is evicted loses its collider.
- **Scene fields.** `terrain` gains `layer` and `friction`, applied to every tile.
- Rejected: one height field for the whole terrain (a 2 km island would be 2049² samples
  rebuilt whenever any tile streams) and trimeshes (larger, slower, and holes would need
  re-triangulation).

### Streaming (Phase 12e, `ackee_terrain::streaming` and `ackee_engine::terrain_streaming`)
- **`TerrainStreamer`** holds a terrain's manifest and the loaded tiles (shared `Arc<TileData>`).
  Each `update` takes requests in the terrain's space, each with a *reach* (tiles within it load
  in the background) and a *required* distance (tiles within it load before `update` returns):
  1. finished reads are taken in;
  2. missing required tiles load at once, on the calling thread, nearest first;
  3. background reads start for the tiles in reach, nearest a request first (rings), at most
     `max_pending_reads` (4) at a time. Each read runs on the VFS worker pool, reads the tile
     through the VFS (loose files or packs) and checks it against the manifest's hash there;
  4. tiles out of reach are evicted, least recently needed first, while more than the
     `tile_budget` are loaded.
  - Tiles in reach are never evicted. A read beyond the budget starts only when a tile out of
    reach could make room, so the budget holds once reads finish (the reach should fit it).
  - A tile that fails to load is logged once and not retried.
  - `TerrainStreamer` is a `TileSource`, so queries answer from the streamed tiles.
- **Requests in a game.** A `terrain streaming` pre-update system (after `physics frame`) builds
  the requests from the same sources as colliders:
  - every source requires its collider reach plus the 16 m hysteresis, so the fixed steps that
    follow always find the tiles their colliders need; this is how "the character never lacks
    ground" holds even when reads fall behind;
  - cameras also reach the terrain's `load_radius` (500 m by default), so visible terrain
    streams in ahead of them;
  - headless worlds have no cameras, so servers stream only what physics needs.
  The editor streams around its scene camera, which isn't an entity
  (`stream_terrain_with_views`).
- **GPU uploads.** After updating, at most two loaded tiles that the GPU lacks are uploaded per
  frame (`MAX_TILE_UPLOADS_PER_FRAME`), nearest a view first, and evicted tiles are removed. The
  budget is clamped to the GPU's 64 tile slots, so every loaded tile can be drawn.
- **Scene fields.** `terrain` gains `load_radius` and `tile_budget` (36, about 26 MB of tiles).
- Rejected: streaming by distance rings without a budget (memory would follow the view
  distance) and loading colliders' tiles asynchronously (a character could fall through the
  ground while a read waits behind others).

### Foliage (Phase 12f, `ackee_terrain::foliage`, `ackee_render::foliage`, `ackee_engine::terrain_foliage`)
- **`*.foliage.ron` layers**, format version 1: up to four levels of detail (a glTF file's first
  primitive and its material, each drawn up to a distance), `density` (grass instances per m²
  where the density map is full), `scale` range, `random_yaw`, `max_tilt`, `align_to_ground`,
  `slope` and `height` rules, `cull_distance`, `wind` (`strength` in meters of sway per meter of
  height, `frequency`), `shadows` and an optional capsule `collider`.
- **The manifest names foliage**: `grass: [(foliage, layer: Option<splat layer>)]` and
  `trees: [foliage files]` (at most 256, indexed by the trees' layer byte). Both are written only
  when not empty, so earlier manifests keep their text.
- **Grass isn't stored.** `scatter_grass` grows a 16 × 16-cell patch from the tile's density map
  (times the splat layer's weight when the grass names one): each cell's expected count is
  `density × cell area × density byte / 255`, its whole part plus one more by chance, at most 64.
  Positions, yaw, scale and lean come from SplitMix64 seeded by the tile, the cell and the grass
  layer's index, so every machine, both tiers and every run grow the same blades. Heights and
  normals come from `TerrainQuery` on the tile, so blades stand exactly on the collision surface;
  holes and the slope and height rules reject instances without shifting the next one's numbers.
- **Painted trees are stored per tile.** The tile format gains version 2: after the density map,
  a `u32` count and 20 bytes per tree (column and row in cells, yaw, scale, tree layer). A tile
  without trees is still written as version 1, so existing tiles keep their bytes and hashes;
  version 1 and 2 both load. `place_trees` stands a tile's trees on its ground.
- **Tree colliders.** For tree layers with a `collider`, each tile's trees become one fixed
  compound collider of upright capsules (scaled with each tree), added with the tile's height
  field (`Physics::insert_terrain_trees`) and removed with it; it is in snapshots and reports
  the terrain entity.
- **Rendering.** A `GpuFoliage` holds the layers and their instances in patches (world space,
  32 bytes each: base and scale, rotation quaternion). Each frame:
  - patches beyond a layer's cull distance or outside the view are skipped on both tiers;
  - on the Full tier, a compute pass (`foliage_cull.wgsl`) tests every candidate against the
    frustum planes (a sphere from the meshes' bounds, grown by the wind's sway) and the cull
    distance, picks its level of detail, appends it to that level's block of a shared buffer and
    counts it in the level's indirect draw (an atomic instance count). Each level draws with
    `draw_indexed_indirect` over its block bound as the instance vertex buffer, so no
    first-instance support is needed;
  - on the Downlevel tier the same test runs on the CPU, and the blocks draw with ordinary
    instanced draws;
  - layers with shadows are selected on the CPU for each cascade.
  The compute pass is submitted before the frame's passes. Culling swaps between the tiers when
  the tier changes.
- **Shading.** Foliage uses the mesh forward shader's surface shading (split into
  `common/forward_shading.wgsl`, unchanged) with its material: lit or masked, single or double
  sided. Wind sways vertices above the base along one direction, phased by position; the motion
  pre-pass uses last frame's time, so TAA and motion vectors follow the sway.
- **In a game.** A scene terrain loads its foliage layers and their meshes and materials when it
  spawns. Every frame after streaming, grass patches of loaded tiles within a layer's cull
  distance of a camera (or the editor camera) are generated and uploaded, nearest first and at
  most eight a frame; patches past the cull distance plus 16 m, or on evicted tiles, are dropped.
  Tree layers upload a tile's trees the same way.
- **Cooking** parses foliage files and checks their meshes exist; manifests' foliage files must
  exist.
- Rejected: storing grass instances (megabytes per tile, and edits would rewrite them), and GPU
  scattering of grass (it would need the height and density textures on both tiers and
  couldn't give collisions or gameplay the same instances).

### Gameplay queries (Phase 12g, scripting API 1.8)
- `AckeeApi` appends `terrain_height_at(host, x, z, out) -> bool`,
  `terrain_normal_at(host, x, z, out) -> bool` and
  `terrain_layer_at(host, x, z, out_name, capacity, out_name_length) -> i32` (the layer index
  or -1, with the name copied into the caller's buffer as `entity_name` does). Positions are
  world X and Z; the SDKs return optionals and a `TerrainLayer { index, name }` (a 64-byte
  buffer first, a second call for longer names).
- The host (`api_terrain.rs`) reads every entity with a `Terrain` and a `TerrainStream`; the
  stream component moved from the engine into `ackee_terrain` so the script host, which the
  engine depends on, can see it. Each terrain answers from its loaded tiles through
  `TerrainQuery` at its entity's world translation, and where several have ground the highest
  answers. `terrain_sample` is public, so engine tests check the functions against physics.
- Queries answer nothing where the colliders have nothing: off the terrain, over holes, or on
  tiles not loaded. Streaming loads every tile within a source's collider reach, so the ground
  a character stands on always answers.
- Graphs get no terrain nodes yet: their values can't say "nothing".

### Editor tools (Phase 12h, `ackee_editor_core::terrain` and the editor's Terrain panel)
- The editor keeps a `TerrainDocument` per manifest it edits: the manifest and the tiles it
  has loaded (on demand, hash-checked), changed in memory. Saving the scene writes the edited
  tiles whose content hash differs from the manifest's, then the manifest file as it is on
  disk with the new hashes. A reopened editor that saves again writes nothing. Opening another
  scene discards unsaved terrain edits with the scene's.
- Brushes (`Brush { tool, radius, strength, hardness, spacing, noise_size, seed }`) work on the
  whole terrain's vertex grid, so a vertex on a tile edge changes in both (or all four) tiles.
  Raise, lower and noise move up to 1 m per dab at full strength (`RAISE_METERS`, scaled by the
  dab's `amount`, which the UI makes frame-time based); smooth and flatten blend toward the
  neighbours' average or the stroke's start height; a ramp is recomputed from the heights before
  the stroke on every dab, so it follows the pointer without accumulating. Painting renormalizes
  splat weights to 255, holes change cells whose center is at half weight or more, grass adds or
  removes density, and trees come from a jittered lattice `spacing` apart, seeded by the brush,
  kept only where a hash is below the brush weight and no tree stands within half the spacing,
  so painting a place again adds nothing. Value noise and tree hashes use SplitMix64.
- A stroke snapshots each tile before its first change and tracks the rectangle it changed.
  When the stroke ends (pointer released, undo, save or play), it records one undo step: an
  `Edit::TerrainPatch { terrain, tile, rect, before, after }` per changed tile (a `Batch` for
  several), each side the rectangle's heights, splat weights, holes and density (and the tile's
  whole tree list when the stroke changed trees) compressed with zstd. Patches go on the scene's
  history, so terrain and entity edits undo in order.
- Dabs write only their rectangle to the GPU (`Renderer::update_terrain_tile_region`). When a
  stroke ends, or a patch is undone or redone, every streamed copy of the terrain gets the tiles
  as `TerrainStreamer` overrides (loaded from memory, even after eviction), their colliders are
  dropped to rebuild, and their foliage patches regrow (`terrain_foliage::regrow_tiles`).
  Worlds spawned later (play mode, a respawned entity) get the overrides too.
- Heightmaps are the whole grid (`tiles × 256 + 1` samples each way, rows from the −Z edge):
  16-bit grayscale PNG, or little-endian 16-bit RAW (`.raw`, `.r16`). Imports must match the
  size and are one undo step. `create_terrain` writes a flat terrain with one layer to
  `terrain/<name>.terrain.ron` and adds an entity; undo removes the entity, not the files.
- The scene view's brush outline follows the ground (two rings of line segments); a projected
  decal on the terrain itself would need a render pass the editor doesn't have yet.

### Networking (Phase 12i, `ackee_engine::terrain_streaming::terrain_hash`)
- Terrain is not replicated: each machine walks on the tiles it loaded. Ground the two
  disagree about puts players through it or above it, and no snapshot corrects that, so the
  terrain is part of the connect check ([ADR 0020](0020-networking-model.md)). The *hello*
  carries a terrain hash beside the schema hash (the protocol version is 4), and a server
  refuses a client whose hash differs with `Refusal::Terrain { server, client }`, which names
  both so a log or a launcher can show them.
- `terrain_hash(world)` folds, in sorted order so entity order cannot change it, one hash per
  `Terrain` entity over that terrain's manifest content hash (the grid, the layers and every
  tile's heights, splat, holes, density and trees) and the level's `world_size`,
  `height_scale`, `layer` and `friction`. A terrain whose manifest did not load contributes
  its fields alone; a world without terrain hashes to 0, which is what `NetServer::new` and
  `NetClient::new` start from, so games without terrain are unaffected.
- Left out: the asset path, which is absolute and differs between installs of the same game,
  and `load_radius` and `tile_budget`, which only say how much a machine keeps in memory. So
  the same terrain installed elsewhere, or streamed with a smaller budget, still connects.
- The hash is taken when the session starts, which is after the level has loaded. Terrain
  edited while a session runs (the editor's brushes) is not re-checked: play-in-editor is
  one machine, and a dedicated server does not edit its ground.

## Consequences
- The 257-sample tile size is fixed by the format version. Other sizes would need a new version,
  and every tool, the renderer and physics would have to handle them.
- A terrain always has every tile of its grid. Islands that aren't rectangular are water or
  holes at the edges, not missing tiles.
- Editing one vertex on a tile edge changes two tiles, or four at a corner, and the tools must
  write all of them.
- The manifest changes whenever any tile does, so merging terrain edits from two branches
  conflicts in the manifest as well as the tiles.
