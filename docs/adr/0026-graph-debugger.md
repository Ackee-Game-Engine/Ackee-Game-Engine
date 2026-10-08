# ADR 0026: The graph debugger

- **Status:** Accepted
- **Date:** 2026-09-15

## Context
Visual scripts need a debugger to be usable for real gameplay: breakpoints that stop play in
the editor, stepping over, into and out of the graph's functions, the call stack, the values on
pins, and which nodes ran recently. Breakpoints are a user's working state, not part of the
graph, so they must not be saved in the asset.

The VM (ADR 0024) ran the graph's own calls (functions and custom events it calls itself) by
recursion in Rust: an event could suspend at a latent node, but only as the outermost frame.
Stopping in the middle of a function called from an event was impossible, and nothing
recorded where each node's code starts or which register holds each pin.

A game can't really be frozen in the middle of a script callback: the engine's update loop, the
other components in the frame, and (in the editor) the user interface all run on one thread.

## Decision
- **The compiler records debug information.** Every compiled body lists its *stops* (the first
  instruction of each impure node's code, before its pure inputs are evaluated) and its *pins*
  (the register holding each value output of a top-level node). `Program` turns the stops into
  a per-instruction table.
- **The VM keeps an explicit call stack.** A run is a stack of frames: calls to the graph's own
  functions and custom events push a frame, returns pop it and write the outputs into the
  caller's registers. An event graph's registers still live in the instance between runs and
  move into whichever frame runs that graph, going back whenever it stops running. A custom
  event that reaches a latent node suspends alone and its caller continues, as before. Runs
  that call nothing (most events) skip the stack entirely.
- **Debugging is per instance and off by default.** `Instance::debugger_mut` turns it on.
  A debugged instance records every node that starts in a bounded trace (the execution path
  over recent frames). At a stop with a breakpoint, or one a pending step asks for, the run
  *pauses*: all its frames are kept (their event graph registers returned), and the run returns
  to whoever started it, as a latent suspension would. `vm::resume` continues it with
  `Continue`, `Over` (next node at the same depth or shallower), `Into` (next node) or `Out`
  (next node in a caller). `vm::paused_stack` gives the call stack, `vm::pin_value` a pin's
  last value (from the paused frames for functions, from the persistent registers for event
  graphs).
- **Some runs can't pause.** A function the host calls waits for outputs, and an instance
  holds one paused run at a time; stops reached there are counted as missed and the run goes
  on.
- **Pausing pauses play, not the frame.** In the script host a pause returns control to the
  dispatch loop, so the rest of the frame (other components, physics, rendering) finishes. The
  editor then sets play to paused; nothing else runs until the user continues or steps, and
  `ScriptHost::resume_graph` resumes the run inside a callback context like an update would.
  Continuing returns play to running; a step that finishes the event leaves play paused.
- **Breakpoints live in the user file.** The editor keeps them per graph component type,
  section and node in `<project>/.ackee/user.ron` (ignored by Git), applies them to the play
  world's graph instances when play starts and to instances spawned later, and can restrict
  debugging to one entity's components.

## Consequences
- **Good:** stepping works through the graph's own functions and custom events, and the same
  stop table later drives the graph editor's breakpoint markers and execution highlighting.
- **Good:** a paused instance stays consistent: the world never sees a half-finished callback,
  and other components keep their order.
- **Cost:** the frame stack makes event dispatch about 12% slower when not debugging
  (`benches/dispatch.rs`: 117 against 104 ns per event on the development machine, measured
  back to back).
- **Limit:** while a run is paused, the rest of its frame has already happened, so a component
  updated after the paused one saw the world without the paused event's remaining work. The
  debugger can't stop inside a graph function another component (or the engine) called.

## Addendum: Phase 38d

- **Breakpoints carry options.** A `Breakpoint` has an optional `Condition` and `HitCount`, and
  counts its hits (only while the condition holds). A condition is a small expression language
  (`vm/condition.rs`) computed with the VM's own `math` entry, so it answers what the nodes
  would; names are variables, a function's or event graph's value outputs by pin name, or
  `#id.Pin`. A condition that can't be computed stops the run with
  `StopReason::ConditionError`, rather than being ignored. Re-setting an unchanged breakpoint
  keeps its hits, since the editor re-applies breakpoints every frame.
- **Data breakpoints** are per variable slot, checked on `StoreVar` only while debugging (one
  branch on a local already in the loop). The stop is between instructions, after the write;
  `paused_stack` names the writing node, and `resume` doesn't skip the next node's stop.
- **Runs the host waits on stop through a handler.** The limit above stands for pausing — a
  caller in C++ or Rust needs the outputs now — so a `BreakHandler` is called at the stop with a
  `SyncStop` (place, reason, pin values, variables) and answers a `StepMode`, which the run then
  follows. Tools and tests step through such calls; the editor's handler records the stop
  (listed as a held stop in the Debugger panel) and continues, since the editor's frame can't
  block on the user.
- **Profiling** times each node from its start to the next node's start, with `web_time`
  (wasm-safe); off, it costs nothing beyond the existing debugging check.
