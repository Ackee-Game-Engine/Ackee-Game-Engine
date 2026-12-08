# ADR 0099: Synths are graph assets run as one voice, block by block, and the report renders them offline

- **Status:** Accepted (Phase 64)
- **Date:** 2026-10-09

## Context

Phase 64 asked for procedural audio in the manner of Unreal's MetaSounds:

- a sound graph asset with oscillators, noise, sample and granular players, envelopes, Phase 40's
  filters and effects, mixers, delays, a step sequencer and a clock locked to the music;
- triggers and parameters set from gameplay;
- each graph rendered offline, byte-identically for a seed, and played live on kira's thread;
- a vehicle's engine that sounds the same driven from C++ and from Rust, and a CPU budget per
  voice.

Earlier phases kept audio out of the determinism checks. Each run reports the sounds it started,
but never the samples it played, because the device's rate, buffer size and timing differ from
machine to machine.

## Decision

### The graph is the graph asset, with its own kind

A synth is a `GraphAsset` with `kind: Synth`, so the graph editor, its undo, its search and its
file handling apply unchanged. The node set is a table of its own (`registry/synth.rs`). Every
pin is an `F32` signal, and in a synth graph only synth nodes resolve. The validator holds a
synth graph to one event graph, no variables, functions or macros, and exactly one Output, and
compiling one checks types and cycles but produces no bytecode. A synth never runs in the
script VM. `ackee_synth` builds a `Program` from the asset: the nodes that reach the Output, in
topological order, each reading the slots its inputs are linked to.

### One voice, 64-sample blocks, events at block starts

A `Voice` runs a `Program` block by block. Each node processes 64 samples before the next node
runs, so a node's state stays in cache and the per-sample cost is a loop with no dispatch. Events
from gameplay (set, trigger, stop) are applied at the start of the next block. That makes their
timing a function of the block, not of when the audio thread wakes. Offline, events are given
with a frame number and applied at the start of the block holding it.

Every source of difference is fixed:

- oscillators use a polynomial sine, not the platform's `sin`;
- noise is a SplitMix generator seeded per voice;
- band-limited edges use PolyBLEP;
- filters, reverb and compressor are Phase 40's, which were already written for determinism.

Rendering the same program at the same rate, with the same seed and events, gives the same
bytes.

### The report renders the synth again, offline, from the log

The live voice cannot be part of the report: the device's rate and the moment each event
reaches the audio thread differ between machines. The engine therefore records each call
against the fixed tick it was made on. At the end of a run, it renders each synth offline from
its start to the end at 48 kHz, applying each event at the frame of its tick, and hashes the
samples. The hash is a function of the gameplay calls and their ticks only, so it is the same on
any machine, with or without an audio device. The parity check compares it between C++ and Rust,
so a module that drives the engine differently in one language fails the check.

This costs one offline render per synth when the report is made. For a run of minutes, that is
a few hundred milliseconds of synthesis per synth. That is acceptable for tests and replays,
and players never make a report.

### Live playback: a custom kira sound

`ackee_audio` gains `Command::Custom`, which plays any boxed kira `Sound` on a bus. A synth's
`SynthSound` builds its voice on the first buffer, once the device's rate is known. It drains a
channel of events at the start of each buffer, renders the buffer and applies the gain and pan
the game thread worked out for its position. A Clock that follows the music reads a
`MusicClock` that the music's sound writes once per buffer: the track's position and tempo,
read by the synth on the same thread.

## Consequences

- A synth sounds as its offline render does, but the live playback is not held to it bit for
  bit. A live voice runs at the device's rate, and an event reaches it at the next buffer, not
  at its tick. The report, the tests and the parity check use the offline render.
- A synth's events are quantised to 64 samples (1.3 ms at 48 kHz): fine for gameplay control,
  not for sample-accurate sequencing from the game. Sample-accurate rhythm belongs in the graph:
  a Clock and a Sequencer.
- The node set is fixed in the engine. A sound designer cannot write a node in WGSL or a module,
  and a node that a game needs is added to the table.
- One voice per synth: a polyphonic instrument is several synths, or several generators mixed
  in one graph.

## Addendum: the music's clock, and the same bytes on every platform (2026-10-10)

An audit found that a Clock following the music never ticked offline: the fixed tempo an offline
render was given said "beat 0" on every block. A tempo source is now asked where the music is at
a block's first sample, given the voice's sample count and rate (`TempoSource::now(sample,
rate)`), so a source that keeps no time of its own (`FixedTempo`, which can start part way into
the music) counts it from the voice's samples, and the live `MusicClock` ignores them.

The report's render no longer runs a music-locked clock at its own tempo. The engine writes down
each music request against its tick (`MusicLog`), and the render follows a `RecordedTempo` built
from it the way the live music lands tracks: at once with nothing playing, otherwise on the
playing track's next beat or bar line, the track replaced or stopped heard until its fade ends. The live music starts a
track when the audio thread reaches the request, up to a buffer after its tick; the report holds
the tick.

"The same bytes" held per platform only: the filters and the semitone ratio used the platform's
`sin_cos`, `exp`, `exp2` and `powf`. They, and the rest of Phase 40's DSP the nodes reuse, now
take `libm`'s, which is written from operations IEEE 754 rounds identically everywhere (ADR
0078's addendum). A test pins the hash of the shipped engine's drive, so a platform that rounded
differently would fail it.

## Addendum: synths in the audio debugger, and control buses (Phase 83, 2026-10-26)

[ADR 0108](0108-the-mix-desk.md)'s audio debugger lists a synth as a voice from its `synth` line
(the record notes it when the engine does), until its stop, with this ADR's measured 2.38 ms a
second of audio as its cost. Phase 83's control buses follow the rule this ADR set for synths: a
value is a function of the fixed tick and the gameplay calls made on ticks, never of the audio
thread's timing, so what the report says is what any run hears. Routing a control bus to a synth
parameter is left for ABI 1.51, which will let gameplay name both. *Update 2026-12-08:* ABI 1.51
did not add it. A control bus moves buses and voices only; gameplay can read one
(`audio_control_get`) and set a synth's parameter (`synth_set`) itself.
