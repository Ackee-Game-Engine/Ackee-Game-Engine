# Procedural: a forest round the clearing

The survival template's clearing has ten pines placed by hand. A **point graph** scatters a
wood round it instead: points over the ground, the clearing cut out, each turned and scaled a
little differently, a pine at each ([Point graphs](../point-graphs.md)). Make the game first:

```bash
target/debug/ackee new my_camp --template survival --lang rust --dir ..
```

## The graph

Write `assets/survival/forest.pcg.ron`:

```ron
// Pines round the clearing: none within thirteen metres of the fire.
(
    seed: 7,
    cell: 16.0,
    nodes: [
        (id: "ground", op: Surface(radius: 3.0)),
        (id: "wood", op: Bounds(min: (-13.0, -5.0, -13.0), max: (13.0, 5.0, 13.0), invert: true), inputs: ["ground"]),
        (id: "turn", op: Transform(yaw: (0.0, 360.0), scale: (0.8, 1.3), tilt: 0.0, offset: (0.0, 0.0, 0.0), jitter: (0.0, 0.0, 0.0)), inputs: ["wood"]),
        (id: "pines", op: Spawn(place: [Prefab("prefabs/pine.ron")]), inputs: ["turn"]),
    ],
)
```

`Surface` puts points over the ground no closer than three metres; `Bounds` with `invert` keeps
the ones outside the box round the fire; `Transform` turns each a random way and scales it
between 0.8 and 1.3; `Spawn` puts the starter pack's pine at each. Every random choice is a hash
of the point, so the same graph and seed make the same wood on every machine. Check it, and see
what it would place over the clearing:

```bash
target/debug/ackee pcg check ../my_camp/assets/survival/forest.pcg.ron
target/debug/ackee pcg run ../my_camp/assets/survival/forest.pcg.ron --area -20,-20,20,20
```

## The volume

A **procedural volume** runs the graph over a box. Add one to `assets/survival.level.ron`:

```ron
(
    name: Some("Forest"),
    procedural: Some((graph: "survival/forest.pcg.ron", half_extents: (20.0, 5.0, 20.0), live: true)),
),
```

Open the game in the editor (`ackee edit ../my_camp`), select **Forest**, and open **Window >
Procedural**: the graph is on a canvas there. **Regenerate** places the pines as the volume's
children; with **Live** on it does so again whenever the graph, the box or the seed changes.
Change the seed and watch the wood change; move one pine by hand and it stays moved through the
next regeneration. Save, and the pines are in the level.

Mark the volume `runtime: true` instead and nothing is stored: the game makes the wood round the
camera as it plays.

The shades walk straight at the fire, so a pine in the way catches one until it slides round.
[Navigation](../navigation.md) is how to make them walk round the trees.
