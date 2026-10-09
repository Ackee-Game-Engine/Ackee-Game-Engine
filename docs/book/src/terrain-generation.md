# Procedural terrain

A [terrain](terrain.md) can be made rather than sculpted: from a generator graph of noise,
shapes, erosion and rivers, with roads and rivers laid along splines, ground painted by rule,
forests scattered by rule, and heightmaps from other tools. All of it is an authoring step. It
writes the same tiles the runtime streams, so a generated terrain is just a terrain
([ADR 0088](https://github.com/oppositemusical/ackee-game-engine/blob/main/docs/adr/0088-procedural-terrain.md)).

## Generator graphs

A `*.terraingen.ron` is a list of named nodes and the outputs they feed:

```ron
(
    seed: 7,
    world_size: 2048.0,     // metres along X
    height_range: 400.0,    // metres a normalized height of 1 is
    tiles: (4, 4),
    nodes: [
        (name: "base", op: Fbm(frequency: 3.0, octaves: 6)),
        (name: "island", op: IslandFalloff(radius: 0.3)),
        (name: "land", op: Multiply(a: "base", b: "island")),
        (name: "worn", op: HydraulicErosion(input: "land")),
        (name: "steep", op: Slope(input: "worn", min: 40.0, max: 90.0)),
    ],
    outputs: (height: "worn", splat: [(layer: 2, mask: "steep")]),
)
```

Heights are normalized, 0 at the bottom of the range and 1 at the top; masks run from 0 to 1.
Positions in shape nodes are fractions of the terrain's width, `(0, 0)` its −X −Z corner.

| Kind | Nodes |
|---|---|
| Noise | `Fbm`, `Ridged`, `Billow`, `Worley`, `DomainWarp` (with `curl: true` for curl noise), `Constant`, `Ramp` |
| Shapes | `IslandFalloff`, `Mountain`, `Crater`, `Plateau`, `Stamp` (a greyscale image beside the graph) |
| Combine | `Add`, `Subtract`, `Multiply`, `Max`, `Min`, `Lerp`, `Mask`, `Scale` |
| Filters | `Terrace`, `Curve`, `Blur`, `Clamp`, `Level` |
| Erosion | `HydraulicErosion` (virtual pipes, Mei, Decaudin and Hu 2007, with sediment), `ThermalErosion` (to an angle of repose), `DropletErosion` (fine gullies), `Wear`, `Deposition` |
| Hydrology | `FlowAccumulation`, `RiverCarve` |
| Selectors | `Slope`, `Height`, `Curvature` |
| Biomes | `Biomes` (a table of altitude, moisture and temperature ranges) |

Outputs are the height, splat weights by layer, foliage density and a biome map.

The graph is evaluated a tile at a time, each over itself plus 32 samples on every side, so
erosion and flow run smoothly across tile edges and a 16 km terrain fits in memory. A seed gives
the same bytes on every run, every thread count and every platform.

```bash
ackee terrain generate valley.terraingen.ron --out terrain/valley.terrain.ron --seed 12
```

## Layer stacks

A terrain's manifest can hold a stack of layers, applied bottom first, each with a blend mode
(`Add`, `Subtract`, `Max`, `Min`, `Alpha`) and an opacity:

- **Paint**: what was sculpted and painted by hand, as a delta per tile;
- **Generator**: a graph's outputs;
- **Spline**: a road, path, river or ridge;
- **Rules**: splat layers painted by rule;
- **Scatter**: trees written into the tiles.

The tiles are the stack's evaluation. Hide a layer and the tiles it made go; show it again and
they come back byte for byte. In the editor, sculpting writes into the selected paint layer, and
changing the stack is one undo step that carries the tiles it rebuilt. *Collapse* flattens the
stack into one base layer. A terrain without a stack is unchanged: its tiles are what it is.

```bash
ackee terrain build terrain/valley.terrain.ron     # rebuild the tiles from the stack
```

## Splines

A `*.spline.ron` is a curve through control points (metres from the terrain's −X −Z corner,
heights above its base):

```ron
(
    points: [(40.0, 60.0, 256.0), (300.0, 90.0, 256.0), (560.0, 60.0, 256.0)],
    width: 8.0,          // flat across this
    falloff: 6.0,        // then fading into the ground
    mode: Flatten,       // or Carve(depth: 2.0) for rivers, Raise(height: 5.0) for ridges
    paint: Some((2, 1.0)),
    mesh: Some((lift: 0.05, repeat: 8.0)),
)
```

`Flatten` keeps a road's cross-section level over a hill. A road with a `mesh` lays its own
surface along itself (`Spline::mesh`). Moving a control point rebuilds only the tiles its part
of the curve touches. `ackee_terragen::spline::rivers` turns the flow network into river
splines.

## Painting by rule

A `*.rules.ron` paints splat layers by slope, height, curvature, flow and biome:

```ron
(rules: [
    (layer: 1, height: Some((0.0, 0.08)), blend: 0.02),   // sand by the water
    (layer: 3, slope: Some((45.0, 90.0))),                // rock on the cliffs, nothing else
])
```

As a layer of the stack it paints over the layers below it; hand painting goes on a layer above.

## Biomes and scattering

A generator's `Biomes` node writes a biome map beside the manifest (`<name>.biome`), and the
manifest names its biomes. A `*.scatter.ron` places trees and props:

```ron
(
    seed: 51,
    cell: 64.0,
    layers: [
        (name: "pines", place: Tree(0), radius: 7.0, biomes: [0], slope: Some((0.0, 30.0))),
        (name: "boulders", place: Prefab("prefabs/boulder.prefab.ron"), radius: 3.0, density: 0.3, tilt: 15.0),
        (name: "ferns", place: Tree(1), radius: 1.6, runtime: true),
    ],
)
```

Each cell is scattered with Poisson-disk sampling (Bridson 2007) from a seed of its own, so
editing one area never moves anything in another. Later layers are pruned against earlier ones.
Trees go into the tiles' stored trees, and those with a collider are navmesh obstacles. Props
come out as prefab placements. A `runtime` layer is never stored: gameplay asks where it grows.

```bash
ackee terrain scatter terrain/valley.terrain.ron forest.scatter.ron --props props.json
```

## Heightmaps in and out

```bash
ackee terrain import terrain/valley.terrain.ron world_creator.exr --region 0,0,1025,1025
ackee terrain export terrain/valley.terrain.ron --height valley.r16 --splat valley_splat.png
```

Imports read 8- and 16-bit PNG, 16- and 32-bit TIFF, EXR and RAW (`.r16`, `.r32`), resampled
onto the whole grid or a region of it. Exports write the heights as PNG, RAW or EXR and the
splat weights as two RGBA PNGs, for round trips with Gaea, World Machine and World Creator.

## From gameplay

ABI 1.34 adds two calls to both SDKs:

```rust
if let Some(biome) = ctx.terrain_biome_at(position) {
    log(LogLevel::Info, &format!("in the {}", biome.name));
}
let ferns = ctx.terrain_scatter_near("ferns", position, 5.0);
```

```cpp
if (auto biome = terrain_biome_at(position)) { /* biome->index, biome->name */ }
auto ferns = terrain_scatter_near("ferns", position, 5.0f);
```

Graphs have them as nodes under **Terrain**.

## Tools

The MCP server has `terrain.layers`, `terrain.generate`, `terrain.rules` and `terrain.scatter`.

## Committing a graph instead of tiles

A terrain whose manifest has a stack and the tiles' hashes, but no tiles, is built when it is
cooked, and by a loose player when it loads, each checked against the hashes. The highlands
sample commits its graph, road, rules and scatter this way; see [the samples](samples.md#highlands).

## Not yet

The generator and scatter graph editors with a live preview, a GPU preview path, impostors for
distant foliage and props, and drawing runtime scatter layers are not built (ADR 0088).
