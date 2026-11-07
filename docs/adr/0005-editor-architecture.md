# ADR 0005: The editor edits scene documents; the world is a view of them

- **Status:** Accepted
- **Date:** 2026-09-13

## Context
Phase 4 adds an editor with a viewport, hierarchy, inspector, content browser, undo/redo and play-in-editor. Scenes are RON files (Phase 3) whose entities may be prefab instances with overrides, and whose gameplay components come from C++ or Rust modules that only the engine can reflect. The editor must never save what play mode did, must undo everything it changes, and must keep prefab instances as instances.

The only immediate-mode UI stack that works with our renderer (wgpu 30) is egui 0.36 (with egui_dock and transform-gizmo-egui), which needs Rust 1.95–1.96. The runtime and SDKs support Rust 1.89.

## Decision
- **The scene document is the source of truth.** The editor holds the `SceneFile` as loaded. Every change is an `Edit` (replace, insert, remove or move an entity; environment; globals) with before and after values, applied to the document and recorded in a `History` (command pattern). Consecutive edits with the same merge key, like the frames of a gizmo drag, merge into one undo step until the interaction ends.
- **The world mirrors the document entity by entity.** After each edit the affected entity is updated in place when only its transform or gameplay properties changed (so script objects keep their identity), and respawned otherwise. The viewport, picking and the inspector read the world; nothing writes to it except through edits.
- **Prefab instances stay instances.** The inspector edits an entity's resolved description; the editor turns that back into overrides by comparing with the prefab (`prefab::instance_overrides`). Fields equal to the prefab are inherited; what the prefab defines cannot be removed from an instance.
- **Play-in-editor uses a copy.** Play spawns a fresh copy of the document and runs the same per-frame gameplay as the player (the systems of `game::add_game_systems`, see ADR 0008). Stop discards that world and respawns the document. Edits while playing change only the running game.
- **Gameplay properties come from reflection.** The inspector lists a component's properties through the script host, for C++ and Rust modules alike, and stores edits as property literals in the scene.
- **Two crates.** `ackee_editor_core` holds all editor logic without UI (documents, history, sync, picking, the scene camera, asset classification, builds, play mode) and builds on Rust 1.89 with the runtime; it is tested headless against the real demo. `ackee_editor` is the egui front end and requires Rust 1.96. CI checks the 1.89 workspace without the editor and the editor on 1.96.
- **The renderer draws into a texture the UI shows.** `Renderer::offscreen` shares a device with the window's UI surface, `render_world_with_camera` renders from the editor camera (which is not an entity), and egui displays the target texture. The same path renders the editor headless for screenshots and tests.

## Consequences
- **Good:** undo covers everything, saving writes exactly the document, and play mode cannot leak into scenes.
- **Good:** editor behavior is unit- and integration-tested without a window, including C++/Rust property parity.
- **Good:** game developers keep the Rust 1.89 minimum; only people building the editor from source need 1.96.
- **Cost:** a respawn per structural edit (materials are freed with the entity, so repeated edits don't leak GPU memory).
- **Cost:** scenes saved by the editor are re-serialized; comments in hand-written scene files are not preserved. Default values are omitted to keep files readable.
- **Limits for now:** single selection; flat hierarchy (the scene format has no parenting yet); the editor grid is drawn without depth testing. *Update (Phase 6b, 2026-09-13): multi-selection, a hierarchy tree and drag-to-reparent (`Editor::reparent`) came with ADR 0009.*

## Addendum: one Rust minimum (Phase 10j)
The engine's minimum Rust is now 1.96 everywhere: the runtime, the SDK, samples, `ackee new`
templates and the module loader (which rejects modules built by an older rustc) share the
editor's toolchain floor. CI's MSRV job builds, lints and tests the whole workspace on 1.96,
and the separate editor-on-1.96 job is gone. `ackee_editor_core` still has no UI dependency;
the split is about keeping editor logic testable headless, not about toolchains.
*Update (2026-11-07):* the one minimum is now Rust 1.97.1, for the renderer's `wesl` (Phase 92,
ADR 0124); the loader still accepts modules built by 1.96.
