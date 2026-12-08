# ADR 0092: A floating origin, not `f64` world positions

- **Status:** Accepted (Phase 55; networking and larger tiles 2026-10-26)
- **Date:** 2026-10-09

## Context

Transforms are `f32` and nothing moved the origin, so a world was as good as its first few
kilometres. Phase 51 made large worlds easy to generate, and Phase 55 asked for them to work:
measured first, then whichever of two remedies won — moving the world under the camera, or
`f64` world positions drawn camera-relative — built, with networking, saves and the ABI.

The measurements ([perf.md](../perf.md#far-from-the-origin-phase-55a)) found that:

- what is *drawn* near a far camera is off by a pixel at 32 km (a held weapon's vertex is
  0.68 mm off), and growing;
- shadows and resting stacks are fine at every distance;
- a walking character is about 3 cm a step from the same walk at the origin at *every*
  distance from 1 km on: not worse far out, but different — and a replay, a server and a
  client must agree.

## Decision

### Rebase the world, by whole multiples of a step

A scene opts in with `environment.floating_origin` (`threshold`, default 2048 m; `step`,
default 1024 m, rounded to 4 m; `vertical`). When the active camera strays past the threshold
along an axis, the whole world is moved back by the nearest multiple of the step, at the start
of the frame, in one function (`world_origin::shift_world`): root transforms, physics (bodies,
free colliders, the water it floats things on, what it last synced so nothing reads as a
teleport, kinematic bodies placed rather than driven), what the renderer remembers of last
frame (motion vectors, TAA, reflections, frame generation, the ray scene's terrain, ripples),
particles and trails, the listener and positional sounds, storms, the surface grid, perception's
memories; foliage regrows; cloth and hair take it as a teleport. `WorldOrigin` keeps the
origin's absolute position in `f64` and an epoch that counts rebases.

A step that is a whole multiple of 4 m keeps every grid snapped to the world (2 m surface
cells, 0.25 m ripple cells, the voxel and probe cascades' spacing) whole, so they move by whole
cells rather than starting over.

Measured cost: about 1.1 ms to move 10,000 bodies and their transforms, once per rebase.

### Why not `f64`

Camera-relative matrices from `f64` positions cost almost nothing (0.008 ms for 10,000 a
frame) but fix only drawing. Physics (rapier's `f64` build doubles its memory), navigation,
particles, the network and every gameplay call would need `f64` too, and a run far out would
still not repeat a run at the origin. The rebase gives all of that by keeping everything near
the origin, in the `f32` everything already uses.

### Saves, the report and the ABI

A save records the origin it was written at (`SceneFile::world_origin`) and its positions
relative to it; loading it puts the origin back first. A scene added while the origin has moved
is placed relative to it. The report adds `world_origin` once it has moved, so a run far out
reports what a run at the origin does, and how far it went. Modules keep their `f32` positions,
relative to the origin; ABI 1.38 adds `world_origin_get` (the origin in `f64` and the epoch) so
a module that cached an absolute position can tell, and `world_origin_rebase` to move the world
under gameplay's own choice (a teleport across the map).

### Networking follows the server's origin (amended 2026-10-26)

At first networked play kept the origin still: a rebase moves one machine's world, and the
server and every client would have to move together. Phase 55c makes them move together, with
one origin a session, the server's:

- **The server decides.** It keeps its world near its players — the middle of what each client
  sees from (the first entity it owns) and, on a listen server, the host's camera — and rebases
  exactly as a standalone game does, between ticks. A client never rebases on its own;
  `rebase_to` is refused there and allowed on a server.
- **Snapshots say where the origin is.** Once the server's origin has moved, its snapshots are
  `SNAPSHOT_FAR` (wire kind 20): the epoch, the origin in `f64` and the first tick simulated
  there, then an ordinary snapshot. A session whose origin never moves sends `SNAPSHOT`s, byte for
  byte as before.
- **A client follows at the snapshot that says so.** What arrived before it is applied where it
  was; then the client's world moves by the difference, through the same `shift_world`, and only
  then is the snapshot read. `shift_world` moves networked play's state with everything else
  (`netplay::shift_origin`): on the server, each client's snapshot records (so deltas taken across
  a rebase send only what really moved), where entities were last tick (so nothing reads as a
  teleport) and the lag-compensation hitboxes; on a client, its records, its predictions (so a
  prediction made before the rebase is compared with the server's state after it) and its
  interpolation buffers. A spawn made before a rebase the client has since followed is moved by
  it; one that crosses a rebase the other way is put right by the next snapshot, which carries a
  new entity whole. `predict_world`'s whole-world physics snapshots cannot be moved and are
  dropped at a rebase.
- **The wire covers any distance.** The registry knows which fields are world positions
  (`Transform.translation`, `Ragdoll.root`). Each axis is quantized as before while it lies within
  `±4096 m` of the session's origin, and past it is the range's top step followed by the whole
  `f32`. In range, the bits are exactly the old ones.

`PROTOCOL_VERSION` was 8 for this (7 for this alone; Phase 69c's credentials share the bump; 9 with Phase 88, [ADR 0109](0109-dedicated-servers-and-scale.md), and 10 since ABI 1.51, [ADR 0125](0125-abi-1-51.md)): the bytes of a session that never leaves the range are unchanged, but a
build of 6 would misread a far one. Players far apart share one origin, so the one far from the
middle plays with the `f32` precision of its distance from it, as a standalone game without a
floating origin does; per-client origins are not built.

### Larger terrain tiles (Phase 55b, 2026-10-26)

A manifest may store its tiles at 512, 1024 or 2048 cells a side (`tile_cells`), in today's tile
format with the header's resolution. Once loaded a terrain is counted in 256-cell pages, which
is what streams, draws, collides and edits, so a terrain of larger tiles is exactly the terrain
of 256-cell tiles it is cut into: fewer, larger files, and nothing else different. A page is read
with its stored tile's file, and every page of the file arrives with it.

Larger tiles make larger terrains, and the floating origin moves a terrain's entity as far as
its camera goes, so a point near the camera can be thousands of kilometres from the terrain's
corner and its entity's translation. Past `PRECISE_BEYOND` (4,096 m, from the world origin or
across the terrain) the layout and the queries work in `f64` and round once: a world point's
place in the terrain (`local_xz`), a tile's centre and corner in the world (the physics
colliders, the ray scene's tiles), and the corner the terrain shader counts its nodes from,
which for a far or large terrain is the lowest tile drawn this frame, so the shader adds a few
tiles to a corner near the camera. Within it the `f32` arithmetic every terrain had is kept, bit
for bit, so existing samples are unchanged. The voxel clipmap's terrain is still placed from the
terrain's corner.

## Consequences

- Every existing scene is untouched: without `floating_origin` nothing here runs, and a report
  only gains `world_origin` once the origin has moved.
- State that holds world positions outside transforms has to be listed in `shift_world`. A new
  one that is not is a bug that shows as a jump at a rebase; the module docs say so.
- Navigation meshes are world-space, and a rebase moves them with everything else
  (`NavWorld::shift_origin`, 2026-10-10): every tile's vertices, details and ledges, the links
  and their connections, the bounds the tiles are laid out from, a flyer's grid, and the regions
  waiting to be rebuilt; the paths latent `move_to`s are walking move too. A path asked for
  after a rebase is the path asked for before it, moved, to within the rounding of the new
  coordinates (`tests/large_worlds.rs`). Before this, a navigation-baked scene and a floating
  origin did not mix.
