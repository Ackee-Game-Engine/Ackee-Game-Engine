# Point graphs

[Procedural terrain](terrain-generation.md) makes the ground. A point graph makes what stands
on it, or anywhere else: rocks on a cliff mesh, lamp posts along a road, clutter round a camp, a
meadow that grows round the player at run time. It makes points with attributes, filters and moves
them, and spawns prefabs or models at them
([ADR 0114](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0114-point-graphs.md)).

## A graph

A `*.pcg.ron` is a list of nodes; each names the nodes it reads:

```ron
(
    seed: 11,
    cell: 32.0,              // metres along a side of a cell
    nodes: [
        (id: "ground", op: Surface(radius: 3.0)),
        (id: "patches", op: Noise(attribute: "n", scale: 40.0, octaves: 3), inputs: ["ground"]),
        (id: "dense", op: Density(attribute: Some("n"), multiply: 1.5), inputs: ["patches"]),
        (id: "thin", op: Thin, inputs: ["dense"]),
        (id: "gentle", op: Filter(attribute: "slope", min: 0.0, max: 35.0), inputs: ["thin"]),
        (id: "turn", op: Transform(yaw: (0.0, 360.0), scale: (0.8, 1.3), tilt: 4.0), inputs: ["gentle"]),
        (id: "trees", op: Spawn(place: [Prefab("prefabs/pine.prefab.ron"), Prefab("prefabs/fir.prefab.ron")]), inputs: ["turn"]),
    ],
)
```

`ackee pcg nodes` lists every node with its default settings. In short:

| Kind | Nodes |
|---|---|
| Sources | `Surface` (Poisson-disk), `Grid`, `Spline`, `Volume`, `Mesh`, `Literal`, `Input` |
| Attributes | `Sample` (the ground's: `biome`, `splat0`...), `Noise`, `SetAttribute`, `Density` |
| Filters | `Filter`, `Bounds`, `Thin`, `Prune`, `Difference` |
| Transforms | `Transform`, `Project` |
| Combine | `Merge`, `Copy` (a `Literal` pattern onto every target point) |
| Graphs | `Subgraph`, `Loop` (a subgraph again and again on its own output) |
| Spawn | `Spawn` (prefabs or models, one picked per point) |

Every point has `x`, `y` (`height`), `z`, `yaw`, `tilt`, `scale`, `density` and `slope`, and any
named attribute a node writes. A subgraph names its `output` node; its spawns are added to the
graph that runs it.

## Seeds and cells

The world is cut into cells of `cell` metres, and each cell is made on its own from its own seed,
so changing one area never moves anything in another, and the same graph and seed give the same
bytes on every machine. Each point has a **key**, and every random choice about it is a hash of
that key: a point keeps its yaw and scale when points round it come and go. `Prune` and
`Difference` work inside a cell; `Surface` keeps its points half a radius inside each cell so
neighbouring cells never crowd each other.

## In the editor

A **procedural volume** is an entity with a `procedural` section: a graph, a seed, a box and a
few switches. The **Procedural** panel lists the scene's volumes, draws the selected volume's graph
on a canvas (nodes the GPU runs outlined in blue, spawns in the accent), edits a node's settings
and what it reads, and adds and removes nodes. **Regenerate** runs the graph over the box and writes
what it places as the volume's children; with **Live** on, the volume regenerates whenever the
graph file, the box or the seed changes.

Generated children are named `<stem>#<key>`. Move or delete them as you would any entity: the
next regeneration notices and remembers it in the section's `edits`, and the edit stays through
every regeneration after, even one that changes the graph. Children you add yourself (without a
key) are kept as they are. **Forget edits** puts back what the graph makes.

## At run time

Mark a volume `runtime` and nothing is stored: the game makes its cells around the streaming
sources (the `streaming_source` entities, or the camera), at most `budget` cells a frame within
`radius` metres, and drops the cells it leaves behind. Each cell is the same bytes on every
machine, so a server and its clients make the same meadow without sending it. The ground under a
runtime volume is level, at the volume's height. A system of your own can say which cells a volume
holds by giving it a `ProceduralCellRequests` component.

Gameplay asks a volume the same (ABI 1.51): `ctx.procedural_cells(volume)` lists the cells it
holds with each one's hash, `ctx.request_procedural_cells(volume, &[(0, 0), (1, 0)])` makes it
hold those cells from the next update instead of following the sources, and
`ctx.follow_streaming_sources(volume)` hands it back to them. `ctx.procedural_near(volume,
point, radius)` lists the instances near a point, nearest first; `ctx.procedural_key(entity)`
gives an instance's key, and `ctx.procedural_remove(volume, key)` removes it for good: an edit
kept on the volume, so the cell made again leaves it out. C++ has the same names
(`request_procedural_cells` takes `CellXZ`s), graphs the nodes under World|Procedural. A removal
is not replicated: on a networked game every peer makes the same call.

## From the command line and MCP

```text
ackee pcg check pcg/forest.pcg.ron
ackee pcg run pcg/forest.pcg.ron --area 0,0,256,256 --seed 3 --verify
```

`run` prints what it placed and the hash of its bytes. `--gpu` runs the point-wise nodes on the
GPU, which gives the CPU's bytes but is slower than the CPU at ordinary sizes; `--verify` runs both
and fails on any difference. MCP has the same as `pcg.nodes`, `pcg.create`, `pcg.describe`,
`pcg.add_node`, `pcg.set_node`, `pcg.remove_node`, `pcg.run`, `pcg.add_volume` and
`pcg.regenerate`.
