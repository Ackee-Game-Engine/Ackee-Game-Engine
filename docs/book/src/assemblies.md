# Things built from parts

An entity with an `assembly` is built from parts, each from a file, on the places that other parts have. A car is one, and so is a rifle with a scope, a ship with its turrets or an oven. What the parts come to is numbers and curves by name. Some of those names are the engine's, for engines and vehicles; all others are the game's own.

## Parts

A part is a `*.part.ron`:

```ron
(
    name: "Big engine",
    kind: "engine",            // the game's word for what it is
    fits: ["long block"],      // what else a place may ask for
    mass: 150.0, centre: (0.0, 0.1, 0.0),
    prefab: "prefabs/big_engine.ron",
    places: [
        (name: "turbo", takes: ["turbo"], at: (0.6, 0.2, 0.0), rotation: (0.0, 90.0, 0.0)),
        (name: "exhaust", takes: ["exhaust"], needed: true),
    ],
    values: {"engine.bore": Set(0.086), "engine.boost": Add(0.2), "price": Add(1900.0)},
    curves: {"engine.airflow": Times([(0.0, 1.0), (7000.0, 1.1)])},
    files: {"rear.tyre": "tyres/slick.tyre.ron"},
    tunes: {"engine.ignition": (-20.0, 5.0)},
    wear: Some((by: Work, life: 40.0, heat: 3.0, knock: 1.0,
        worn: {"engine.output": Times(0.85)}, failed: {"engine.output": Times(0.0)})),
)
```

Every part changes the numbers it names: the last `Set` counts, what is `Add`ed is added to that, and then it is multiplied by each `Times`. The order the parts were put on in does not matter.

An entity has its parts in a scene, by themselves or from a `*.assembly.ron`:

```ron
assembly: Some((
    parts: [
        (part: "parts/frame.part.ron"),                       // the first one is at no place
        (place: "engine", part: "parts/big_engine.part.ron"),
        (place: "engine/turbo", part: "parts/turbo.part.ron", wear: 0.3),
    ],
    tuning: [(name: "front.camber", value: -1.5)],
)),
```

A part with a `prefab` is an entity below the one it is on, for as long as it is on. Saves keep the list of parts and not those entities. On a [rigid body](physics.md) the parts' mass and its centre are the body's.

## Changing them while it runs

| Call | |
|---|---|
| `assembly_fit`, `assembly_take` | Put a part at a place, and take one off with what is on it |
| `assembly_places`, `assembly_place`, `assembly_place_text` | The places, taken and free, what each takes and what is on it |
| `assembly_values`, `assembly_value` | What its numbers come to, and how far each may be tuned |
| `assembly_tune`, `assembly_tune_curve`, `assembly_untune` | Tune a number or a curve, and give it back to the parts |
| `assembly_set_wear` | Mend a part, or break it |
| `assembly_validate` | Hold it against limits |
| `assembly_sample` | Ask what it would do, as a curve |
| `assembly_export`, `assembly_import`, `assembly_load`, `assembly_hash` | Its text, a file of the game's, and a number that names it |

What may be tuned is what a part on it says in `tunes`, between the least and the most there. A game can give a number's bounds to a part that a player has to buy first.

`assembly_sample(entity, "engine.torque", input, 50)` is fifty points for a graph, without driving anywhere. It knows `engine.torque`, `engine.power`, `engine.boost`, `engine.knock` and `engine.fuel` by revolutions a minute, and `vehicle.force`, `vehicle.drag`, `vehicle.down_front` and `vehicle.down_rear` by metres a second. Any other name is one of the assembly's own curves.

Two assemblies with the same parts and tuning have the same `assembly_hash`, however worn they are, so a server can hold everybody to one. Assemblies are not replicated by themselves. Send the text of `assembly_export`, `assembly_import` it at the other end, and have the server call `assembly_validate`.

## Limits

A `*.limits.ron` says what a game allows, and there can be many: one for the street, one for each class.

```ron
(
    needs: ["frame", "engine"],           // kinds it must have
    kinds: [], parts: [], not: ["parts/prototype/"],
    most: {"turbo": 1},
    values: {"mass": (350.0, 900.0), "engine.peak_power": (0.0, 110000.0), "price": (0.0, 3000.0)},
)
```

`assembly_validate` answers everything that is wrong, a line each, with the place it is at: ``engine/turbo: no `turbo` is allowed``. Without limits it says only what no assembly may be: a needed place that is empty, a part where it does not fit, a file that is missing.

## Engines

Parts that name numbers starting `engine.` make an engine. Its torque is worked out from how much air it takes in, how far that is squeezed and what burns in it:

| `engine.` | |
|---|---|
| `cylinders`, `bore`, `stroke`, `strokes` | How many, metres, and 2 or 4 strokes |
| `compression`, `octane` | How far it squeezes, and how much of that its fuel bears before it knocks |
| `boost`, `boost_rpm`, `charge_cooling` | Bar over the air about it, from where it is there, and the share of the heat of that taken out |
| `restriction`, `friction`, `efficiency`, `output` | What the intake and exhaust keep out, and times an ordinary engine's |
| `idle`, `limit`, `inertia` | Revolutions a minute, and kilogram square metres |
| `heat_capacity`, `cooling`, `cooling_by_speed`, `max_heat` | How fast it warms, how well it cools, and how warm it may be |

Its curves, by revolutions a minute, are `engine.airflow`, `engine.mixture` (below 1 is rich), `engine.ignition` (degrees from the best place for the spark) and `engine.boost_shape`. An `engine.torque` curve is taken as it is, in place of all of this: an electric motor has one. `engine.peak_torque`, `engine.peak_power` and the revolutions of both are there to read.

The query term `EngineModel` shows it running, on a [vehicle](vehicles.md) or not. Without a vehicle a system writes `rpm` and `throttle`, and a boat, a generator or a plane has an engine.

## Vehicles

On a vehicle with [`dynamics`](vehicles.md#dynamics) the engine drives it, and parts set the rest up in real units. `front.`, `rear.`, `axles.` and `axle1.` on name an axle's `pressure`, `camber`, `toe`, `spring`, `bump`, `rebound`, `bar`, `ride_height`, `preload` and the like; `vehicle.` has `gear1` to `gear8`, `final_drive`, `brake_torque`, `brake_bias`, `steer_ratio`, `drag`, `down_front`, `wing1` and more. The file `front.tyre` is an axle's tyre. What no part names is as the scene has it, and comes back when the part is off.

The query term `VehicleSetup` has the numbers a garage changes most, for every vehicle with `dynamics`. A system may write them. Where parts set the vehicle up, a number takes only as far as they let it be tuned.

## Wear

A part with `wear` lasts its `life`: hours, hours of hard work, or kilometres, as `by` says. Heat, knock and too many revolutions wear it faster. As it wears its `worn` changes come in by degrees, and when it fails its `failed` ones do, and `parts.Failed` is raised on the assembly with the number of the place. This is the [rule](data-and-systems.md) `parts.wear`. Switch it off and nothing wears, or write another.

## Liveries

A `livery` paints an entity's mesh. It works for anything with one, built from parts or not:

```ron
livery: Some((
    size: 1024,
    paint: (color: (0.05, 0.16, 0.5), metallic: 0.2, roughness: 0.3, clearcoat: 1.0),
    layers: [
        (image: "liveries/number7.png", way: Through, at: (0.0, 0.2, 0.0), rotation: (0.0, 90.0, 0.0), size: (0.5, 0.5, 2.0)),
        (shape: Disc, color: (0.9, 0.9, 0.9, 1.0), at: (0.0, 0.6, -0.8), rotation: (-90.0, 0.0, 0.0), size: (0.4, 0.4, 0.3)),
    ],
)),
```

or from a `*.livery.ron` with `file`. A `Projected` layer is put onto what is in its box and faces its +Z. A `Through` one is on the far side as well, turned so that it reads the right way there. A `Flat` one goes by the mesh's texture coordinates. `livery_layer_set`, `livery_set_paint` and the other `livery_` calls change one while it runs, and `livery_export` gives its text to save or send.

A livery is painted into one picture, so the mesh needs texture coordinates that use each place once. Materials that are graphs keep their look, and a level of detail with a material of its own keeps that. Painting happens when a livery changes, and costs nothing after: see [the numbers](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md). Ten layers over a whole mesh take about 20 ms at a `size` of 512 and 50 ms at 1024, so paint at 512 while a player drags a decal about.

`samples/assembly_rust` and `samples/assembly_cpp` build, tune and wear out a cart, and paint a shell.
