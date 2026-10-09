# ADR 0088: Procedural terrain is an authoring step that writes ordinary tiles

- **Status:** Accepted (Phase 51, in part)
- **Date:** 2026-10-09

## Context

Phase 51 asked for generator graphs with erosion and hydrology, a layer stack that can be
changed later, splines, painting by rule, biomes and scattering, heightmap round trips, tools,
runtime queries and a generated sample, without changing the runtime terrain format.

## Decision

### Generation writes the tiles the runtime already streams

`ackee_terragen` is an authoring crate. Whatever a terrain is made of, it ends as `ACKTTILE`
tiles and a manifest, streamed, collided and drawn as before. The manifest gains two optional
fields — `stack` (the layers) and `biomes` (the names of the biome map's indices) — and a
terrain without them is unchanged.

### A tile at a time, with a margin

A graph is evaluated one tile at a time over the tile plus 32 samples on each side, keeping the
tile's own samples. Point nodes (noise, shapes, arithmetic) give the same value at a sample
whatever region holds it; neighbourhood nodes (blur, erosion, flow) see past the tile's edge.
Because the unit of evaluation is always one tile with its margin, a tile evaluated alone is
byte-identical to the same tile evaluated beside its neighbours, and a 16 km terrain needs
memory for one tile per thread. The neighbourhood nodes can still disagree slightly at a shared
edge (erosion seeing different margins), so tiles are stitched afterwards: each takes its −X and
−Z edges from its neighbours.

### Deterministic across platforms

Generation uses `libm` for every transcendental function (`ackee_terragen::math`), so a graph
gives the same bits on Windows, Linux and macOS. Parallel work is per tile or per scatter cell
and collected in order; there are no parallel reductions. This is what lets a sample commit its
graph and the tiles' hashes instead of the tiles: the cook and a loose player build them and
refuse a mismatch.

### The stack is a value; painted deltas are files named by their content

A paint layer lists `(tile, hash)` pairs naming `<name>_layers/<hash>.delta` files. A stroke
writes a new file and changes the list, so the stack value alone says what the terrain is, and
undo is putting the old value back (`Edit::TerrainStack`, beside the tiles' patches). Old delta
files are left behind; the cook does not pack them.

### Scattering is per cell, layers pruned in order

Each cell is scattered from a seed made of its coordinates; points stay half a radius inside the
cell, so neighbouring cells never crowd each other and editing one area never moves anything in
another. Runtime layers are pruned against stored layers but never the reverse, so tiles can be
written without making the runtime layers at all.

### The GPU path is not built

51b asks for a GPU evaluation for interactive previews held to the CPU reference. The CPU
evaluation of a tile takes about 0.15 s in release, so the editor's rebuilds are interactive
for small edits already; the GPU path is left for when a larger terrain needs it.

## Not built in this phase

- 51b's GPU preview path.
- 51g impostors (octahedral impostors baked at cook time and cross-faded with the last LOD).
- 51h's editor panels: the layer stack, the generator and scatter graph editors with a live
  preview, the decal brush preview and the seed field. The editor has the operations
  (`Editor::set_terrain_stack`, `add_terrain_layer`, `collapse_terrain_stack`, sculpting into
  the selected paint layer, scatter props as one group) and MCP reaches them; the panels do not.
- Rendering runtime scatter layers: the game can ask where they grow (`terrain_scatter_near`),
  but the renderer does not yet draw them as it draws grass.
- Prop placement by the cook: props come out of a scatter as a list (CLI `--props`, MCP
  `place_props`), placed in the scene by the editor.
