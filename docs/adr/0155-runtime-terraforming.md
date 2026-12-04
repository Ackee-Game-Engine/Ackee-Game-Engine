# ADR 0155: Runtime terraforming

- **Status:** Accepted
- **Date:** 2026-12-03
- **Builds on:** [ADR 0028](0028-terrain.md) (tiled, streamed terrain),
  [ADR 0088](0088-procedural-terrain.md) (generated terrain, an authoring step),
  [ADR 0154](0154-runtime-meshes.md) (runtime meshes, ABI 1.54)

## Context

A city builder shapes its ground while the game runs. A road the player draws needs a bed that
cuts into hills and fills dips, a building needs a level plot, trees on either have to go, and
players expect a landscaping tool. Gameplay could read a terrain (its height, normal, layer and
biome at a point, ABI 1.8 and 1.34) but not change it. The editor's brushes could, but only in
the editor, on its own copy of the tiles, saved to the terrain's files.

## Decision

ABI 1.55 (`ACKEE_TERRAFORM_MINOR`) adds three calls after `mesh_set_of`. No existing entry
changes.

- `terrain_sculpt` takes a versioned `AckeeTerrainSculpt` (48 bytes): a tool (raise, lower,
  smooth, flatten to a height, noise), a centre, a radius, a hardness, an amount, flatten's
  height, noise's size and seed, and clearing flags.
- `terrain_flatten_path` takes a path of points (their `y` the height the ground takes there,
  linear between points), a width and a falloff. Across the width the ground takes the path's
  height. Over the falloff either side it eases back to what was there. This is a road's bed,
  which the game works out from the ground (a profile no steeper than its roads may climb) and
  levels in.
- `terrain_paint` paints a splat layer, by its name in the manifest, in a circle.
- `ACKEE_TERRAIN_CLEAR_TREES` and `ACKEE_TERRAIN_CLEAR_GRASS` clear painted trees and grass
  density from the changed ground.

An edit applies to every terrain it reaches, as the height queries read every terrain.

**Where the change lives.** `ackee_terrain::edit` works on a `TerrainStreamer`'s tiles over the
terrain's whole vertex grid, as the editor's brushes do, so an edge two tiles share changes in
both. A tile it touches is taken out of the streamer, changed and given back as an override
(`take_for_edit`, `put_edited`): the mechanism the editor's unsaved edits already used. So the
change outlives the tile's eviction, and a tile not yet loaded is read from its file first. A
loaded tile is swapped for a shared placeholder while it is out, so taking it copies nothing
when nothing else holds it.

**When the rest catches up.** The tiles change when gameplay asks, so `terrain_height_at` in
the same frame answers with the new ground: a road built right after levelling stands on it.
What changed goes in a `TerrainEdits` resource. At the end of the frame (`TERRAIN_EDITS`, after
runtime meshes), the engine writes each tile's changed rectangle to the GPU (which recomputes
its bounds), drops its collider for `update_terrain_colliders` to build again before the next
physics step, and regrows its foliage. A frame that makes many edits pays for this once.

**Not saved.** Edits are not written to the terrain's files or to a save slot. A city builder
already saves its roads and plots; doing the same edits again after loading gives the same
ground, as a replay or a lockstep peer does. Writing tiles into save slots would make saves the
size of the terrain's changed tiles (about 0.7 MB each), for a game that can rebuild them from
a few hundred bytes.

**No graph nodes.** A path is an array of points that graphs have no list for, and a sculpt is
a versioned struct. Nodes for sculpting and painting may follow; the exclusions name them.

## Consequences

- The terrain hash a networked handshake compares is the manifest's, unchanged by edits. Every
  machine must make the same edits, from the server's gameplay or from each client's.
- Navigation baked ahead of time does not follow changed ground. A game whose agents walk on it
  bakes again after shaping a level, or keeps agents off ground it changes.
- Water bodies keep the ground they carved when the scene loaded. A canal dug by gameplay does
  not fill.
- An override keeps a tile in memory (about 0.7 MB) for the rest of the game, which bounds the
  cost of terraforming by the tiles touched, not the edits made.
- The sample's whole road (900 m, 38 m wide with its shoulders, on 1 m cells), its painted
  verges and plot took about 40 ms of one frame in a debug build. A sculpt a frame added 2 to
  3 ms a frame, with the GPU, collider and foliage updates.

## Not yet

- Holes from gameplay (tunnels).
- Water that follows dug ground.
- Navigation rebuilt around changed tiles.
- Edits kept in save slots by the engine.
