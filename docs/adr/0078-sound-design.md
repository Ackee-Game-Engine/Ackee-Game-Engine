# ADR 0078: Sound design: a recorded mix, our own filters, and music counted in samples

- **Status:** Accepted (Phase 40)
- **Date:** 2026-10-08

## Context

Before Phase 40 a sound was a file on one of four buses, panned by the sine of its angle and
quieter with distance, with Freeverb on each bus. Phase 40 asked for filters, project buses,
ducking and snapshots (40a), occlusion through walls and rooms (40b), Doppler and a better pan
(40c), sound containers with voice limits (40d), music on the beat (40e), impact sounds (40f) and
an ABI for all of it (40g), with every result the same in C++, Rust and graphs, the same at one
thread and many, and testable with no audio device, which CI never has.

Three things kira gives were not enough for that:

- **kira's filters** ease their parameters once a buffer, so their output depends on the buffer
  size, and they cannot be run without a mixer; the bus reverb (ADR 0060's Freeverb) had already met
  this.
- **kira's clocks** are read once a buffer, so a sound started on a clock tick starts on the first
  buffer boundary after it: up to an internal buffer late (2.7 ms at the default 128 frames), and
  by a different amount on a device with a different buffer.
- **kira has no idea of a game's clock.** A blend asked for over a second has to be all the way in
  on the frame a second later on every machine; a device's clock does not know frames.

## Decision

### What is decided on the calling thread

Everything that decides what is heard runs on the calling thread, in `ackee_audio::Audio`, and
moves only when the engine says time has passed (`Audio::advance`, once a frame): snapshot
weights, bus filter eases, the voice table and its virtual voices, occlusion amounts and routes,
velocities. The device is sent the results and eases to them over the frame. So the record (what
the report prints and tests read) is the same with a device and without one, and a replay
reproduces it.

### Our own DSP

`ackee_audio::dsp` holds RBJ biquads (a 12 dB-an-octave Butterworth low-pass and high-pass, and
three EQ bands), a soft-knee compressor, a peak limiter and a sidechain ducker, all plain `f32`
arithmetic in a fixed order. Parameters ease per sample and coefficients are refreshed every 32
samples **counted across buffers**, so the same input gives the same bytes in blocks of any size;
an idle chain returns at once. One kira effect (`fx`) carries a chain on every bus track and on
every loop's and positional sound's own track, with a meter per bus in a shared table of levels
that ducking reads, a buffer late at most.

### Buses, snapshots and ducking

A project's buses are `Bus::Custom(index)`, named in a process-wide table (a name keeps its
number for the life of the process, so a report and a handle agree), each a kira sub-track of
its parent. A snapshot multiplies a bus's volume and blends its cutoffs on a logarithmic scale by
its weight, in name order, on top of what gameplay set.

### Occlusion

A fixed-tick exclusive system after physics casts a ray from the listener to each positional
sound (in handle order) against the layer the project names, and eases the sound's occlusion
towards 0 or 1. Where rooms and portals exist (ADR 0064), a sound in another room is heard from
the first open portal on the shortest way through them (Dijkstra over portal centres), as far
away as the way is long; a sound every way to which is shut is fully occluded. Occlusion is not
a report line: it follows from where things are.

### Voices

A container's voices are kept in a table with a group (the container), a limit, a priority and a
start on the record's clock. Over a limit the lowest priority goes virtual, the oldest of equals;
virtual voices come back where they would have been, highest first, or in place of a strictly
lower one; a voice ends when its file would have at its pitch. The device parks a virtual voice
(stops it, keeping what it needs) and starts it again at an offset. Choices draw from a sound
random stream seeded from the scene's seed beside gameplay's, so adding a sound to a game moves
no gameplay random number.

### Music in samples

The music is one kira sound of ours that counts samples and drives kira's own sounds inside it,
each stem processed into the part of a buffer from the sample its bar line falls on. A
transition asked for mid-bar starts on the next bar line to the sample, whatever the buffer size,
and stems still stream. Bar `n` is `round(n * samples per bar)` from the track's start.

### Impacts

The physics gives colliders without a threshold of their own an impact threshold, and marks each
force event with whether it passed a threshold the pair asked for itself, so gameplay's
`ContactForce` events are exactly what they were.

## Consequences

- Every positional sound and loop has a kira track of its own (up to 512 under a bus), which is
  what lets occlusion and gameplay filter one sound; one-shots without a place play straight on
  their bus.
- The record knows a container voice's length, decoded once when the container loads; a long
  music file is never a container voice.
- Sound files under `samples/` that are new are FLAC written uncompressed by
  `scripts/make_impact_sounds.py`, since `samples/**/*.wav` goes to Git LFS.
- HRTF waits until a headphone setting or VR asks for it, as the roadmap says. (Built in Phase 83,
  behind the `audio.hrtf` setting: [ADR 0108](0108-the-mix-desk.md).)

## Addendum: the audit's gaps (2026-10-10)

An audit of Phase 40 found the samples did not show occlusion or ducking, and a few decisions
above did not hold up. What changed:

- **Ducking is followed on the calling thread too.** The device ducks by its meters, which the
  record cannot hear, so the record follows each `[[audio.duck]]` with a model of its own: a key
  bus's level is the loudest sound playing on it (or on a bus playing into it), as loud as its
  file peaks times its volume and what distance and walls leave of a positional one; the gain
  moves frame by frame at the duck's attack and release. Where the target changes, a report
  line says so (`duck <bus> <dB> frame <n>`). Each keyed file is decoded once to know its peak
  and length; a file that streams is never decoded whole and counts for nothing. The model is not
  the meter: a loud file with a quiet passage is loud all the way through. It is what a replay
  can compare.
- **Occlusion is a report line after all**, against what *Occlusion* above says: each change of
  a sound's target is `occlusion <h> <target> frame <n>`. Where things are is in the report, but
  which walls the rays met is not, and parity should compare what was heard. And a sound starts
  at its first ray's target, so a short sound behind a wall is muffled from its first sample.
- **Container lines name their frame** (`... frame <n>`), so two runs are compared on when, not
  only on what.
- **Impacts cross the rule's own threshold.** The physics marks a pair's first step over the
  lowest threshold; a pair whose force crossed its own rule's higher threshold later in the same
  contact was never heard. The engine now keeps which pairs were over their rule's threshold
  last step and plays on the step one goes over. The rate limit applies only to bodies that move:
  marking the fixed ground as well silenced every other impact on it.
- **EQ bands in snapshots, and one band at a time.** A snapshot carries `low_shelf`, `peak` and
  `high_shelf` beside its cutoffs; `Audio::set_bus_eq` and `set_voice_eq` set one band and keep
  the rest. The gameplay ABI's calls for them are a later ABI's.
- **The DSP's maths is `libm`'s**, not the platform's: the biquads' sines and cosines, the
  shelves' powers, the log-scale blends, the compressor's and limiter's decibels and the reverb's
  decay. With the four operations rounded alike everywhere, the same input gives the same bytes on
  every platform as well as in any buffer size (ADR 0099 relies on it).

## Addendum: the equalisers from gameplay (ABI 1.49, 2026-10-11)

`audio_bus_eq_set(bus, band, freq_hz, gain_db, q, seconds)` and `sound_eq_set(sound, band, ...)`
set one band of a bus's or a voice's equaliser (`ACKEE_EQ_LOW_SHELF`, `_PEAK`, `_HIGH_SHELF`),
eased over the seconds, through the `BusEq` and `VoiceEq` requests the engine already applied at
the end of the frame; the bus's or voice's cutoffs and other bands stay. The host clamps as the
mixer does (20 to 20,000 Hz, -24 to 24 dB, Q 0.1 to 10) and refuses a bus or band there isn't, a
value that is not finite, handle 0 and a parallel tick. The record writes them as filter lines,
as it writes any change to a bus's or voice's filters. Both SDKs (`set_bus_eq`, `set_sound_eq`,
`EqBand`) and graph nodes.

## Addendum: the Mix Desk (Phase 83, 2026-10-26)

Phase 83 builds on this ADR without changing it; its decisions are [ADR 0108](0108-the-mix-desk.md).
What touches the mix described here:

- **The record is what the debugger shows.** `Audio::debug_view` is made from the same record the
  report lines come from (voices, buses, snapshots, occlusion, ducking), so a headless run, a
  replay and a windowed run show the same picture; only the device's meters, which the bus
  effects already wrote for ducking, need a device.
- **Attenuation** gains a logarithmic law and project curves beside the inverse and linear laws,
  and sounds can have shapes (sphere, box, capsule, cone); the air can low-pass far sounds. Each
  applies alike in the record and on the device, through `spatial::mix_shaped`.
- **Every bus carries a convolution reverb** beside its Freeverb, off and free until a project
  gives it a room; like the Freeverb it gives the same bytes in any buffer size.
- **Control buses** move bus volumes and cutoffs where the record works out a bus's mix (so the
  record's ducking hears them), as snapshots do; their values are functions of the fixed tick.
- **Sounds on the beat**: any sound can start on the music clock's next beat or bar, inside a
  buffer, as 40e's transitions do; the clock now carries beats a bar.
- New report lines (shapes, rooms, control gates and sets, quantized sounds) appear only when a
  feature is used, so every existing report is unchanged.
