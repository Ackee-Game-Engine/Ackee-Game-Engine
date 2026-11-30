# Procedural audio

Phase 64 adds synths: sound graphs (`*.synth.ron`) that the engine runs on the audio thread,
in the manner of Unreal's MetaSounds. A synth is made of generators, envelopes, filters and
mixers. Gameplay plays it, sets its parameters and fires its triggers by name. A recorded sound
can only be pitched and faded; a synth is built from what the game is doing. A car's engine is
the usual example, and it is the sample here: the buggy's engine is a synth that follows its
revs and throttle and backfires when it changes gear.

## A synth graph

A synth is a graph asset with `kind: Synth`. The graph editor opens it like any other graph, and
its palette holds only synth nodes. Every pin carries a signal: one number per sample. A pin
with no link holds the value written on it, or the node's default. The graph has one event
graph, no variables or functions, and exactly one Output node; nothing that does not reach the
Output is run.

```ron
(
    version: 1,
    kind: Synth,
    event_graphs: [(
        name: "Synth",
        nodes: [
            (id: 1, key: "synth.Parameter", settings: {"name": "rpm", "default": 900.0, "smoothing": 0.05}),
            (id: 2, key: "synth.MapRange", pins: {"InHigh": 9000.0, "OutHigh": 300.0}),
            (id: 3, key: "synth.Oscillator", pins: {"Amplitude": 0.45}, settings: {"wave": "Saw"}),
            (id: 4, key: "synth.Output", pins: {"Gain": 0.7}),
        ],
        links: [
            (from: (1, "Out"), to: (2, "In")),
            (from: (2, "Out"), to: (3, "Frequency")),
            (from: (3, "Out"), to: (4, "In")),
        ],
    )],
)
```

The buggy's full engine is `samples/terrain_assets/engine.synth.ron`. It has 17 nodes:

- a saw at the firing rate;
- a square an octave down for the body;
- pink noise that grows with the throttle, for the rasp;
- a low-pass filter that opens with the revs;
- a burst of brown noise for the backfire.

### Nodes

| Group | Nodes |
|---|---|
| Generators | **Oscillator** (sine, saw, square with a pulse width, triangle), **Wavetable** (a single cycle, read with interpolation), **Noise** (white, pink, brown), **Sample Player** (a file, from its start on each rising trigger, looping between `loop_start` and `loop_end`), **Granular Player** (windowed grains around a position, with a size, density, spread and rate) |
| Shaping | **ADSR Envelope** (gated), **Curve** (points from each trigger), **LFO** |
| Filters and effects | **Filter** (low-pass or high-pass), **EQ** (a peaking band), **Reverb**, **Compressor**, **Delay** (time, feedback and mix, up to `max_seconds`) |
| Mixing and maths | **Mixer** (four inputs, each with a gain), **Add**, **Multiply**, **Map Range**, **Semitones** (a ratio), **Smooth** |
| Time | **Clock** (triggers at a tempo, or on the music's beats when `music` is set), **Sequencer** (steps, advanced on each clock trigger) |
| Gameplay | **Parameter** (a named number gameplay sets, smoothed), **Trigger** (a named pulse gameplay fires), **Output** (the signal, its pan and gain) |

The filters, reverb and compressor are the same code as Phase 40's bus effects, so a synth sounds
like the rest of the mix. A trigger is a one-sample pulse, so anything that takes a `Trigger` or
`Gate` input can also be driven by a Clock, a Sequencer's gate or another signal crossing zero.

A Clock with `music` set follows the music that is playing (Phase 40e). It reads the music
track's position and tempo each block, so a synth's arpeggio lands on the music's beats. With no
music playing, it keeps its own `Bpm`. The report's offline render (below) follows the music
the run asked for: each track from the tick it was asked for on, landing on the beat or bar the
live music lands it on. Live, a track starts when the audio thread reaches the request, up to a
buffer after that tick, so a live clock can be that much off the report's.

## From gameplay

ABI 1.45 plays, drives and stops synths by handle. A synth plays everywhere at once, or at a
point and heard from there like any positional sound (Phase 31): panned, attenuated and moved
each frame.

```rust
let engine = ctx.play_synth_at("engine.synth.ron", position, 0.8);
// each tick
if let Some(engine) = engine {
    ctx.set_synth_position(engine, position);
    ctx.set_synth_parameter(engine, "rpm", rpm);
    ctx.set_synth_parameter(engine, "throttle", throttle);
    if gear != last_gear {
        ctx.fire_synth_trigger(engine, "backfire");
    }
}
```

```cpp
if (auto engine = play_synth_at("engine.synth.ron", position, 0.8f)) {
    engine_ = *engine;
}
// each tick
set_synth_position(engine_, position);
set_synth_parameter(engine_, "rpm", rpm);
set_synth_parameter(engine_, "throttle", throttle);
if (gear != last_gear_) {
    fire_synth_trigger(engine_, "backfire");
}
```

`synth_parameter` reads a parameter back: the value gameplay last set, or its default before
that. `stop_synth` fades a synth out over the given seconds and ends it. `synth_playing` says
whether it is still running. Calling a synth that is not there, or a parameter or trigger it
does not have, returns false, and nothing else happens. Graph modules have the same calls as
nodes under **Audio|Synths**.

## Determinism

A synth renders the same samples every time for the same seed and the same events, on every
platform. Its oscillators use a polynomial sine and its noise a SplitMix generator; the filters,
the EQ, the reverb, the compressor and the semitone ratio take their sines, logarithms and powers
from `libm`, which is built from the operations IEEE 754 rounds the same way everywhere, never
from the platform's maths library. Events take effect at the start of a 64-sample block.
`ackee_synth::render(program, rate, seed, frames, events)` renders a synth offline into a buffer
(`render_with_tempo` with a music clock to follow), and a synth's tests compare those samples;
one pins the hash of the shipped engine's drive, so a platform that rounded differently would
fail it.

The engine plays the same `Voice` live on kira's thread. Each set, trigger and stop is
timestamped with the fixed tick it was made on. At the end of a run, the report renders each synth
offline from its start to the end, at 48 kHz, and records the hash of the samples under
`synths`. Two runs that drove a synth the same way, from C++ or from Rust, report the same hash,
so the parity check holds the buggy's engine sound to the bit. A run without an audio device
plays nothing but reports the same.

Each voice has a CPU budget. `ackee_synth`'s tests render a second of the shipped engine synth
(all 17 nodes, driven through a rev, a backfire and a lift) and hold it under 10 ms in a release
build. Measured, it takes about 2.4 ms a second of audio (0.24% of one core), 3.2 µs a 64-sample
block and 0.04 ms a 60 fps frame's worth, on the reference machine (see
[`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md#a-synth-voice-phase-64)).
That leaves room for many synths alongside the rest of the mix.

## In the editor and the cook

The content browser shows `*.synth.ron` files with their own icon and opens them in the graph
editor. `ackee cook` builds each synth and decodes its sample files, so a graph that does not
build fails the cook with the node and the reason.
