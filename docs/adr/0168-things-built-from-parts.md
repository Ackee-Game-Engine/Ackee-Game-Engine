# ADR 0168: Things built from parts, and liveries

- **Status:** Accepted
- **Date:** 2027-01-01
- **Builds on:** [ADR 0167](0167-vehicle-dynamics.md) (vehicle dynamics), [ADR 0159](0159-rules-in-data.md) (rules in data), [ADR 0165](0165-building-tools-and-players-content.md) (players' content)

## Context

Games let players put things together and change them: a car's engine, a gun's stock, a ship's guns. Each
part has to fit, weigh something, do something and be drawn, and a game has to say what is allowed. Done
in each game's code, that is the same graph, the same tables and the same bugs again. Painting what was
built is the same kind of work.

## Decision

**What a part does is said in named numbers and curves.** A part sets, adds to or multiplies them, and
knows nothing of what reads them. The engine gives meaning to the names `engine.*`, `vehicle.*` and the
axles'; the rest are the game's, and it is the same table for a price or a rate of fire. The alternative,
a section for each system in each part, would need the engine to know every kind of part.

**Parts sit on places, and a place is a path.** `engine/turbo` names one without an id that a file would
have to keep straight. What fits is words that the place takes and the part has.

**An assembly is worked out afresh from its base.** The vehicle as the scene has it is kept, and every
change starts from it, so taking a part off is exact and the order parts were put on in is no matter.
Totals go `Set`, `Add`, `Times`, which is the same for any order of parts.

**Tuning is bounded by parts.** A number may be changed where a part on it says so, and only as far. What
is out of bounds after a part was swapped is brought within them rather than lost.

**Limits are data of their own.** `assembly_validate` is asked; nothing refuses by itself to be built. A
garage wants to show what is wrong with something half done, and one thing may be legal in one race and
not in another. It answers with every problem and where each is.

**The engine's torque is worked out from what it is made of.** Airflow, compression, boost, fuel and
spark give torque by textbook formulas with one share of losses, which puts an ordinary engine where
ordinary engines are. It is a model to tune against, not one of combustion, and a part may give a torque
curve instead. Powers go through `libm`, so every machine gets the same.

**Parts are entities only to be seen.** Each is a prefab below the assembly, made and removed as the
parts change, and not saved.

**A livery is baked on the CPU into a picture of the mesh.** One picture in an ordinary material costs
nothing each frame on either GPU tier, works with ray tracing and needs no pass. Layers are projected in
the mesh's own space, so they cross seams. Painting takes a moment, which is paid only on a change. The
alternative, decals in the renderer, costs each frame by how many there are.

## Consequences

- Twenty-nine calls are added to the table, and nothing in it changes. The query terms are `Assembly`,
  `EngineModel` and `VehicleSetup`, and the event is `parts.Failed`.
- A body can be given a mass and its centre from outside (`BodyMass`), which is in physics snapshots.
- Assemblies and liveries are not replicated by themselves. Their text is small, and a game sends it.
- On a client nothing wears: the server says.
- A livery needs texture coordinates that use each place once, and leaves graph materials alone.
- Files of these kinds are checked by the cook and may be in players' packages. A game whose rules list
  the assets a package may use no longer has `front.spring` taken for a file, unless it has one.
