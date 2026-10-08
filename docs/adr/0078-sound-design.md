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
- HRTF waits until a headphone setting or VR asks for it, as the roadmap says.
