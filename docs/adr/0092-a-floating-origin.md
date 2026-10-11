# ADR 0092: A floating origin, not `f64` world positions

- **Status:** Accepted (Phase 55)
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

### Networking keeps the origin still

A rebase moves one machine's world; the server and every client would have to move together,
and players far apart want different origins. In networked play the origin stays where it is
(`update_world_origin` does nothing while a session runs), and positions on the wire are as
they were: within `±4096 m` at 1 mm. A networked world larger than that is future work: per-client
origins with positions sent relative to a replicated one.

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
