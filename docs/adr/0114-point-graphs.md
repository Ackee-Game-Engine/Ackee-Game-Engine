# ADR 0114: Point graphs

- **Status:** Accepted (Phase 79)
- **Date:** 2026-10-27
- **Numbering:** 0107–0113 belong to phases built beside this one.

## Context

Phase 51 ([ADR 0088](0088-procedural-terrain.md)) generates terrain: heights, masks, rivers and a
scatter of trees and props, the scatter a list of layers seeded per cell. Anything else
procedural (a road's lamp posts, rocks on a cliff mesh, a village's clutter, a forest away from
any terrain, a level built at run time) had no tool. Unreal's PCG framework, production-ready
in 5.7, is how open worlds are dressed there: graphs of points with attributes, filtered,
transformed and spawned, regenerated in the editor with hand edits kept, and at run time around
the player.

## Decision

### A point graph is its own crate and format

`ackee_pcg`, a `*.pcg.ron` of nodes that name the nodes they read (a graph, not Phase 51's list):

- **sources:** `Surface` (Poisson-disk, Bridson 2007, inset half a radius in each cell as
  Phase 51's scatter is), `Grid` (jittered, a whole number of rows to a cell), `Spline`, `Volume`
  (a world-anchored lattice in a box), `Mesh` (area-weighted over a model's triangles),
  `Literal` (a pattern) and `Input` (a subgraph's input);
- **attributes:** `Sample` (the ground's named attributes), `Noise` (fractal noise), `SetAttribute`,
  `Density`;
- **filters:** `Filter` (an attribute's range), `Bounds`, `Thin` (density as a chance), `Prune`
  (the denser point kept, then the lower key), `Difference`;
- **transforms:** `Transform` (random yaw, scale, tilt, offset and jitter), `Project`;
- **combine:** `Merge`, `Copy` (a pattern onto every target);
- **graphs:** `Subgraph` and `Loop` (a subgraph run on its own output `times` times, each
  iteration's points re-keyed), nested at most eight deep;
- **spawn:** `Spawn` of prefabs or meshes, picked per point.

What a graph reads from the world goes through small traits: `Ground` (height, slope and named
attributes; a `Plane` and a `Heightfield` are given), `SplinePath` (a spline as polylines, one per
piece) and a `Library` of splines, meshes and subgraphs read from beside the graph.

### Seeded per cell, keyed per point

The world is cut into square cells on a grid anchored at the origin. A source makes only the
points it owns in a cell (a sampler's inside it; a spline's, volume's or mesh's whose place falls
in it), so each point is made exactly once. Every draw is a hash of the point's **key**, the run's
seed and the node's **salt** (FNV-1a of its id), never a stream position: a point keeps its yaw,
scale and fate when points round it come and go, and when nodes are added elsewhere. A key is made
from the source's salt, the cell's seed and the point's index there; a copy or a loop iteration
derives its own; a spawn derives the instance's from the point's and its own salt, so two spawns
at one point differ. A cell depends only on the graph, the seed and the world inside it. Editing
one area never moves another (tested: a pit dug in one cell changes that cell's bytes and no
other's; a volume's grown edge changes only the cells it crosses).

**Byte-identical everywhere.** Floats use the four operations, `floor` and `sqrt` (exact in IEEE
754) and `libm` for everything transcendental, as Phase 51 does; a forest graph's output hash is
pinned in a test, and is the same at one thread and at four. Cross-cell pruning is not done:
`Prune` and `Difference` see one cell's points, so their spacing holds inside a cell; `Surface`'s
inset keeps Poisson spacing across cells.

### On the GPU, the CPU's bytes

The point-wise nodes (`Grid`, `Noise`, `Thin`, `Transform`) have WGSL kernels run through Phase
57's `ackee_gpu_jobs`. A batch of cells runs each such node as one dispatch over all their points;
the other nodes run on the CPU between them, the cells in parallel. Every kernel does the CPU's
operations in the CPU's order: hashes in `u32`s, floats in `SOFT_F32`'s exact arithmetic, the
gradient table and constants written into the kernel from the CPU's bits. So the GPU gives the
CPU's bytes (`Equivalence::Identical`), and `--verify` holds it to them byte for byte (tested,
with a test hook that breaks the noise kernel by a little and is caught).

**`auto` keeps the CPU** — a deviation from Phase 57's rule that `auto` takes an identical GPU path.
Soft floats and a round trip per node make the GPU path slower than twelve CPU threads at the
sizes measured (a million grid points through noise, thinning and a transform: CPU 32–65 ms,
15–31 fps; GPU 160–450 ms, 2–6 fps, on the RTX 4070 shared with four other builds; 262,144 points:
CPU 14–22 ms, GPU 39–106 ms). `--gpu` and the editor's tool device ask for it; the path exists to be
held to the reference and for batches the CPU cannot hold.

### Hand edits survive regeneration

In the editor a volume (an entity's `procedural` section: graph, seed, half extents, `live`,
`runtime`, `budget`, `radius`, `edits`) writes its output as its children, each named
`<stem>#<key>`. Regeneration first **harvests** the edits: a generated child missing is a
`Removed(key)`, one whose transform differs from the last generation's is a `Moved { key, .. }`;
then runs the graph, applies the edits by key and rewrites the generated children after the
author's own (the children without a key, kept as they are). It is one undo step. Edits whose key
the new output lacks are kept and reported as orphaned, so a graph changed and changed back finds
them again (tested with a new seed and back). The editor remembers each volume's last generation
in memory; in a new session it regenerates the baseline from the graph as it is, which is the last
generation unless the graph file changed between sessions (then moves made since are lost to the
comparison; removals never are).

### At run time, a cell at a time, the same on every peer

A `runtime` volume stores nothing. `ackee_engine::procedural::update_procedural` (after the frame's
requests) asks which cells it wants — through `ackee_pcg::stream::CellSource`, today `Around`: the
cells of the box within `radius` of the streaming sources of Phases 43c/55, nearest first — makes
at most `budget` of the missing ones on the CPU, spawns what they place as unreplicated entities,
and despawns the cells it no longer wants. A `ProceduralCellRequests` component replaces the
sources: the hook Phase 77's world-partition streaming cells (77c, not built yet) attach to.
*(Update 2026-12-08: 77c's grid is built ([ADR 0116](0116-long-views.md)) but does not use the
hook; only gameplay's `procedural_request_cells` sets the component.)* The
ground under a runtime volume is a plane at the entity's height: each peer streams terrain round
its own camera, and a cell must not depend on what is resident. Tested over the loopback with
100 ms latency and 5% loss: the server walks a replicated source 200 m, never makes more than two
cells a frame, and its client makes every cell it makes with the same hash, later.

### MCP and the CLI

`pcg.nodes`, `pcg.create`, `pcg.describe`, `pcg.add_node`, `pcg.set_node`, `pcg.remove_node`,
`pcg.run`, `pcg.add_volume`, `pcg.regenerate`. `ackee pcg nodes|check|run` (`--gpu`, `--cpu`,
`--verify`).

## Consequences

- One spline interface, no second spline type: `SplinePath` is implemented for Phase 51's terrain
  splines (and a plain polyline). Phase 78's `ackee_geometry::spline::Spline` (on its own branch)
  gets an implementation once both are merged. *(Update 2026-12-08: it has one, in
  `ackee_pcg::sources`.)*
- Scripts and graphs cannot yet ask for a volume's cells or regenerate one: the calls are listed
  for ABI 1.51. *(2026-11-07: added in ABI 1.51, [ADR 0125](0125-abi-1-51.md): `procedural_cells`,
  `procedural_request_cells`, `procedural_follow_sources`, `procedural_instances_near`,
  `procedural_point_key` and `procedural_remove`, the last an edit kept on the volume and not
  replicated.)*
- No sample uses a point graph yet, so no parity row, frame or report changed.
