# ADR 0055: Navigation meshes baked from colliders, in tiles, written in Rust

- **Status:** Accepted; crowds, left to the game here, added by
  [ADR 0102](0102-crowds-step-as-data.md) (Phase 67)
- **Date:** 2026-09-28

## Context
Phase 27 ([ROADMAP](../ROADMAP.md), *Phase 27: Navigation*). The engine has no
navigation. Fogbound, the one game that needed it, wrote a 2.5D grid: 0.8 m cells probed by rays
from above, one surface chosen per column by a flood from the player, searched by Dijkstra
(`samples/fogbound_rust/src/nav.rs`). The three maps it has been approved to build next are a
mine three levels deep with a lift and carts, floating islets joined by root bridges and
updrafts, and a city of stairwells, a nine-floor atrium, elevators, fire escapes, rooftops and a
Hollow that crawls on walls and ceilings. A grid that keeps one floor per column cannot hold any
of them.

What the engine needs is what every engine a developer would compare it with has: a navigation
mesh baked from the level, per agent size, that knows about floors over floors, stairs, ramps
and interiors; links for what is not walking; costs for what is walkable but unwelcome; and
queries gameplay can make in both languages. Four constraints come with Ackee rather than with
navigation:

- **Determinism.** Replays, parity between the languages and `ACKEE_THREADS=1` against the
  default are byte for byte ([ADR 0034](0034-parallel-schedule.md)). A path is simulation: if it
  differs by a float between two thread counts, an enemy stands somewhere else a second later
  and every report after that differs.
- **Pure Rust in the runtime.** The player and the runtime crates pass the wasm check, and the
  cook is pure Rust ([ADR 0049](0049-import-pipeline-and-source-assets.md) keeps C and C++ in a
  tools-only crate). Navigation is used by the player, so it cannot live there.
- **Everything the editor does is reachable headless** through the MCP server, and Fogbound's
  levels are edited only that way.
- **The ABI only grows** ([ADR 0011](0011-abi-extension-tables.md)).

## Decision

### A Recast-shaped pipeline, written from the published description
`crates/ackee_nav` depends on `ackee_core` (for the worker pool) and `glam` and nothing else. It
implements the pipeline Mikko Mononen published with Recast — rasterize into a voxel heightfield,
filter to walkable spans, build a compact heightfield of open space, erode by the agent's radius,
partition into regions by watershed over a distance field, trace and simplify contours, triangulate
and merge into convex polygons, add a detail mesh — and the queries he published with Detour (A*
over polygons, a funnel over the portals, off-mesh connections, query filters). It is written from
those descriptions and from the textbook algorithms underneath them (Sutherland–Hodgman clipping,
a chamfer distance transform, Douglas–Peucker simplification, ear clipping, Bowyer–Watson Delaunay
triangulation, the "simple stupid funnel"). Recast and Detour are zlib-licensed and a port would be
legal, but a port is still a copy, and the code here should be ours to reason about. Where this
implementation departs from Recast it says so in the source:

- **Span areas merge by whose top is higher,** and only take the larger id when the tops are within
  the step height. Recast compares after widening the new span, which lets an unwalkable top
  inherit a walkable id underneath; the filters usually hide that and here they do not have to.
- **No region covers a column twice.** The watershed's flood and expansion refuse a span when
  another span in its column already belongs to the region. That is what keeps a spiral stair or a
  ramp wrapping over itself from producing a contour that crosses itself in plan, which Recast
  answers with layers and this pipeline answers at the source.
- **Holes are bridged,** not left to the watershed to avoid: a plaza round a fountain is one region
  whose outline is joined to the hole's by the shortest bridge that crosses nothing.
- **Slopes are compared without library trigonometry.** The cosine of the maximum slope comes from
  a fixed polynomial in `f64`, so the same scene makes the same walkable set on any platform's
  `libm`.

After rasterization everything is integer voxel coordinates until the polygons are turned back
into world positions, so the bake's arithmetic in floating point is confined to the rasterizer's
clipping, the detail heights and the final positions — each a fixed sequence of IEEE operations
with no fused multiply-add and no reduction whose order depends on threads.

### Agent types, and one mesh each
A scene names its **agent types**: radius, height, step height, maximum slope, and for generated
links a drop height and a climb height. Each walking type gets a mesh of its own, eroded by its own
radius and filtered by its own clearance, because the alternative — one mesh with per-edge
clearances — gives up the simple convex polygons that make the queries fast and exact. Fogbound
has four: the Hollow (0.4 m), the Stumpback (1.0 m), the Old Growth (1.2 m, 6 m tall) and the
Wisps, which fly. The cost is linear in the number of types and is recorded in `docs/perf.md`.

### Flyers get a coarse 3D grid, not a mesh
A navigation mesh is a floor. A flyer has no floor; what it needs is free space, and the voxel
heightfield already describes the solid. An agent type marked `fly` gets a **3D occupancy grid**:
the heightfield rasterized at a coarse cell (at least twice the agent's radius), the space under
the lowest surface of each column counted as solid so nothing flies through the ground,
obstacles grown by the radius, and an altitude ceiling. Its queries are A* over 26 neighbours that
never cut a corner, and a line-of-sight pass that keeps the fewest points. It answers the same
calls a walking type does, so gameplay asks the same way. Rejected: a second navigation mesh "in
the air" (there is nothing to triangulate), a sparse voxel octree (a Fogbound map at one metre is
a few hundred thousand cells, a bitset in memory, and an octree's savings buy nothing at that size).

### Tiles
The bounds are cut into square **tiles**, 48 cells by default. Each tile is baked from the
triangles that touch it plus a border as wide as the agent's radius and three cells, so erosion,
the distance field and the regions see past the tile's edge exactly as they would in one piece; the
border is thrown away when the polygons are made. Tiles are stitched at run time: an edge that lies
on a tile's side is a portal, and it is linked to every edge on the neighbour's side that overlaps
it in the plane and meets it within the step height, with the overlap kept on the link so the
funnel passes only through the shared part. Tiles bake in parallel through `ackee_core::tasks::par_map`,
whose results come back in tile order, so one thread and twenty make the same bytes.

A tile is the unit of change. **Rebaking one** at run time replaces it and relinks it with its four
neighbours; nothing else is touched. Every tile has a version, bumped when it is replaced, and the
navigation's version is the sum of events; a path can be asked whether any tile it crosses has
changed since it was found.

### When a tile rebakes: asked for, and served at one point in the frame
Gameplay asks for a box to be rebuilt (`nav_rebuild`), for example when a gate is despawned.
Requests are collected, and served by one system in `PostUpdate` — after the frame's despawns are
applied, before transforms — which re-collects the static colliders touching the requested tiles,
bakes those tiles (in parallel, in tile order) and swaps them in. A request made in a frame is
answered before the next. The engine does not watch colliders for changes on its own: a despawn is
not always a change to the level (a crate that breaks is dynamic already), and a rebuild that
happened because a collider was noticed would happen on whichever frame it was noticed.

### Links and areas
**Off-mesh links** are two points joined by something that is not walking: `jump`, `drop`,
`ladder`, `lift`, `climb` or `custom`, one way or both, with a radius within which each end snaps to
the mesh, a cost, an area, and the agent types that may use them. They live in the mesh as
two-vertex polygons attached to the polygons at their ends, rebuilt whenever a tile at either end
changes. A path hands a link back as a point flagged with its kind and the link's entity, followed
by the point it lands on; how an enemy climbs a ladder or rides a lift is the game's. A link can be
disabled at run time — a lift whose car is on another floor — and a disabled link is not searched.

A bake may **generate** links. For an agent with a drop height, every ledge edge is sampled and a
one-way `drop` link is made to the floor below when it is within the drop height and more than the
step height down. For an agent with a climb height, the same search makes two-way `climb` links up
walls. That is how this phase answers the city's wall-crawler: **walls and ceilings are crossed by
links**, which the Rafter follows with its own animation along the collider, rather than by a mesh
laid on every surface at every angle. Such a mesh needs its own pipeline (voxels do not have a
"floor" when gravity is local), and the city will say whether links are enough.

**Areas** are ids 0–63 with names: `0` is unwalkable, `1` walkable, and the scene adds its own
(`water`, `door`, `avoid`, …). A `nav_area` entity is a box that paints its area onto every span
inside it. Each agent type has a **filter**: a cost multiplier per area, areas it may not enter and
link kinds it may not take. The heuristic is scaled by the cheapest area's cost, so it never
overestimates and A* stays optimal under any filter.

### Queries
A* runs over polygons with nodes at the midpoints of the portals they were entered through, with an
open list ordered by cost and then by node index, so equal costs break the same way every time.
The corridor is string-pulled by a funnel in the plane, cut at every link. When the goal cannot be
reached the path ends at the reachable polygon closest to it and says it is partial. Nearest point,
height, random point within a radius (from a seed the caller passes, so a replay repeats it) and a
raycast along the mesh round out the calls. A query allocates only when its scratch grows.

### In the scene, the cook and the player
The settings are `environment.navigation` (`NavigationDesc`), absent in every scene written before
this phase, which therefore runs exactly as before. Links and areas are entity sections (`nav_link`,
`nav_area`), so the editor and the MCP server place, move, undo and save them like any other.

Geometry is collected **from the world after the scene is spawned**, not from the scene file: every
non-sensor collider on a fixed body or on no body, primitives tessellated, mesh colliders through
their `ColliderMesh`, and terrain from its heights rather than its streamed colliders (which exist
only near a camera). The editor, the cook and the player run the same function on the same spawned
world, so they collect the same triangles. The collected input, the settings, the links and the
areas are hashed; the cook writes `<scene>.nav` beside the scene and into the pack with that hash,
and the player loads it when the hash matches and bakes when it does not. The cook caches it by the
same hash.

The resource, `ackee_nav::NavWorld`, lives in the navigation crate, and the script host reads it
directly, as it reads terrain, rather than through an installed trait: nothing about a query needs
the engine.

### ABI 1.18
Phase 26 planned the next free minor for ECS scripting, but its code has not started, so
navigation takes a minor ahead of it. It planned on 1.17; the gamepads
([ADR 0056](0056-gamepads-and-the-mouse-wheel.md)) were committed first and took that, so
navigation is 1.18, and 26 takes the next when it merges. The calls are appended to `AckeeApi`
with one new struct, `AckeeNavPoint` (a position, flags and a link entity; 24 bytes, asserted on
both sides). Agent types are addressed by an index looked up by name once. A path is written into
the caller's array and the full count returned, so a caller can retry with a larger one. Both SDKs
check the minor and answer as a scene without navigation would on an older host.

## Consequences
- A scene without a `navigation` section is untouched: no resource, no system work, no file.
- The runtime links `ackee_nav` (pure Rust, no dependencies beyond the workspace's), and the wasm
  check covers it.
- Bakes and queries are byte-identical across runs and thread counts on one platform, which the
  tests hold with golden hashes. Across platforms the claim is as strong as `f32` clipping is
  portable, which it is for IEEE hardware without fused operations; that is tested when a second
  platform is.
- Four agent types cost four bakes. A Fogbound map bakes in well under its budget; the city will be
  measured when it exists.
- Crowds are the game's. Nothing here keeps two agents apart; Fogbound keeps its separation
  steering.

## Alternatives considered
- **Recast and Detour through bindings** (`recastnavigation-sys` and friends). The reference
  implementation, battle-tested. Rejected because it is C++ in the player, which the runtime's
  pure-Rust rule and the wasm check exist to prevent, and because its determinism across thread
  counts would be ours to prove about code we did not write.
- **A port of Recast's source.** Legal under zlib, and it would have been faster to type. Rejected:
  a line-by-line port carries Recast's structure, quirks and limits (see the departures above)
  without its authors' understanding of them, and the user asked for the algorithms, not the code.
- **`oxidized_navigation`** (MIT or Apache-2.0), a Rust Recast-style bake. Rejected: it is built on
  Bevy's ECS, tasks and transforms, takes its colliders from a specific physics plugin, and runs its
  tile builds as asynchronous tasks whose completion order is not the tile order — the opposite of
  what the determinism rule needs.
- **`landmass`** (MIT), a Rust navigation query library. Considered for the query side only; it has
  no bake, so it would pair a borrowed half with our own, and its data model (islands and archipelagos)
  would sit between the bake and the queries for no gain.
- **Keeping grids,** in 3D this time: a voxel grid of walkable cells per floor with A* over it. It
  solves overlapping floors, but paths on a grid zig-zag until smoothed, memory grows with the area
  rather than with its complexity, and a city of 18,000 m² of floors at 0.3 m is two hundred
  thousand cells per agent type before anything is said about links.
- **Layered heightfields and a tile cache** (Detour's way of carving temporary obstacles without a
  rebake). Rejected for now: Fogbound's changes are a handful of gates, a rebake of one tile costs
  milliseconds, and a cache of compressed layers is a second pipeline to keep deterministic.
- **Watching colliders and rebaking by itself.** Rejected above: a rebuild that the engine decides
  on happens on the frame it noticed, and what is a change to the level is the game's to say.
- **One mesh for all agent sizes** with clearances on edges. Rejected: polygons stop being convex
  for a given agent, and every query pays for it.
- **Reciprocal velocity obstacles in the engine.** Wanted eventually, and not here: a crowd is a
  system with its own state, update order and tuning, and the one game using this phase already
  steers its own enemies apart.
