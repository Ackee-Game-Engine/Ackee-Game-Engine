# ADR 0013: Reflected engine components, stable scene ids and binary values

- **Status:** Accepted
- **Date:** 2026-09-13

## Context
After ADR 0012, gameplay components could describe every property, but the engine's own data
couldn't:
- **The inspector** had a hand-written widget for each engine component (material, camera,
  light, rigid body, sprite, particles, ...). Every new field meant new UI code.
- **Gameplay code** could read another component's fields by name, but only gameplay
  components. A camera's field of view or a sprite's color needed a bespoke ABI call.
- **Entity references** (`Entity` properties) couldn't be saved. An `Entity` is an index and a
  generation, which mean nothing in a file.
- **Phase 9 networking** needs compact, deterministic encodings of reflected values.

## Decision
- **`Reflect` for engine types.** `ackee_reflect::Reflect` (`type_desc`, `to_value`, `apply`)
  with `#[derive(Reflect)]` from `ackee_reflect_derive`.
  - Field options: `skip`, `color`, `asset`, `label`, `range`, `step`, `read_only`, `hidden`.
    Doc comments become tooltips.
  - `Option<T>` reflects as an array of zero or one element with the hint `optional`.
    `FieldMeta` gained `label` and `hint` for this; they are host-only and not part of the ABI.
  - The scene descriptions (`MaterialDesc`, `CameraDesc`, `LightDesc`, `RigidBodyDesc`,
    `SpriteDesc`, `ParticlesDesc`, ...) derive it. The inspector draws them with one generic
    `reflected_ui`. Mesh and collider shapes keep custom editors, because they are data-carrying
    enums.
- **Scene files keep their typed sections.** We considered storing engine components by type
  name in `components`, like gameplay components, and decided against it:
  - The typed sections are what people read and write by hand, and serde checks them.
  - Reflection already gives tools uniform access, so the file format doesn't need to change for
    that.
  - A migration would touch every existing scene and sample for no new capability.
- **Engine components by name at runtime.** `EngineComponents` is a world resource listing
  reflected engine components. Each entry has a name, a struct `TypeDesc`, a getter and an
  optional setter.
  - `ackee_scene` registers `Transform` and `Name`. `ackee_engine::engine_components` adds
    `Camera`, `Camera2d`, `DirectionalLight`, `Sprite`, `ParticleEmitter` and `Animator`.
    `RigidBody`, `Collider` and `CharacterController` are read-only, because rapier owns their
    state once they exist. *Update: `PointLight` and `SpotLight`
    (Phase 7e), `Replicated` (Phase 9) and `StreamingSource` (Phase 12) were added since, and
    `Terrain` is read-only like the physics components.*
  - Each runtime component is mirrored by a small reflected struct of the fields that make sense
    at runtime (a camera's field of view in degrees, not the GPU handles).
  - `component_get_field` and `component_set_field` fall back to this registry when no gameplay
    component has the name. So `ctx.field(e, "Transform", "translation")` works in both
    languages with no new ABI. Text read from engine components stays valid until the callbacks
    return.
- **Stable scene ids.** `SceneId(u64)` is a component and `EntityMap` a resource that finds
  entities by id.
  - `EntityDesc::id` is authored. The editor gives every entity an id when it opens a scene, and
    fresh ids to entities it creates or duplicates.
  - Entities without an authored id get a runtime id when spawned: old scenes, children defined
    by a prefab, and entities spawned while playing. Runtime ids start at 2^40, above any
    authored id; saves store them, and loading reserves them so new ones don't collide.
  - All ids stay below 2^53, so scene files write them as plain numbers.
  - A prefab template's own ids are dropped when it is instantiated. They would repeat in every
    instance, so template entities get runtime ids. (The roadmap had proposed
    `hash(instance id, prefab-local id)`. We can add that when something needs lasting
    references into prefab internals.)
- **Entity references in scenes and saves.** An `Entity` property is written as the target's
  scene id (0 for none), at any depth in arrays and structs.
  - `PropertyLiteral::to_value_resolving` and `from_value_resolving` take the id mapping.
  - A reference to an entity later in the file waits in `PendingEntityRefs`. It is set once the
    target spawns, and dropped with a warning at the end of the load if the target never does.
  - Saving drops references to entities that no longer exist, so the component default applies.
  - The editor only stores references to entities with authored ids. Duplicating entities moves
    references between the copies to the copies (`PropertyLiteral::map_entity_ids`).
- **Binary values.** `ackee_reflect::binary` holds:
  - bit packing with varints
  - ranged float quantization, driven by the `quantize(min, max, bits)` field metadata
  - smallest-three quaternions
  - `write_value` / `read_value` for any `PropertyValue` of a known type
  - `schema_hash` over field names, types and quantization

  Floats are written by their bits, and quantization rounds the same way everywhere, so the
  encoding is deterministic across platforms.

## Consequences
- **Good:** new engine component fields show up in the inspector by adding a field and a derive.
- **Good:** Rust and C++ gameplay code reach engine components through the calls they already use
  for gameplay components. The probe transcripts cover it, and match line for line.
- **Good:** entity references survive scene files, saves, duplication and reparenting.
- **Good:** Phase 9 replication can build on `binary` and `schema_hash`, and on `SceneId` for
  level entities.
- **Cost:**
  - Mirror structs repeat the fields they expose and must be kept in step with the runtime
    components.
  - The editor adds ids to older scenes. They show up as a diff on the next save.
- **Not yet:**
  - Lasting ids for prefab-internal entities.
  - Reflected `MeshRenderer` and `SkinnedMeshRenderer`, whose fields are GPU handles.
  - Writable physics components.
