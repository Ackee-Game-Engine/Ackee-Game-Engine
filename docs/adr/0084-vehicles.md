# ADR 0084: Vehicles solved inside the physics step, with their state in the snapshot

- **Status:** Accepted (Phase 46)
- **Date:** 2026-10-08

## Context

Unity, Unreal and Godot all ship a vehicle. Phase 46 asked for a `Vehicle` component -- wheels as
ray or shape casts with suspension, friction curves, steering, an engine torque curve, gears and
brakes -- on the fixed step and inside physics snapshots, so a networked vehicle predicts and
rewinds like a character, and replays to the same physics hash.

## Decision

### Our own wheel solver, not rapier's controller

rapier 0.35 has `DynamicRayCastVehicleController`, but it casts rays only, has one friction
coefficient rather than a curve, and leaves engine, gears and the sign conventions to the
caller. `ackee_physics::vehicle` is a few hundred lines that do what the phase asked: a ray or a
sphere cast per wheel (`Physics::raycast_layers` / `shape_cast`, the chassis excluded), a
spring and damper per kilogram of chassis, a slip-angle friction curve inside a friction circle
that keeps cornering grip first, an automatic gearbox over a torque curve, and a
`roll_influence` that raises where the tyre pushes towards the centre of mass. Its forces are
impulses on the chassis before rapier's step, so collisions, joints and the solver are rapier's
as for any body.

### Input at sync, state in the physics

Gameplay writes a `VehicleInput` on the component. The physics copies it at `sync`, which every
step and every predicting client's re-simulation call, and keeps the vehicle's own state --
gear, revs, steering, each wheel's suspension and turn -- in a record beside the body records.
That record is cloned into `PhysicsSnapshot` and restored with it, folded into `world_hash`,
and written back to the component after each step for gameplay to read. Vehicles are solved in
entity order, and a world without vehicles hashes exactly as before.

### The report hashes vehicles

`GameReport::vehicles` hashes each named vehicle's chassis pose, velocities and state, so a
replayed drive (the buggy sample's parity row) is checked as tightly as the physics steps it.
Left out of the JSON when there are none, so every older report compares unchanged.

## Consequences

- A predicted vehicle needs the client's `predict_world`: its chassis is a dynamic body, which
  only the physics snapshot rewinds.
- No pitch control reaches gameplay, so the sample's engine sound changes in volume, not
  pitch; a pitch call is a later ABI's.
- Not in this phase: tank tracks, motorbikes' lean and a drivetrain with differentials and
  clutch; the solver's shape leaves room for them.
