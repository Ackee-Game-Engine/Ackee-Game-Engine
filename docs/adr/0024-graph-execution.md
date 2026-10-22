# ADR 0024: Graph execution: compiler and bytecode

- **Status:** Accepted
- **Date:** 2026-09-15

## Context
Graphs (ADR 0023) run inside the engine as gameplay code next to C++ and Rust. They need an
execution model that:
- **behaves like Unreal's Blueprints** where designers expect it to: execution wires run impure nodes
  in order, pure nodes compute values when something needs them, loops and Sequences run a
  chain and come back, Delay suspends an event, and a node can read what another node left
  behind earlier;
- **costs little per event** (the Phase 10 target is at most 10× a native Rust component for
  event dispatch) without a JIT, and also runs on the web;
- **reports mistakes before running** at the node and pin that caused them;
- **stays parity-friendly:** the same graph in a Rust host and a C++ host must compute the same
  floats as the equivalent C++ and Rust components.

## Decision
- **Three stages.** `ackee_graph::compile` flattens each body (resolving nodes, expanding
  macros in place), types it, then generates register bytecode. Each stage stops on errors;
  diagnostics carry a section, node and pin, and nodes from macros name the instance node and
  their id inside the macro.
- **Macros are expanded, not called.** A macro instance is replaced by a copy of the macro's
  nodes with fresh ids. Links into and out of the instance join the macro's entry and exit
  tunnels directly, and a value set on an unconnected macro input goes to every node that
  reads it. Expansion is depth-limited (16) and a macro reaching itself is an error.
- **Typing is explicit.** Every value pin gets a concrete type. Wildcards take the type of what
  feeds them, and only if nothing does, of what they feed. Links between different types need
  an implicit conversion: integer widening, integers and `f32` to wider floats, `asset` to
  `string`, enums to `i32`. Anything else is an error; narrowing is an explicit `convert.*`
  node.
- **Event graphs are ubergraphs.** One body per event graph, with an entry point per event.
  Its registers belong to the instance and persist between events, as Unreal does. That is what
  lets a Delay's continuation or a later event read an output an earlier event produced, and it
  is where node state (Gate open, DoOnce done, FlipFlop side) lives. Functions get a fresh
  frame per call, with parameters and locals in registers.
- **Registers, not a stack.** Every value output pin has a register. Instructions read
  `Operand`s (a register or a constant from the graph's pool) and write registers. A register
  VM needs no stack juggling for multi-output nodes, and is what the debugger's "last value on
  each pin" reads.
- **Pure nodes are evaluated per impure node.** Before an impure node runs, the pure nodes its
  inputs depend on are evaluated in dependency order, each once for that run. A pure node shared
  by two inputs of one node runs once; used by two impure nodes, it runs for each (a While
  loop's condition runs every iteration). Cycles among pure nodes have no order and are errors.
- **Execution wires are jumps.** Each execution input of a node is compiled once; other paths
  jump to it. Nodes that run a chain and come back (Sequence outputs, loop bodies, Tween's
  Update) use `CallLocal`, and a chain whose wire ends `Ret`urns to its caller, or ends the event
  or call. Latent nodes compile to `WaitSeconds` / `WaitTick`, which the VM suspends on, keeping
  the event's program counter and local call stack.
- **Loops are bounded.** While counts iterations (`LoopGuard`, `max_iterations` setting, 100,000
  by default). The VM adds the 1,000,000-instruction budget per event.
- **Never-running nodes are found at compile time.** An impure node no execution wire reaches is
  a warning, or an error when a node that does run reads its output (the value would silently
  be a default).
- **Math is named, not inlined.** Math instructions carry the operation and operand kind; the VM
  implements each with the operation order of glam and the C++ SDK, so results match native
  components bit for bit on the same machine.
- **The bytecode is data.** `CompiledGraph` holds variables with defaults, bodies (register types,
  instructions, one `Origin` per instruction), event entries, a constant pool and a name pool.
  `disassemble` prints it, which the compiler tests compare.

## The VM (Phase 10d)
- **Values.** `Value` holds numbers, vectors, rotations, colors, entities and enums inline and
  shares text, arrays, structs and matrices behind `Arc`, so a register is 24 bytes and copying
  between registers never copies contents.
- **Program and instance.** A `Program` is a compiled graph with its constants converted and
  its register defaults ready; an `Instance` is one component: variables, the registers of each
  event graph, and suspended events. An event graph's registers move into the running frame and
  back, so every register access is one indexed read.
- **Hosts.** Everything outside the graph (engine functions, component functions and fields,
  function libraries) goes through the `Host` trait, with entity bits and 0 for the graph's own
  entity. The crate stays independent of the script host, and tests use recording hosts.
- **Waiting.** `WaitSeconds` and `WaitTick` suspend the frame (program counter and local call
  stack) with a resume condition on the instance clock; `tick` advances the clock and resumes
  in suspension order. An event that reaches a wait the same event is already suspended at ends
  there, which is Unreal's Delay behaviour and keeps a retriggered Tween from doubling.
- **Failures.** Each `fire`, `call` and resumption gets 1,000,000 instructions. Running out, a
  While loop's cap, nesting past 256 calls, an array index out of range, integer division by
  zero and host errors end that event with a `RuntimeError` naming the node; what it did so far
  stays, and the instance keeps working. Nothing in the VM panics on any compiled graph (the
  random-graph tests run every graph that compiles).
- **Networking.** `Net` instructions ask the host for authority, local control and the server
  role; `CallRpc` hands an RPC to the host, which says whether it also runs here (then the VM
  runs the graph's own function or event). The host's defaults are standalone play, so a graph
  runs the same without a session. `notify_replicated` runs a variable's notify function and
  its RepNotify events when a client receives a new value.
- **Math.** glam's operations (and its operation order) for vectors, rotations and matrices;
  wrapping integers; Rust `as` conversions (floats saturate into integers, NaN becomes 0).
- **Speed.** A two-operand numeric fast path, no allocation on math instructions, and unused
  Set outputs not copied. The dispatch bench runs a 12-instruction Tick in about 105 ns on the
  development machine. A switch interpreter pays a few nanoseconds per instruction; if the
  engine-level comparison needs more, superinstructions for common pure chains are the next
  step (still no JIT).

## Consequences
- **Good:** the compiler is testable on its own (disassembly snapshots), and everything a graph
  does wrong structurally is reported before it runs.
- **Good:** register bytecode over a small operand enum is simple to interpret quickly and needs
  nothing platform-specific.
- **Cost:** pure nodes re-run for every consumer run, as in Unreal; a costly pure call feeding
  many nodes should be cached in a variable or local.
- **Cost:** shared ubergraph registers mean an output read before its node ran this event holds
  the value from an earlier one. That matches Blueprints, but is surprising; the error for
  never-running producers catches the worst case.
- **Cost:** a macro used many times grows the body (no sharing); functions are the tool for
  reuse.
- **Not yet:** a cargo-fuzz target; for now the loader and compiler run seeded random graphs and
  random file edits in the test suite (`ACKEE_GRAPH_FUZZ_ITERATIONS` runs longer). (Done in 10k;
  see the addendum.)

## Addendum: fuzzing and dispatch cost (Phase 10k)
- **Fuzz targets in the crate.** `ackee_graph::fuzzing` holds the targets, like
  `ackee_net::fuzzing`: `graph_load` takes graph text, `graph_build` takes bytes that choose a
  graph from the registry's catalog (so libFuzzer's mutations reach the compiler and VM, which
  text rarely does). Both write the asset, read it back and require the same text, compile it
  against a fixture registry, and run whatever compiles: every event with a host that refuses
  everything and one that obliges, every function, ticks, and again with a breakpoint at every
  node, stepping over, into and out. `tests/robustness.rs` runs them from fixed seeds in every
  test run and for `ACKEE_FUZZ_SECONDS` from `scripts/fuzz.sh`; `crates/ackee_graph/fuzz` has
  the libFuzzer binaries. Inputs are capped at 16 KiB.
- **Expansion is budgeted.** A macro that instances another several times, repeated a dozen
  levels deep, asks for billions of nodes from a few kilobytes. Expanding a body may read and
  copy at most `MAX_EXPANSION` (50,000) nodes, counting every macro body read, so the work is
  bounded however the macros nest; the first instance past the budget gets one error.
- **Ids never overflow.** `GraphBody::next_id` takes the lowest free id when the highest is
  `u32::MAX`, and expansion hands out ids that skip the ones in use, wrapping.
- **The budget is 10× a native component, through the host.** `crates/ackee_script_host/
  benches/dispatch.rs` updates the bench graph and the same component written with the Rust SDK
  (linked into the bench) on 1,000 entities each, so both pay for the host's per-component work.
  It measured 404 against 14.5 ns at first. What closed the gap:
  - the host finds lifecycle events once per type, borrows names instead of copying them,
    compares variables with their fields in place and reads only the ones that changed, and
    writes scalars back directly;
  - the VM keeps the instructions graphs spend their time in (copies, variable loads and
    stores, two-operand math, jumps, local calls and returns) in a small loop that reads
    operands without cloning them, with every other instruction in a separate function;
    builds an event's frame in place and swaps the event graph's registers in and out; keeps
    error construction out of line; and returns at once from a tick with nothing waiting.
  The VM alone went from about 117 to 62 ns for the bench's Tick event, and through the host the
  graph costs 8.3–9.1× the native component with 1,000 entities; with 10,000 it reaches
  9.9–10.2×, since a graph object's state is spread over several allocations (`docs/perf.md`).
  Superinstructions and registers stored beside the variables are the next steps if needed.
  Keeping the program counter in a local variable made the loop slower and was dropped.

## Addendum: Phase 38e

- **Superinstructions were built, measured and taken out.** `LoadVarMath`, `MathStoreVar` and
  `MathJump`, the three commonest fusable pairs in the samples (`cargo run -p ackee_script_host
  --example instruction_pairs`: LoadVar→Math 17 and 15, Math→Math 16, Math→JumpIfNot 12,
  Math→StoreVar 8 over six graphs), were made by `Program::new` from the compiled code wherever
  the second of the pair could only be reached from the first (`compile::landings`, which stays).
  On the VM bench they made the Tick event slower, 103–125 ns against 89–90 ns without them:
  every arm added to the dispatch `match` moves the loop's hot code apart, and the bench's event
  runs too few pairs for the saved dispatches to pay for that. Wrapping `run_frame` to time a
  debugged event cost about 9 ns the same way, so the debugger's timing and data-breakpoint work
  moved to cold `#[inline(never)]` functions called beside it. With both, the event costs
  88.4–89.0 ns, what Phase 37 measured on the same machine; Phase 38 adds no speed-up.
- **Pure nodes of constants are computed when compiled**, with the VM's own maths, and their
  registers start at the result. Caching other pure nodes per event run was not done: a pure
  node reading a variable, a component or the world can see a different value after any impure
  node, and every consumer is one, so a cache would change what graphs compute; for pure nodes
  of event parameters alone, the flag a cache needs costs about what the node does.
- **Stale registers are cleared**: an event graph's pure outputs holding strings, arrays or
  structs are reset when an event ends with no other run of that graph under way, waiting or
  paused, so a large old value isn't kept alive. Pure nodes run again before anything reads
  them, so no graph can tell.

## Addendum: the audit of Phases 36-67 (2026-10-10)

- **A suspended latent engine call is cancelled when its instance goes.** A latent node's work
  can outlive its polls: `move_to` keeps the path it walks in a world resource, keyed by the
  handle its start answered, and only its poll, on arriving or failing, forgot it. An instance
  dropped mid-walk (its entity despawned, its component removed, its module hot reloaded or
  unloaded) took its suspended run with it, so nothing ever polled again and the entry stayed
  for the rest of the run. `vm::waiting_natives` now reads, from an instance's suspended runs,
  each latent engine call it waits on and the arguments its poll takes (the instruction a
  latent node resumes at is its poll, so no new metadata is compiled). The script host takes
  them when it frees a graph object (`graph::destruct`, which the ECS's drop of a despawned
  entity's component also reaches, where no callback context exists) and leaves them on the
  type's runtime; it cancels them through each call's `#cancel` engine function -- the one a
  behaviour tree's abort already called -- at the start of every update and fixed update, and
  at once after its own despawns, removals, reloads and unloads. Calls without a cancel
  (`preload`, `wait_for_animation_event`) simply stop being polled, as before. Neither
  `Completed` nor `Failed` runs for an instance that went.
