# ADR 0157: Engine components as query data

- **Status:** Accepted
- **Date:** 2026-12-05
- **Builds on:** [ADR 0156](0156-rules.md) (rules), Phase 26's module systems (ABI 1.52),
  Phase 67a's `CrowdAgent` term

## Context

A module system's query hands out columns in place, so every component it names needs a C
layout that can't change between engine versions. Only `Transform`, `GlobalTransform`,
`Parent` and `CrowdAgent` had one. Everything else a game wants to drive from systems, such as
a body's velocity, lights and cameras, was reachable only one entity at a time through calls.
The engine's own components can't simply be frozen:

- their Rust layouts change as features are added;
- some hold handles and options;
- a body's velocity lives inside the physics engine, not the ECS.

## Decision

**Data components beside engine components.** For each engine component gameplay should
query, the engine keeps a `#[repr(C)]` *data* component of its runtime values:

| Term | Size | Source |
|---|---|---|
| `Velocity` | 24 | the physics body of a `RigidBody` |
| `PointLight` | 32 | `PointLight` |
| `SpotLight` | 44 | `SpotLight` |
| `DirectionalLight` | 40 | `DirectionalLight` |
| `Camera` | 16 | `Camera` |

Rules keep them in step (each can be switched off):

- `engine data.pull` (pre-update) copies lights and cameras out.
- `engine data.apply` (post-update) writes back those that differ, checked first.
- `engine data.velocity in` (fixed update, before `physics`) and `engine data.velocity out`
  (after it) do the same for velocities, so a write made in the update reaches the next step.

Each copy remembers what it last copied out. Only the fields that differ from that were written by
a system, and only they go back, so a body a behaviour pushed or a light it dimmed during the
frame keeps the change. (As first committed, the copy was compared with the source itself, which
undid those changes.) A write made after the frame's apply, or after the step's `velocity in`,
lands at the next one. A module system that goes before `physics` also goes before `velocity in`.

**Schemas.** Every engine term has a schema: its size, version (1), flags and fields, each
with an `ACKEE_PROPERTY_*` type and offset. A layout is frozen once published; a different one
would get a new name. ABI 1.57 adds `engine_component_count`, `engine_component_name`,
`component_schema` and `component_field` (which copies the field's name into a buffer, so
the host promises no pointer lifetimes).

**Names.** A module's own data component wins over an engine term of the same name, in a
query and for a data handle. `engine.Name` always means the engine's, and the SDKs use
those names. Before this change an engine term always won, so a module that already had its
own `Velocity` would have been given the engine's.

## Consequences

- A city's street lights, a fleet's velocities and a camera's field of view are systems over
  queries, with no per-entity calls.
- Not yet terms: mesh and material, audio sources, collision layers and the character
  controller. Each follows the same pattern later. `Removed<T>` moved to phase 3, where
  triggers give a system the entities that lost a component.
- While fixing the sample, a parallel layer was found pairing its systems with views in two
  different orders when the layer wasn't in insertion order. It's fixed, with a test.
