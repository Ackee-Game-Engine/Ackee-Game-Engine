# Procedural terrain

A [terrain](terrain.md) can be made rather than sculpted: from a generator graph of noise,
shapes, erosion and rivers, with roads and rivers laid along splines, ground painted by rule,
forests scattered by rule, and heightmaps from other tools. All of it is an authoring step. It
writes the same tiles the runtime streams, so a generated terrain is just a terrain
([ADR 0088](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0088-procedural-terrain.md)).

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
        (name: "flow", op: FlowAccumulation(input: "worn")),
        (name: "rivers", op: RiverCarve(input: "worn", threshold: 0.85, depth: 0.005)),
        (name: "steep", op: Slope(input: "rivers", min: 40.0, max: 90.0)),
    ],
    outputs: (height: "rivers", splat: [(layer: 2, mask: "steep")], flow: Some("flow")),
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
| Erosion | `HydraulicErosion` (virtual pipes, Mei, Decaudin and Hu 2007, with sediment), `ThermalErosion` (to an angle of repose), `DropletErosion` (fine gullies, in `rounds`), `Wear`, `Deposition` |
| Hydrology | `FlowAccumulation`, `RiverCarve` |
| Selectors | `Slope`, `Height`, `Curvature` |
| Biomes | `Biomes` (a table of altitude, moisture and temperature ranges) |

Outputs are the height, splat weights by layer, foliage density, a biome map and the flow (for
the stack's rules).

**No seams.** Every node gives the same value at a sample however the terrain is cut into
tiles: noise and shapes by where the sample is, blurs, slopes, warps and erosion by the field
within a fixed reach of it, which a tile is evaluated with as a margin. Water is routed over the
whole terrain at once, so a river gathers what fell at the far end of its valley and runs on
from one tile into the next. A terrain of up to 8 × 8 tiles is evaluated whole; a larger one a
tile at a time (a 16 km terrain fits in memory), its water routed over a coarser grid. A seed
gives the same bytes on every run, every thread count and every platform.

```bash
ackee terrain generate valley.terraingen.ron --out terrain/valley.terrain.ron --seed 12
ackee terrain preview valley.terraingen.ron --out steep.png --node steep --gpu
```

**The preview** evaluates any node over the whole terrain on the GPU, held to the CPU's
reference within 1/256 of a height at every sample; the CPU stays the reference for the tiles
themselves.

## Layer stacks

A terrain's manifest can hold a stack of layers, applied bottom first, each with a blend mode
(`Add`, `Subtract`, `Max`, `Min`, `Alpha`) and an opacity:

- **Paint**: what was sculpted and painted by hand, as a delta per tile;
- **Generator**: a graph's outputs;
- **Spline**: a road, path, river or ridge;
- **Rules**: splat layers painted by rule;
- **Scatter**: trees written into the tiles.

The tiles are the stack's evaluation. Hide a layer and the tiles it made go; show it again and
they come back byte for byte. In the editor, sculpting writes into the selected paint layer and
a rebuild gives back exactly what the stroke left; changing the stack is one undo step that
rebuilds only the tiles the change reaches and carries them. *Collapse* flattens the stack into
one base layer. A terrain without a stack is unchanged: its tiles are what it is.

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

`Flatten` keeps a road's cross-section level over a hill. A road with a `mesh` lays a crowned
carriageway with shoulders sinking into the ground either side (`profile` gives any other
cross-section), or bends a model along itself (`model: Some("kerb.glb")`: its −Z along the
curve, repeated to fill it): the first spline mesh, for rails and pipes too. A scene draws it by
naming the spline as its mesh, `mesh: Some(Gltf("terrain/road.spline.ron"))`, placed at the
terrain's corner; the engine lays it when the scene loads. Moving a control point rebuilds only
the tiles its part of the curve touches.

**Rivers** come from the graph's hydrology: `ackee terrain rivers` traces every stream whose
flow passes a threshold into `river_N.spline.ron` files that carve their channels (their level
never rises downstream), and with `--water` a `river_N.water.ron` body along each, for the
[water](water.md) to draw.

```bash
ackee terrain rivers valley.terraingen.ron --out terrain --threshold 0.9 --min-length 1500 --water
```

## Painting by rule

A `*.rules.ron` paints splat layers by slope, height, curvature, flow and biome:

```ron
(rules: [
    (layer: 1, height: Some((0.0, 0.08)), blend: 0.02),   // sand by the water
    (layer: 3, slope: Some((45.0, 90.0))),                // rock on the cliffs, nothing else
    (layer: 1, flow: Some((0.8, 1.0)), blend: 0.05),      // gravel on the streams' banks
])
```

As a layer of the stack it paints over the layers below it; hand painting goes on a layer above.
A `flow` condition reads the `flow` output of a generator below it.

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
        (name: "avenue", place: Tree(0), radius: 4.0,
            sampler: Spline(spline: "road.spline.ron", spacing: 12.0, offset: 9.0, jitter: 0.5)),
        (name: "copse", place: Tree(0), radius: 5.0,
            sampler: Volume(min: (600.0, 0.0, 400.0), max: (900.0, 120.0, 700.0))),
        (name: "ferns", place: Tree(1), radius: 1.6, runtime: true),
    ],
    obstacles: [(at: (812.0, 230.0), radius: 6.0)],
)
```

Each cell is scattered with Poisson-disk sampling (Bridson 2007) from a seed of its own, so
editing one area never moves anything in another; a spline sampler places points along each
piece of its curve on its own, and a volume sampler only inside its box. Later layers are pruned
against earlier ones, and every layer against the `obstacles`: the scene's placed objects, which
`ackee terrain obstacles` (or the editor's *Keep clear of the scene*, or MCP's `keep_clear`)
writes from the colliders standing on the terrain. Trees go into the tiles' stored trees, and
those with a collider are navmesh obstacles. Props come out as prefab placements. A `runtime`
layer is never stored: gameplay asks where it grows.

```bash
ackee terrain obstacles level.ron forest.scatter.ron --terrain terrain/valley.terrain.ron
ackee terrain scatter terrain/valley.terrain.ron forest.scatter.ron --props props.json
```

## Impostors in the distance

A foliage layer can draw far instances as octahedral impostors:

```ron
impostor: Some((distance: 400.0, fade: 60.0, frames: 8, resolution: 128, level: Some(0))),
```

`level` is the level of detail it is baked from, 0 the nearest; left out, the last. Trees want 0: the
last level is a few large cards, whose picture is a blob, and an impostor costs the same to draw
whatever it was baked from.

When the layer loads, the renderer bakes its last level of detail from `frames × frames`
directions over the upper hemisphere into an atlas of colour, normal and depth. From `distance`
out to the cull distance each instance is one quad facing the camera, showing the three nearest
views blended, lit with the baked normals and set at the baked depth so it meets the ground
where the tree would. Over the `fade` metres after `distance` the mesh fades out as the
impostor fades in, with complementary dithers, so every pixel is covered exactly once. Both
render tiers draw them; a tree layer's shadows still come from its mesh, out to the cull
distance.

Scattered props get theirs from the scatter layer or from their prefab. A prop layer with an
`impostor` writes it on every prop it places, over what the prefab says:

```ron
(name: "boulders", place: Prefab("prefabs/boulder.ron"), radius: 3.0,
 impostor: Some((distance: 120.0, fade: 10.0))),
```

and a prefab can carry its own `impostor` section, as any model can (see
[Rendering extras](rendering-extras.md#impostors-for-any-model)). Every prop of one model with
one setting shares one impostor and one draw.

## Heightmaps in and out

```bash
ackee terrain import terrain/valley.terrain.ron world_creator.tif --region 0,0,1025,1025
ackee terrain export terrain/valley.terrain.ron --height valley.tif --splat valley_splat.png
```

Imports read 8- and 16-bit PNG; TIFF of 8, 16 or 32-bit integers or 32 or 64-bit floats,
greyscale or colour (the 32-bit float greyscale Gaea and World Machine write among them); EXR;
and RAW (`.r16`, `.r32`), resampled onto the whole grid or a region of it. Exports write the
heights as PNG, RAW, EXR or 32-bit float TIFF and the splat weights as two RGBA PNGs, for round
trips with Gaea, World Machine and World Creator.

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

The terrain panel shows the stack (each layer shown or hidden, its opacity and blend, moved,
removed or selected for sculpting; new layers of every kind; collapse and rebuild), the
generator's nodes on a small canvas with the selected node's settings, its seed and a live GPU
preview of any node, and the scatter's layers with their samplers and the scene's objects to
keep clear of. Edits are undone in the file and applied as one step of the scene. The brush is
drawn on the ground as a ring (a decal, on the Full tier) as well as its outline.

The MCP server has `terrain.layers`, `terrain.generate`, `terrain.rules` and `terrain.scatter`.

## Committing a graph instead of tiles

A terrain whose manifest has a stack and the tiles' hashes, but no tiles, is built when it is
cooked, and by a loose player when it loads, each checked against the hashes (a mismatch says to
run `ackee terrain build`). The highlands sample commits its graph, rivers, road, rules and
scatter this way; see [the samples](samples.md#highlands).

## Not yet

Drawing runtime scatter layers and prop placement by the cook are not built
(ADR 0088).
