# ADR 0167: Vehicle dynamics

- **Status:** Accepted
- **Date:** 2027-01-01
- **Builds on:** [ADR 0084](0084-vehicles.md) (vehicles), [ADR 0158](0158-triggers.md) (events), [ADR 0159](0159-rules-in-data.md) (rules in data)

## Context

The vehicles of ADR 0084 are made for games where a car is a means of getting about. Each wheel has a
friction curve, the engine turns as fast as the wheels, and brakes are a force. That is cheap and
forgiving, and it has nothing to say about a tyre that is too cold, a differential, a wing, a brake
that fades or a car that was in an accident. Nor did the engine have anybody who could drive.

## Decision

**`dynamics` is an opt-in on the same vehicle.** A vehicle without it is solved as it was, to the bit.
One with it is solved by `ackee_vehicle`, a crate that knows nothing of rapier or of the world: it is
given a chassis, controls and the ground under each wheel, and answers forces. It can be tested, and
measured, by itself.

**It is solved in many small steps inside one step of the physics.** Tyre forces are stiff: what they
do in a sixtieth of a second they undo in the next. A vehicle takes 8 steps to each of the physics, and
may ask for as many as make 1000 a second. The ground is cast once and is a plane until the next step.

**A tyre follows Pacejka's curves in both directions at once.** The slip along and the slip across are
each measured against where their curve peaks and share one grip. Load, lean, pressure, heat, wear
and the ground then change that grip. What a tyre is stands in a `*.tyre.ron` with physical units.
We chose this over a brush model because numbers for it can be found and fitted.

**Its state is part of the physics.** Heat, wear, gears and harm are in snapshots, so a client can
predict a vehicle and rewind it, and in the world hash of a vehicle that has them. All of its
trigonometry is `libm`'s, so every machine gets the same bits.

**What a surface is like to drive on belongs to its physics material.** A `*.physmat.ron` may have a
`surface`. A terrain names one for each painted layer. Wetness is the weather's.

**Its step is three rules.** `vehicle.input` works the clutch, the gears and the aids; `vehicle.solve`
pushes the chassis; `vehicle.wear` warms, wears and harms. They only say which part the physics does,
because the solving has to happen inside the physics step. A game that switches one off does that part
by its own system.

**A driving line is found, not drawn.** From the middle of a route and its edges the engine finds a
line that bends least within them, and then the most speed each place allows, given what the vehicle
can hold, gain and lose. Drivers, a racing game's guide and a delivery van's hurry are all read from
the same line.

**Drivers use the pedals.** They see where others are and write a `VehicleInput`, the same as a player
does. They have no grip of their own, and a worse driver is one who asks for less and is less exact.

**Dents are kept as dents.** An entity has up to 64 places that were pushed in, not a mesh: that is
small to save and to send, and the picture is made from it. What collides keeps its shape, since a new
collider for each bump costs more than it shows. This is for any entity with a mesh, not for vehicles.

## Consequences

- Seventeen calls are added to the table, and nothing in it changes. The query terms are `Drivetrain`,
  `VehicleAids`, `VehicleDamage`, `DrivingLine`, `DriverAgent` and `DeformableMesh`.
- `friction` and the wheels' `grip` and springs do nothing for a vehicle with `dynamics`: its `axles`
  and `surface` say those.
- Impacts are told from how much a vehicle's speed changed in a step. rapier keeps a contact's last
  impulse while two bodies part, so the impulse alone would count one accident many times.
- Skinned, virtual and runtime meshes are not dented. A mesh is dented where it has corners: a cube's
  eight are too few to see much.
- On a client, dents are not foretold and do not arrive by themselves; a game sends its
  `deform.Dent` events on.
- Calls for a vehicle answer `false` in the step its prefab was spawned in, as its data is there from
  the next one.
