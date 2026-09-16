# ADR 0009: A transform hierarchy that leaves flat scenes untouched

- **Status:** Accepted
- **Date:** 2026-09-13

## Context
Every entity's `Transform` was in world space and scenes were flat lists. Ragdolls (bodies following bones), compound colliders, attached props, cameras on rigs and editor parenting all need parent/child relationships.

Adding a hierarchy is risky in this engine. Iteration order follows archetype creation order, and several things depend on that order:
- which camera and light the renderer finds first;
- the order sprites with equal layer and depth are drawn;
- the order scripts of one type tick.

If every entity gained a `GlobalTransform`, all archetypes would change. Games would still behave the same in C++ and Rust, but differently from before.

## Decision
- **Components.** `Parent(Entity)` and `Children(Vec<Entity>)` in `ackee_scene::hierarchy`; `Transform` is relative to the parent, or to the world without one.
- **`GlobalTransform` only in hierarchies.**
  - Only entities that have a parent or children carry a `GlobalTransform`. `propagate_transforms` recomputes it in `PostUpdate`, parents first.
  - `set_parent` adds and removes these components as relationships change.
  - Entities outside hierarchies keep exactly the components they had.
- **World transforms on demand.** `world_transform(world, entity)` composes through the parents at any time. For an entity without a parent it returns its `Transform` exactly, so root entities produce bit-identical results everywhere.
- **Composition.**
  - Translation, rotation and scale compose separately, like the transforms themselves: `parent.mul_transform(child)`, inverted by `relative`. Non-uniform scale on a rotated parent therefore doesn't shear children, as in most game engines.
  - Rendering uses `GlobalTransform` when present and the local `Transform` otherwise.
- **Physics.** Bodies simulate in world space. A parented body is created from its world transform, and written back as the local transform that puts it at the simulated pose. Collider offsets and compound bodies come in Phase 8. *Update: compound bodies are built through the hierarchy: an entity with a `Collider` but no `RigidBody` adds its shape to the nearest ancestor body at its offset from it (`ackee_physics`).*
- **Scripting (ABI 1.3).**
  - `get_transform` / `set_transform` keep world-space meaning, so existing modules keep working unchanged.
  - New calls: `get_local_transform`, `set_local_transform`, `get_parent`, `set_parent` (with keep-world-transform), `child_count`, `child_at`.
  - Despawning through the script host despawns descendants too: children first, each getting `on_end_play`.
- **Scene files.** Scene files may nest `children` inside an entity; their transforms are local. Flat files are unchanged, so no version bump or migration is needed.

## Consequences
- **Good:** existing scenes, replays, reports and screenshots are unchanged, and parity between languages holds.
- **Good:** parenting works from both SDKs, in physics and in rendering.
- **Cost:** `world_transform` walks the parent chain (depth-proportional). That is fine for gameplay queries; the renderer uses the propagated `GlobalTransform`.
- **Cost:** code that despawns with `World::despawn` directly leaves children with a dead parent. They are treated as roots; use `hierarchy::detach` or the script host.
- **Not done:** the editor's tree view, multi-selection and drag-to-reparent are still to come in Phase 6. Until then the editor shows top-level entities. *Update (Phase 6b, 2026-09-13): done; the editor hierarchy panel (`ackee_editor::hierarchy`) has multi-selection and drag-to-reparent (`Editor::reparent`).*
