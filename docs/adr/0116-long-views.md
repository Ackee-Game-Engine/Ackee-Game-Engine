# ADR 0116: Long views — a streaming grid, HLOD, data layers and painted foliage

- **Status:** Accepted (Phase 77)
- **Date:** 2026-10-27
- **Numbering:** 0107–0115 belong to the Phase 68g agents built beside this one.

## Context

Phase 43 streams sub-levels through volumes placed by hand, Phase 51g bakes octahedral
impostors for scatter layers and props, Phase 55 keeps far coordinates precise and Phase 57f
bakes impostors as a tool job held to a CPU reference. What a 4 × 4 km world needs on top of
that was missing: no grid that cuts a world into cells by itself, nothing drawn for the parts
of the world that are not loaded, no switchable content (night props, quest states), no view
of a world as a whole in the editor, and foliage could only be painted on terrain.

## Decision

### One section describes the world; entities opt in

A scene's `world_partition` section (on one entity) holds the grid — the cell size and, per
grid layer, the range its cells are kept in the world within, plus a prefetch margin — and
the HLOD settings, the data layers and the world editor's bookmarks. A top-level entity
streams when it names a `grid_layer`; anything else stays in the persistent scene. An
entity's `data_layer` names the layer it belongs to. Opting in keeps every existing scene
exactly as it was, and lets a designer keep gameplay-critical entities persistent.

### Cells are scenes, partitioned as a pure function

`ackee_scene::far_field::partition` cuts a scene into its persistent part and one scene a
cell, in key order, and hashes what it partitioned. The cook writes the cells, their HLOD and
an index (`<scene>.cells/`) into the pack, and the editor's World panel (or `world.build`)
writes the same files beside the scene. A run uses the files when the index's hash is the
scene's, and otherwise partitions in memory as the scene loads, so a scene edited since its
partition was built still plays. Cells join the world as Phase 43's added scenes, each in a
namespace the grid hands out by its own count (from the top of the range down, away from
gameplay's own added scenes), so ids, saves and networked play work as they do for
sub-levels.

### No frame waits for the disk; the clock does

A cell within its range plus the prefetch is read and parsed on the I/O workers and its
models preloaded. A cell within its range is *due*. Due cells join the world together, in key
order, in the frame the last of them has loaded. While a due cell is still loading, the grid
**holds the game's clock** (`Time::set_held`, separate from the game's own pause): the frame
is drawn and its input read, its game delta is zero and the fixed step runs no steps, and the
plan the hold began with is the one it finishes, so nothing that moved meanwhile changes what
the next tick sees. A slow disk therefore costs held frames, never a different tick: the
`world_grid` test walks 4 km over a fast and a 120 ms-a-read disk and compares every tick to
the byte, and no frame took longer than a read. `hold_clock: false` gives up the guarantee for
a game that would rather keep moving; a networked session never holds (the clock is the
session's), and its clients take the server's cells with its scene list.

Rejected: waiting for the read at the add (Phase 43's rule — a frame waits on the disk);
spawning a late cell whenever it arrives (a slow disk changes the game).

### HLOD is generated at cook, drawn by distance, crossed by a dither

For each cell of the HLOD layer the build merges every mesh that is not a prop with an
impostor, by material colour, simplifies each group (`ackee_geometry::simplify`) to its share
of the cell's triangle budget and joins them into one primitive whose UVs point into a baked
swatch texture — one swatch a material, its base colour times its texture's mean. Props with an
`impostor` section become the HLOD's impostor layer: the prop's own model with its impostor
drawn from the first metre, baked through Phase 57f's job where the world asks
(`ImpostorBaking`), which is 77a's "used by HLOD". At run time a cell whose content is not in
the world draws its HLOD scene (read on the I/O workers, never held for, never saved, never
sent to clients). When the content arrives, over the HLOD's `fade` metres inside the layer's
range the two cross with the appearance override's ordered dither in sixteen steps:
content `n/16` with offset 0, HLOD `(16-n)/16` with offset `(16-n) mod 16`, which keep exactly
complementary cells of the 4×4 pattern (checked in `world_grid`'s unit test against the
shader's test). No render pass changed.

Rejected for now: per-cell UV unwrapping and baking of the source textures onto the proxy
(the far view is a few hundred pixels; a swatch is what each surface averages to there) and
merging impostor layers into one atlas.

### Data layers withhold, not hide

An entity of a layer that is off is not in the world at all — held back as its description
when a scene, sub-level or cell spawns, brought back with its ids when the layer is switched
on, and taken away again (keeping its transform) when it is switched off. The switch is
written into the scene's section, and held-back entities are part of a save. Only a server
switches in networked play: it sends the set with the tick it switched on (wire kind 24,
`DATA_LAYERS`, sent on change and to joining clients; no protocol bump, since no existing
message changed), and a client switches on the frame its world reaches that tick. The
loopback test checks each client frame against the server's state at the tick the client is
at.

### Foliage instances are rows, not entities

A `painted_foliage` section names a `*.painted.ron` file: foliage types (each a
`*.foliage.ron` layer for meshes, LODs, impostor, wind and cull distance, with density,
spacing, slope, height, scale and lean rules) and instances in world space. A game draws them
through the terrain's foliage renderer in 64 m patches; nothing is spawned. The brush places
by a lattice fixed in the world and seeded per cell (as the terrain's tree brush and
Phase 78d's scatter do), dropping each candidate onto whatever surface is below it, so the same
spot painted twice adds nothing; a stroke is one undo step (`Edit::File`). A
`foliage_volume` fills a box the same way with its own seed and replaces only what it placed.

## Consequences

- Scene files gained five optional sections; nothing that existed changes.
- The physics hash and every parity report are unchanged: no sample's scene streams, and the
  new message is sent only by a scene with data layers.
- `ImpostorBatch`'s layer group was out of step with the foliage layer layout since
  Phase 53d (one binding and 64 bytes against two and 80); fixed here, which mends three
  `render_extras` tests that failed on the integration branch.
- Open: the 6 GB-card run of the 4 × 4 km sample; the Veilwood (Fogbound's, in its own
  repository) measured with HLOD; more than `MAX_SENT_SCENES` (64) cells in networked play;
  the ABI 1.51 calls listed under "far field (p77)" *(added 2026-11-07, [ADR 0125](0125-abi-1-51.md):
  `data_layer_set`, switched at the end of the frame, `data_layer_get`, `grid_cell_state`,
  `grid_ready_at` and `grid_hold_clock`)*.
