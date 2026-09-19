# ADR 0042: What a script should see when an engine call panics

- **Status:** Proposed — the reporting below is in the tree; the question in [Open question](#open-question) is not settled
- **Date:** 2026-09-19

## Context

A script calls the engine through the C ABI of [ADR 0001](0001-c-abi-over-cxx.md). The stack during a tick is:

```
engine   ScriptHost::dispatch
  →      [extern "C"]  the module's tick          ← engine into module
           module code (a Rust dylib, or C++)
  →        [extern "C"]  host_set_transform, …    ← module into engine
             engine code                          ← a panic here
```

**Unwinding is not available at that innermost frame.** A panic would have to cross two `extern "C"` boundaries to reach any handler the engine owns, and since Rust 1.81 — well below the workspace's `rust-version = "1.96"` — `extern "C"` carries an abort-on-unwind shim, so the process would die on the spot with no cleanup and no save. For a C++ module it would also mean unwinding a Rust panic through C++ frames. Catching the panic at the boundary where it happens is therefore not a style choice; it is the only option that keeps the process alive. `with_host_inner` in `crates/ackee_script_host/src/api.rs:398` has always done so, and every engine call routes through it bar two: `host_world_id`, which needs no world and catches identically, and `host_log`.

The cost of that catch is not the problem. Table-based unwinding puts the whole price in the panic path: measured inside a module dylib on this hardware, a call wrapped in `catch_unwind(AssertUnwindSafe(…))` costs 0.01 ns more than the same call without it, and `benchmark_native_dispatch_breakdown` prices the entire crossing — the ABI hop, the guard and the host's checks — at under a nanosecond over an empty tick. Removing the guard would buy nothing and cost the process.

What the catch *did* do until recently was stay silent. A panicking call returned the default it was given — `ACKEE_ERROR`, `false`, an identity transform — and the script carried on as though the call had merely failed. An engine bug looked like a script bug, or like nothing at all. Since `d0588b0` the panic is recorded with the type whose callback was running and the message it carried (`HostState::record_panic`, `api.rs:243`), merged from parallel workers alongside the existing refusals, and logged once at error level after the pass (`lib.rs:1174`) — once, because a call that panics panics every frame.

`host_log` keeps a silent catch on purpose (`api.rs:467`): it has no host pointer to record against, and reporting a panic in the logger through the logger is a loop.

## Open question

**Reporting the panic did not change what the script sees, and that is the part still open.** The call returns its default, the tick finishes, and the frame goes on.

The concern is not the return value on its own. It is that `AssertUnwindSafe` is an assertion, not a proof. A panic inside a handler can leave the `World` part-way through a mutation — an entity moved between archetypes but not yet recorded, a component written but its change tick not marked — and the engine then keeps ticking every other script against it, renders it, and saves it. The script that made the call is the one instance that receives a signal, in the form of a default value it has no way to distinguish from an ordinary failure.

Four ways this could go:

1. **Return the default and continue** (today). Cheapest, and one bad call never takes the game down. It is also the only option that can hand a corrupted world to the rest of the frame. It matches how refusals already behave in a parallel tick ([ADR 0034](0034-parallel-schedule.md)), though a refusal is a deliberate, audited outcome and a panic is not.
2. **Stop the instance that panicked.** The script's remaining callbacks are skipped for the frame, or it is disabled outright. Contains the damage to one entity, and gives the author something visible. Does nothing about a world already left inconsistent by the panic.
3. **Abandon the pass and mark the world suspect.** Truthful about what is known — after a panic mid-mutation, nothing about the world is trustworthy — and the harshest. Wants a definition of what a suspect world permits: refusing to save is probably right, refusing to render is probably not.
4. **Split by build.** Abort in debug so a panicking handler is impossible to miss during development, continue and report in release so a shipped game survives. Attractive, but it means the behaviour under test is not the behaviour shipped, which is exactly the asymmetry [ADR 0034](0034-parallel-schedule.md) accepted for access checks and no further.

## What would settle it

- **An audit of what can actually panic below `with_host_inner`.** The handlers index slices, walk the hierarchy in `ackee_scene`, and reach into `ackee_ecs`. If the set of reachable panics is small and all of them are pre-mutation argument checks, option 1 is defensible and the honest fix is to turn those into explicit errors. If any handler can panic with the world half-changed, option 1 is a silent-corruption path and the question answers itself.
- **Whether the editor and a shipped game want different answers.** An editor can afford to stop and say so; a shipped game usually cannot. That may make the split in option 4 a policy the host is given rather than a build-time difference.
- **Evidence from practice.** The reporting added in `d0588b0` is the instrument: if these errors never appear in a year of development, the question is theoretical, and if they do, their shape decides it.

## Consequences of leaving it as it is

- A panicking engine call is now loud, so the bug is findable and the decision can be made on evidence rather than in advance. That was the point of doing the reporting first and separately.
- Until it is decided, the engine's guarantee is narrower than it looks: a tick that completes does not mean every engine call in it did what it was asked, only that none of them took the process down.
- `a_panicking_engine_call_returns_its_default_and_is_reported` in `api.rs` pins today's behaviour — the default is returned, the message is recorded once against the running type, and taking the reports clears them. Whichever option is chosen, that test is the one to change first, deliberately.
