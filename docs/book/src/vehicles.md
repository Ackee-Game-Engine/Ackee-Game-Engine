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

## Networked vehicles

A vehicle's input is taken when the physics syncs, which is also what a predicting client's
re-simulation calls, and its state (gear, revs, steering, each wheel's suspension and turn)
lives in the physics, so it is inside a physics snapshot and in the world hash. A car a client
owns with `replicated: Some((predict: Owner))`, driven from networked axes in
`on_fixed_tick` and with the client's `predict_world` on, predicts and rewinds as a character
does. Game reports hash every named vehicle.
