# Materials: a gem that pulses

The third-person template's gems are a flat green template material with a constant glow. Give
them a material graph and the glow breathes. Make the game first:

```bash
target/debug/ackee new my_gems --template third_person --lang rust --dir ..
```

## Today's gem

`assets/materials/gem.material.ron` is a template: a base colour, a roughness and an `emissive`
that never changes. The `Gem` prefab names it. A graph (`*.matgraph.ron`) can stand in for it
without touching the prefab ([Material graphs](../rendering.md#material-graphs)).

## A graph for the glow

In the editor, **New Graph > Material Graph** in the Content panel's `materials` folder writes
a graph with its `Surface` node; name it `gem_pulse` and open it. Or write
`assets/materials/gem_pulse.matgraph.ron` by hand. The nodes:

- a **Vector Parameter** `Color` (0.2, 0.9, 0.5) into the `Surface`'s `BaseColor`, and a
  **Scalar** 0.15 into `Roughness`;
- **Time** (`Seconds`) times a **Scalar Parameter** `Pace` (3), through **Sin**, times 0.35,
  plus 0.65: a pulse that swings between 0.3 and 1;
- a **Vector Parameter** `Glow` (0.3, 1.6, 0.8) times that pulse, into `Emissive`.

```ron
(
    version: 1,
    kind: Material,
    event_graphs: [(
        name: "Material",
        nodes: [
            (id: 1, key: "material.Surface", pos: (1100.0, 0.0)),
            (id: 2, key: "material.VectorParameter", pos: (0.0, -200.0), settings: {"default": [0.2, 0.9, 0.5, 1.0], "name": "Color"}),
            (id: 3, key: "material.Scalar", pos: (800.0, 300.0), settings: {"value": 0.15}),
            (id: 4, key: "material.Time", pos: (0.0, 200.0)),
            (id: 5, key: "material.ScalarParameter", pos: (0.0, 340.0), settings: {"default": 3.0, "name": "Pace"}),
            (id: 6, key: "material.Multiply", pos: (220.0, 260.0)),
            (id: 7, key: "material.Sin", pos: (440.0, 260.0)),
            (id: 8, key: "material.Multiply", pos: (660.0, 260.0), pins: {"B": 0.35}),
            (id: 9, key: "material.Add", pos: (660.0, 120.0), pins: {"B": 0.65}),
            (id: 10, key: "material.VectorParameter", pos: (660.0, -40.0), settings: {"default": [0.3, 1.6, 0.8, 1.0], "name": "Glow"}),
            (id: 11, key: "material.Multiply", pos: (880.0, 0.0)),
        ],
        links: [
            (from: (4, "Seconds"), to: (6, "A")),
            (from: (5, "Out"), to: (6, "B")),
            (from: (6, "Out"), to: (7, "X")),
            (from: (7, "Out"), to: (8, "A")),
            (from: (8, "Out"), to: (9, "A")),
            (from: (10, "RGB"), to: (11, "A")),
            (from: (9, "Out"), to: (11, "B")),
            (from: (2, "RGB"), to: (1, "BaseColor")),
            (from: (3, "Out"), to: (1, "Roughness")),
            (from: (11, "Out"), to: (1, "Emissive")),
        ],
    )],
)
```

The graph panel shows whether it compiles for each tier and previews it on a sphere. It
compiles for both: the graph uses no texture, so it is as cheap on the Downlevel tier as on the
Full one.

## Use it

Replace the whole of `assets/materials/gem.material.ron` with an instance of the graph:

```ron
(
    parent: Some("materials/gem_pulse.matgraph.ron"),
)
```

The template's own fields (`base_color`, `emissive`...) are ignored once there is a `parent`, so
they go. Run the game and collect the gems under the light. An instance can override any
parameter by name, so the same graph can pulse faster or in another colour:

```ron
(
    parent: Some("materials/gem_pulse.matgraph.ron"),
    parameters: { "Pace": Scalar(6.0), "Glow": Vector((1.6, 0.3, 0.3, 1.0)) },
)
```

`Time` is the fixed-step clock, so the replay the template's tests play pulses the same way
every run.

## Things to try

- Set the pace from gameplay: swap the Scalar Parameter for a **Global Parameter** and call
  `ctx.set_material_parameter("gem_pace", [4.0; 4])`.
- Read `samples/dissolve_assets` (a dissolve cut out by noise) and `samples/panning_water_assets`
  (two panned normal maps and a Fresnel): both are graphs with instances.
