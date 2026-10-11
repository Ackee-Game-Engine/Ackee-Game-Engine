# ADR 0080: Timelines on the fixed tick, through reflection

- **Status:** Accepted (Phase 42)
- **Date:** 2026-10-08

## Context

Before Phase 42 nothing in the engine could animate a door, a light's intensity or a camera
over time, play a cutscene, or put a one-shot over a running animation graph without replacing
it. Phase 42 asked for property animation (42a), sequences (42b), a sequencer in the editor and
`ackee render --sequence` (42c), montages (42d) and an ABI with both SDKs (42e), with one
standard over all of it: a sequence plays identically in C++, Rust and a graph, down to the
rendered frames.

## Decision

### One clock: the fixed tick

Property clips and sequences move by the fixed step, in exclusive systems after the
interpolation snapshot and before gameplay's fixed tick, so gameplay reads this tick's values
and a replay reproduces them. A key that is a moment (a cut, a clip started, a sound, a burst,
an event) happens on the tick whose step reaches its time, once, in a fixed order of tracks and
keys. Nothing reads a wall clock, so `ackee render --sequence` (60 Hz, like a replay) draws the
same frames every run.

### One way to reach a field: reflection

A track names a component and a field as gameplay code does: engine components through ADR
0013's registry, gameplay components through the script host's reflection (ADR 0012), short or
qualified. Keys are written as scenes write properties (`PropertyLiteral`) and converted with the
field's own type when played, so a clip is checked against what the field is now, not what it
was when the clip was written; a track whose field is gone is skipped with one warning, as a
graph's unknown keys are. Values blend by kind -- numbers and vectors in a line, quaternions
along the sphere, integers rounded -- and step where blending means nothing.

### Restoring is what was read, written back

A sequence with `stop: Restore` reads every field its tracks key, and which cameras are active,
when it starts, and writes them back when it stops at its end or part way. Nothing is
snapshotted that a track does not touch, so restoring is exact for what the sequence changed and
silent about everything else.

### A camera blend is a camera of its own

Blending to a camera spawns a camera that eases from where the frame was drawn from to the
camera cut to, and hands over to it at the end. The renderer is not asked to blend two cameras;
the frame always has one camera, and it is an entity a test can look at.

### Scrubbing is the world's, never the scene's

The sequencer shows a time by writing what the sequence keys into the editor's world, keeping
what it overwrote, and puts it back when scrubbing ends. Scene descriptions, files and the
history are never touched, so scrubbing cannot change what is saved; editing a sequence is an
undo step of its file, as materials and particles are.

### Montages live in the graph's state

A montage plays in a slot node of an animation graph: the pose under the slot is evaluated as it
would have been and the montage's clip is layered over it under the slot's mask. The montage's
clock and blend are kept in the graph's own state beside its machines and clip times, so it is
evaluated, replicated and replayed with the rest of the graph, and the state machine under an
upper-body slot is bit for bit what it would have been without it. Each montage ends with a
result -- completed, interrupted by a second montage in its slot, or stopped -- kept by id for
gameplay and the latent node to ask.

### The ABI reaches the engine through a bridge

The script host answers the 1.28 calls through an `ActionApi` the engine installs, as it answers
the character and weather calls, because the players live in `ackee_engine`, which depends on
the host. A host without it answers as for a game with no sequences. The probes check both
languages against a recording fake of that bridge, so they must make the same calls in the same
order with the same arguments.

## Consequences

- Timelines are as deterministic as the fixed tick and as reflection: a field gameplay changes
  on the same tick as a track is written by whichever runs second, and the order is fixed.
- Restoring covers what tracks key and the active cameras. Moments (a spawned effect, a sound)
  are not undone by `Restore`; they happened.
- Montage state is per graph instance; reloading a graph's file ends its montages without a
  result, which the book notes.

## Amendment (2026-10-10, the audit of Phases 36-67)

- **An event can stop or ask after any playing sequence, its own included.** The tick took the
  whole list of playing sequences out of the world while it moved them, so an event calling
  `sequence_stop` or `sequence_time` found no sequence at all: not its own, and not another.
  Each sequence is now taken out only while it moves, with its handle and the time the tick
  moves it to left where `time` finds them; a stop asked for during the tick is taken at once
  (`time` answers none from then on, and a sequence that stops itself fires nothing after that
  event) and settled at the tick's end, once gameplay code has returned, since `Restore` writes
  module fields through the very host the event is running in.
- **The record of what ended is bounded.** `Sequences::finished` holds the handles that ended
  on the last tick only, and an animation graph keeps the results of its last 64 montages
  (`MONTAGE_RESULTS_KEPT`); a montage asked after once it has been forgotten is `Unknown`.
- **A run caught mid-sequence compares by its values.** The game report carries, while a
  sequence plays, its time and every number its property tracks key (`"sequences"`), left out
  of the report otherwise, so every report from before is unchanged. The demo's opening has a
  parity row of its own captured inside it (`demo_opening`, frame 60), whose screenshot and
  report hold the sun's dimmed intensity in Rust, C++ and the graph.
