# Vehicles

Phase 46 puts wheels on the physics. An entity with a `vehicle` section and a dynamic body is
a chassis: each fixed step, inside the physics step and before rapier's solver, every wheel
finds the ground, its spring and damper hold the chassis up, and its tyre drives, brakes and
grips. The [buggy sample](samples.md#buggy) drives one on the island.

```ron
(
    name: Some("Buggy"),
    rigid_body: Some((mass: Some(600.0))),
    collider: Some((shape: Cuboid(half_extents: (0.85, 0.3, 1.5)))),
    vehicle: Some((
        wheels: [
            (position: (-0.85, -0.15, -1.15), radius: 0.4, steered: true, driven: false, cast: Sphere),
            (position: (0.85, -0.15, -1.15), radius: 0.4, steered: true, driven: false, cast: Sphere),
            (position: (-0.85, -0.15, 1.15), radius: 0.4, driven: true, handbrake: true, cast: Sphere),
            (position: (0.85, -0.15, 1.15), radius: 0.4, driven: true, handbrake: true, cast: Sphere),
        ],
        gears: [3.0, 2.0, 1.45, 1.1, 0.88],
        max_steer_degrees: 30.0,
    )),
)
```

## Wheels

| Field | Meaning |
| --- | --- |
| `position` | Where the suspension is mounted, in the chassis's space (forward is -Z) |
| `radius`, `rest_length`, `travel` | The wheel, and the suspension's length at rest and how far it moves either way |
| `stiffness`, `compression_damping`, `relaxation_damping` | Per kilogram of chassis: the spring, and the damper compressing and stretching |
| `grip`, `peak_slip`, `slide_grip` | The friction curve: grip rises with the slip angle to `grip` at `peak_slip` (radians), then falls to `grip × slide_grip` once sliding |
| `steered`, `driven`, `handbrake` | Turned by the steering, pushed by the engine, held by the handbrake |
| `cast` | `Ray` (cheap, right on smooth ground) or `Sphere` (rides over kerbs, rocks and a height field's seams) |

The tyre's forces stay inside its friction circle, cornering first: what grip is left after
holding the line goes to driving and braking, as a car with ABS keeps steering. They push at a
point raised towards the centre of mass by `roll_influence` (1 at the ground, 0 at the centre
of mass), which is how much a game's cars lean and tip.

## Engine and gears

`engine.torque_curve` is `(rpm, newton-metres)` points between `idle_rpm` and `max_rpm` (a rev
limiter). Engine speed follows the driven wheels through the gear and `final_drive`; the
automatic gearbox changes up at `shift_up_rpm` and down at `shift_down_rpm`. Forward throttle
drives (selecting first from neutral or reverse once nearly stopped); backward throttle brakes
while rolling forward and selects reverse from rest. `brake_force` and `handbrake_force` are
newtons at each wheel; `max_steer_degrees` and `steer_speed` shape the steering.

## Driving it

```rust
fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, _step: f32) {
    let me = ctx.entity();
    ctx.set_vehicle_input(me, VehicleInput {
        throttle: ctx.axis("Throttle"),
        brake: 0.0,
        steer: ctx.axis("Steer"),
        handbrake: ctx.action_down("Handbrake"),
    });
}
```

`vehicle_state` gives the gear, revs, forward speed, steering and how many wheels touch the
ground; `vehicle_wheel` gives each wheel's pose for drawing it, and its slip, load and whether
it skids, for its sounds.

## Dynamics

ABI 1.66 ([ADR 0167](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0167-vehicle-dynamics.md)). With `dynamics` the same vehicle has tyres, brakes, a drive and wings that are given in physical units:

```ron
vehicle: Some((
    dynamics: Some((
        substeps: 16,
        axles: [
            (wheels: [0, 1], tyre: "road.tyre.ron", pressure: 220.0, spring: 32000.0, bar: 12000.0, camber: -1.5),
            (wheels: [2, 3], tyre: "road.tyre.ron", drive_share: 1.0, differential: (kind: Limited)),
        ],
        drivetrain: (gearbox: Sequential, shift_time: 0.08),
        brakes: (torque: 7000.0, bias: 0.6),
        aero: (down_front: 0.4, down_rear: 0.6, surfaces: [(name: "wing", angle: 6.0, most: 15.0, down: 0.06, drag: 0.01)]),
        aids: (traction: 1.0, antilock: 1.0),
        damage: Some(()),
    )),
)),
```

Everything has a default, so `dynamics: Some(())` is a car that drives. How far its wheels are, how far they turn, its engine's `torque_curve` and its `gears` are still those above; `grip`, the springs, the brake forces and `roll_influence` are not used. The inspector explains each field.

| Part | What it does |
|---|---|
| `axles` | Springs, dampers, bump stops, an anti-roll bar, ride height, camber, toe, tyres and a differential for a pair of wheels. `drive_share` says how much of the engine goes there, so any layout is possible |
| `drivetrain` | The gearbox: `Automatic`, `Sequential` (gears are asked for) or `Manual` (and the clutch is the driver's). The engine has a speed of its own and keeps itself from stalling |
| `brakes` | Torque, its `bias` to the front, and how they warm, cool and fade |
| `aero` | Drag and downforce, and how ride height, pitch and yaw change them. Each of `surfaces` is a wing whose angle can be set |
| `aids` | `traction`, `antilock` and `stability`, each a share from 0 (off) to 1 |
| `damage` | Impacts and overuse harm its wheels, air, engine and gearbox. Without it nothing does |
| `substeps` | How often it is solved in each step of the physics, up to 1000 times a second in all |

A step takes 12 µs for a car at 8 substeps and 16 µs at 16 on an Apple M2, besides the casts.

### Tyres

A `*.tyre.ron` says what a tyre is:

```ron
// soft.tyre.ron
(grip_along: 1.35, grip_across: 1.3, best_heat: 80.0, life: 20.0)
```

Its grip falls as more weight is on it, when it is colder or warmer than `best_heat`, when it is blown up too hard or too soft, and as it wears. Sliding warms and wears it. Driving, braking and turning share one grip. `ackee package` checks the file.

### What it drives on

A physics material may say what it is like to drive on:

```ron
// gravel.physmat.ron
(friction: 0.6, surface: Some((grip: 0.6, wet_grip: 0.9, rolling: 2.0, roughness: 0.02, bump_length: 1.5)))
```

It counts for a collider with that `material`, and on terrain for the layers in `layer_materials`. What is wet is the [weather's](weather.md) to say.

### Driving it

`set_vehicle_input` works as before. `vehicle_set_controls` has the clutch, the gear and a handbrake by degrees too:

```rust
ctx.vehicle_set_controls(car, VehicleControls { throttle: 0.8, gear: Some(3), ..Default::default() });
let pull = ctx.vehicle_steering_force(car); // newton-metres, for a steering wheel that pushes back
if ctx.vehicle_tyre(car, 0).is_some_and(|tyre| tyre.wear > 0.8) {
    ctx.vehicle_set_tyre(car, None, "hard.tyre.ron"); // all four
}
```

```cpp
vehicle_set_controls(car, {.throttle = 0.8f, .gear = 3});
const float pull = vehicle_steering_force(car);
if (const auto tyre = vehicle_tyre(car, 0); tyre && tyre->wear > 0.8f) {
    vehicle_set_tyre(car, std::nullopt, "hard.tyre.ron");
}
```

| Call | |
|---|---|
| `vehicle_tyre`, `vehicle_tyre_set_condition` | A wheel's heat, pressure, wear, forces and slip; and setting the first three |
| `vehicle_set_tyre` | New tyres from a file |
| `vehicle_set_aero_surface` | The angle of a wing |
| `vehicle_set_substeps` | How finely it is solved |

A vehicle that was just spawned from a prefab is one from the next step on; until then these answer `false`.

Systems read and write the query terms [`Drivetrain`, `VehicleAids` and `VehicleDamage`](data-and-systems.md#the-engines-own-data): setting the harm to 0 is a repair. An impact that harms raises `vehicle.Damaged` on the vehicle. A save keeps how warm, worn and harmed it is.

The query term `VehicleSetup` has its springs, pressures, gears and wings in real units for a system to change, and [parts](assemblies.md) can set all of it up.

### Replacing a part of it

Its step is three [rules](data-and-systems.md), which a game can switch off or replace:

| Rule | Without it |
|---|---|
| `vehicle.input` | No automatic gears, clutch or aids: the vehicle has just the controls it is given |
| `vehicle.solve` | Nothing holds vehicles up or moves them: a system of yours does |
| `vehicle.wear` | Tyres and brakes stay as warm and as worn as they are, and impacts do no harm |

## Driving lines and drivers

A driving line is the quickest way along a route: where to be, how fast, and where to brake. Give an entity the middle of a route and how far its edges are:

```ron
(name: Some("Loop"), driving_line: Some((closed: true, grip: 0.9, points: [
    (at: (60.0, 0.0, -22.0), left: 5.0, right: 5.0), (at: (60.0, 0.0, 22.0), left: 5.0, right: 5.0), // ...
]))),
(name: Some("Van"), vehicle: Some((dynamics: Some(()))), driver_agent: Some((line: "Loop", skill: 0.7))),
```

or `driving_line_set` and `driver_agent_set` while playing. `driving_line_at` answers the place, the speed and whether it speeds up or brakes so many metres along; `driving_line_nearest` says how far along somebody is and how far off the line. Places are absolute.

A driver works the pedals of a vehicle along a line. They keep behind, pull out and pass others, and stop where there is no way round. `skill` is how near to the line's speeds they come, `aggression` how close they go to others, `mistakes` how often they get it wrong, and `seed` makes those theirs. The rule is `vehicle.drivers`, the query terms are `DrivingLine` and `DriverAgent`, and a vehicle without `dynamics` can be driven too. For traffic in a town, [lanes](gameplay-api.md) cost far less.

## Dents

Any entity can dent, a vehicle or not:

```ron
deformable: Some((
    harmless: 1.5, give: 0.03, radius: 0.7, deepest: 0.35,
    parts: [
        (name: "Shell", holds: 0.0),                // dents with it and never comes off
        (name: "Bumper", holds: 4.0, mass: 9.0),    // comes off as a body of its own
        (name: "Screen", holds: 3.0, glass: true),  // breaks
    ],
)),
```

An impact that changes its speed by more than `harmless` metres a second pushes its mesh in, `give` metres for each one past that. `parts` are entities below it. A part near enough adds up what it is given, and at `holds` it comes off or breaks. Dents show on glTF meshes, spheres, capsules and planes; a mesh bends where it has corners, so give a flat panel a few. Skinned, virtual and runtime meshes do not dent, and what collides keeps its shape.

`deform.Dent` and `deform.PartOff` are raised on it, and the query term is `DeformableMesh`. `deform_dent` and `deform_part_off` do by hand what an impact does, and `deform_repair` undoes all of it. A save keeps the dents. On a client of a networked game impacts do not dent: send the server's events on and call `deform_dent` there.

`samples/vehicle_dynamics_rust` and `samples/vehicle_dynamics_cpp` have three drivers on a line and a car that meets a wall.

## Networked vehicles

A vehicle's input is taken when the physics syncs, which is also what a predicting client's
re-simulation calls, and its state (gear, revs, steering, each wheel's suspension and turn)
lives in the physics, so it is inside a physics snapshot and in the world hash. A car a client
owns with `replicated: Some((predict: Owner))`, driven from networked axes in
`on_fixed_tick` and with the client's `predict_world` on, predicts and rewinds as a character
does. Game reports hash every named vehicle.
