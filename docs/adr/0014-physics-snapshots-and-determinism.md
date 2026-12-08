# ADR 0014: Physics snapshots and opt-in cross-platform determinism

- **Status:** Accepted
- **Date:** 2026-09-13

## Context
Later phases rewind and replay the simulation:
- **Phase 9:** predicted clients restore the last acknowledged state and re-simulate up to 16
  ticks.
- **Phase 8:** ragdoll tests snapshot mid-fall and compare.
- **Lockstep-style games** need two machines to reach the same state from the same inputs.

That takes two things. The engine must be able to copy and restore the rapier state
exactly, and floating point must behave the same on every platform when a game asks for it.
rapier offers the second through its `enhanced-determinism` feature (software `libm` math,
no SIMD differences), which makes the simulation slower.

## Decision
- **`Physics::snapshot(&World)` / `Physics::restore(&mut World, &PhysicsSnapshot)`.**
  - A snapshot is a full copy of the rapier state that shapes future steps: bodies,
    colliders, impulse and multibody joints, broad phase, narrow phase (contact caches and
    warm-start impulses), islands, gravity and integration parameters.
  - It also holds Ackee's entity-to-handle maps, the fixed-step accumulator, and the
    `Transform`s of simulated entities, so a restore also puts the ECS back.
  - The pipeline and CCD solver are workspaces; restore creates fresh ones.
  - Entities despawned after the snapshot are dropped at the next sync. Physics entities
    spawned after it are added again at their current transforms. Gameplay code that
    rewinds owns the rest of the world state.
- **`Physics::world_hash()`** is FNV-1a over each body's entity bits, translation, rotation
  and linear and angular velocity, by their exact float bits, in entity order. It is stable
  across platforms and Rust versions (unlike `DefaultHasher`).
- **`deterministic` cargo feature.** `ackee_physics`, `ackee_engine` and `ackee_player` each
  forward it to `rapier3d/enhanced-determinism`, and `ackee_physics::DETERMINISTIC` reports it.
  - It is a build-time choice: the player binary either has it or not.
  - Projects ask for it with `[physics] deterministic = true` in `ackee.toml`.
  - `ackee run` passes `--require-deterministic` for those projects, and the player refuses
    to start without the feature.
  - `ackee package` asks the player for its features (`ackee_player --build-features`) and
    refuses to package with a player that lacks it.
- **Tests.** `crates/ackee_physics/tests/determinism.rs` builds a pile of boxes and balls, a
  slope, and a character pushing into them.
  - Snapshot at tick 300, run to 600, restore, run to 600 again: the hashes are equal, and
    equal to a fresh run.
  - With `deterministic`, the hash after 3600 ticks equals a reference value in the test, in
    debug and release builds. `scripts/ci-local.sh determinism` runs it and writes the hash to
    `target/ci-local/determinism-hash.txt` for comparison across machines.

## Consequences
- **Good:** rewinding is one call each way, and re-simulation is bit-exact on the same build.
- **Good:** determinism is opt-in, so games that don't need it keep rapier's faster math.
- **Cost:** snapshots are full copies, fine for small worlds and rewinding a few ticks.
  Networking will send its own compact state (Phase 9) rather than these.
- **Cost:** a deterministic game needs a separately built player.
- **Not yet verified:**
  - The reference hash has only been computed on Windows (x86-64, MSVC). Linux and macOS runs
    must match it before the cross-platform claim holds. The test fails loudly if they don't.
  - `ackee_physics` on wasm32 is not yet checked. *Update: `scripts/ci-local.sh wasm-check` now
    runs `cargo check --target wasm32-unknown-unknown -p ackee_physics --features deterministic`;
    the reference hash itself was then only computed on x86-64 Windows. Update 2026-12-08: hosted
    CI (`.github/workflows/ci.yml`) also checks it on Ubuntu.*
