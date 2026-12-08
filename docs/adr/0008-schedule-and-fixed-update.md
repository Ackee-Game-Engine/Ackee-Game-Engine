# ADR 0008: A staged schedule with a fixed-rate update and opt-in render interpolation

- **Status:** Accepted; the single-threaded schedule superseded by [ADR 0034](0034-parallel-schedule.md)
- **Date:** 2026-09-13

## Context
Until Phase 6 an `App` was a list of closures run in insertion order. Gameplay ran as one function, `game::game_frame`: input replay, physics with its own fixed-step accumulator, then scripts with the frame's delta.

Networking (prediction and re-simulation), ragdolls and powered joints need gameplay code that runs at the simulation rate. So do deterministic replays at varying frame rates. Physics also needs to be one system among others rather than a hidden sub-loop.

Some systems must run before or after engine systems without knowing their position in a list. Rendering at a frame rate different from the simulation rate needs interpolation.

Two constraints limit what can change:
- Existing games, replays and C++/Rust parity reports must not change.
- The engine is single-threaded, and will stay so until the multi-threaded scheduler on the roadmap. *(Superseded: [ADR 0034](0034-parallel-schedule.md) is that scheduler. Stages now run systems that have declared what they touch beside one another. The stage's serial order — the one this ADR describes — is still what the stage means, and `ACKEE_THREADS=1` still runs exactly it.)*

## Decision
- **Stages.** A frame runs `PreUpdate`, then `FixedUpdate` zero or more times, then `Update`, then `PostUpdate`; rendering follows. `ackee_engine::schedule::Schedule` owns the systems, and both the `App` and the editor's play mode run one.
- **Fixed rate.**
  - A `FixedTime` resource in `ackee_core` accumulates each frame's (clamped) delta and runs `FixedUpdate` once per whole step: 60 Hz by default, at most 8 steps per frame.
  - It counts ticks and exposes `alpha()`.
  - It lives in `ackee_core` so the renderer can read it without depending on the engine.
- **Ordering.**
  - Systems can be labelled and declare `before`/`after` constraints within their stage.
  - Otherwise they keep insertion order: a depth-first sort in insertion order places each system right after the systems it must follow.
  - Cycles panic with the systems involved. `App::add_system` still means "Update, in order".
- **Per-system change ticks.**
  - Before each system the schedule sets the world's last change tick to that system's previous run, and advances the tick afterwards (see ADR 0010).
  - The world's command queue is applied at the end of every stage.
- **Gameplay systems.** `game::add_game_systems` registers labelled systems (`game::labels`):
  - **PreUpdate:** input replay; physics frame start (clears contact events).
  - **FixedUpdate:** interpolation snapshot; script `on_fixed_tick`; one physics step (`Physics::step_fixed`).
  - **Update:** scripts (`on_begin_play` / `on_tick`, module hot reload); engine requests; animation and particles; UI images; asset hot reload.
  - **PostUpdate:** transform propagation (ADR 0009).
  - *Update (2026-09-15): later phases added labelled systems to the same stages (see `game::labels`): terrain streaming and foliage and net receive/interpolate in `PreUpdate`; net input, fixed-step animation, ragdoll drive, terrain colliders, ragdoll read-back and net tick in `FixedUpdate`; net ids and scene hot reload in `Update`; net send and net smooth in `PostUpdate`.*
- **Scripts.**
  - `on_fixed_tick` comes through the first ABI extension table (ADR 0011).
  - It only runs for objects that have begun play, and `on_begin_play` still comes with the first frame update. Rust cannot tell whether a trait method was overridden, so every Rust component exports the callback. If a fixed tick also started play, every existing game would begin play before physics instead of after.
- **Interpolation is opt-in.**
  - An `Interpolated` component records the entity's world transform at the start of every fixed step. The renderer draws `previous.lerp(current, alpha)`.
  - It is not the default because interpolation trails the simulation by up to one step. A camera that follows an interpolated body from `Update` code would then be ahead of the body it follows and jitter.

## Consequences
- **Good:** with a frame time equal to the fixed step (replays, headless runs, CI), a frame is exactly one physics step followed by the scripts, as before. Reports, saves and C++/Rust parity are unchanged.
- **Good:** gameplay can run at a fixed rate in both languages, and engine and game systems can be ordered by name.
- **Good:** physics no longer hides its own accumulator in the frame; `Physics::step` remains for code that drives physics itself.
- **Cost:** with no fixed step in a frame (a very short frame), physics doesn't sync that frame; new bodies appear on the next step. `move_character` still syncs on demand.
- **Cost:** input "pressed this frame" is visible to every fixed step of that frame.
- **Not done:** parallel system execution and run conditions.
