# ADR 0108: The Mix Desk: a debugger made from the record, Vorbis at cook, a generated head, and middleware beside the replay

- **Status:** Accepted (Phase 83)
- **Date:** 2026-10-26

## Context

Phase 40 (ADR 0078) built buses, filters, snapshots, containers, occlusion and ducking, and
Phase 64 (ADR 0099) synth graphs. There was no way to see the mix, sounds shipped as authored,
and there was no HRTF, no convolution, no output beyond stereo and no middleware. Phase 83 asked
for an audio debugger (83a), encoding at cook (83b), space (83c), FMOD and Wwise through a shim
(83d) and control buses with sounds on the beat (83e), while every parity report stays
byte-identical between C++, Rust and graphs and no C ABI changes until ABI 1.51.

## Decisions

### 83a: the debugger is a picture of the record

`Audio::debug_view` builds an `AudioDebugView` from the record, not from the device: the voices
(loops, positional sounds, container voices, synths), whether each is real, why one is virtual
(its container's limit, or the voice cap over every container: "culled"), how loud it reaches
the master bus through distance, shape, walls, its bus chain and ducking, the low-pass it is
heard through, and what it costs; the buses with their volumes, ducking and, where there is a
device, the meters the effects already write; the snapshots; the occlusion rays. A headless run,
a replay and a windowed run therefore show the same picture (the meters apart).

`AudioTimeline` keeps a picture a frame, two minutes by default, while something is looking: the
F10 overlay's audio page (the overlay key now cycles performance, audio, closed), the editor's
Audio panel (with a scrubber), or the first `audio.*` MCP call. Scrubbing a replay is playing it
with the timeline recording and looking back; the record is deterministic, so any replay gives
the same pictures.

`why_silent` names the reasons a sound is not heard, strongest first, each with a code
(`not_playing`, `one_shot`, `no_device`, `virtual`, `culled`, `out_of_range`, `occluded`,
`ducked`, `bus_muted`, `volume_zero`, `filtered`, `too_quiet`). It is a function of the view, so
the editor, the MCP tool and the tests ask the same question of the same data.

**Cost per voice is a model, not a timer.** kira does not time its sounds one by one. A voice's
cost is what it runs, from release-build measurements (`tests/mixdesk_costs.rs`): kira playing a
decoded file 0.44 to 0.60 ms a second of audio; decoding cooked Vorbis 2.2 ms more for a stream;
its filters 0.28 to 0.52 ms; the HRTF 5.5 to 6.8 ms; a synth Phase 64's 2.38 ms. A virtual voice
costs nothing.

### 83b: Vorbis, encoded in pure Rust, at cook

The runtime decodes with kira and symphonia, which read Ogg Vorbis and not Opus (symphonia 0.6
has no Opus decoder). Encoding to Opus would need a decoder of our own in the runtime as well as
an encoder; Vorbis needs neither. So the cook encodes to **Vorbis**, and Opus is not offered.

The encoder is **`zvidlib-vorbis-encoder` 0.5** (MIT), a pure-Rust port of libvorbis 1.3.7's VBR
encoder whose packets are bit-identical to libvorbis's (its notices carry libvorbis's BSD-3
licence). It compiles no C, so the cook stays pure Rust and nothing moves to import (Phase 24's
rule). `rusty_vorbis` 0.1 (Apache-2.0) was tried first and dropped: on a two-tone stereo test the
right channel decoded at 0.1 dB SNR (the left at 20 dB), through its own decoder as through
symphonia. The encoder picks SIMD kernels by the machine; the cook pins the scalar ones
(`zvidlib_core::simd::set_override`), so a cook's bytes depend on neither the run nor the
machine's instruction sets.

`[audio.cook] encode = "vorbis"` turns it on (with `quality`, Vorbis's `-q`, and optionally
`target_lufs` and `ceiling_db`); without it sounds ship as authored, so no existing pack changes.
A WAV or FLAC keeps its name in the pack, so nothing that names it changes; the Ogg is stored as
it is. The derived-data cache's settings key gains the encode settings only when they are set.

**Loudness** is BS.1770-4 / EBU R128 integrated loudness (K-weighting from libebur128's
formulas at the file's own rate, 400 ms blocks every 100 ms, the -70 LUFS and -10 LU gates), in
`f64` with `libm`. It is written into the file's Vorbis comment (`ACKEE_LUFS`, `ACKEE_PEAK_DB`,
`ACKEE_GAIN_DB`, and `REPLAYGAIN_TRACK_GAIN` against -18 LUFS) and listed in the cook report,
read back from the comment so a cached entry is listed too. Held to EBU Tech 3341 cases 1 to 4
within 0.1 LU.

**Priming.** libvorbis's granule positions make the decoded sound exactly the source's frames,
lined up. A stream is *primed*: the cook writes into the comment how many bytes hold the headers
and the first half second (`ACKEE_PRIME_BYTES`, ten digits, so muxing twice gives the number
without moving anything), and `ackee_audio::prime_stream` reads that many ahead into memory, from
which the streaming reader serves its first reads. The engine primes a music track's stems when
the track is loaded; a file the cook did not encode is primed with 64 KiB.

### 83c: a generated head, a deterministic convolution, rooms in the frequency domain

**HRTF.** No measured set is bundled: MIT's KEMAR, CIPIC and SADIE would have to be downloaded
and their terms read by the owner. The responses are generated from Brown and Duda's structural
model (a spherical head's shadow filter and Woodworth's delay round it, and five pinna echoes),
128 taps at 48 kHz on a grid every 5° of azimuth and 10° of elevation, made once from `libm`. The
convolution is in the time domain, in a fixed order, in `f32`; a change of direction crossfades
the old and new responses over 64 samples. It gives the same bytes in blocks of any size, matches
a straightforward full-length convolution, and a render and the table are pinned by hash. A voice
is binaural on its own track's effect (mixed in the middle, placed by the convolution) when the
player's `audio.hrtf` setting (or the project's `hrtf`) is on. It changes nothing in the record:
the gains, and every report line, are the same with it on or off.

**Convolution reverb.** Uniformly partitioned overlap-save, 256-sample partitions, our own radix-2
FFT with `libm` twiddles; input through a FIFO in whole blocks, so the output is the same for any
buffer size at a fixed 256 samples (5.3 ms at 48 kHz) of latency. Every bus carries the effect,
off and free until `[[audio.convolution]]` (a response file under the asset root, or a generated
room of `seconds`) gives it a convolver, made on the game's thread. A bus's room is a report line
(`bus <b> convolution <response> <mix>`), as its Freeverb is.

**Attenuation** gains a logarithmic law and project curves (`[[audio.attenuation]]`, by a number
in a process-wide table as project buses are), and **shapes**: a sphere, box or capsule is heard
from its nearest surface, a cone by its direction (`spatial <h> shape …` lines). **Air
absorption** is a low-pass at the frequency a sound has lost 3 dB at over its distance, taking the
loss as the square of the frequency (0.1 dB a metre at 8 kHz): 13.9 kHz at 10 m, 4.4 kHz at 100 m.
A project setting, not a report line.

**5.1 and 7.1** are panned (pairwise constant power, ITU-R BS.775 positions) and folded down
(ITU's coefficients) in `ackee_audio::channels`, and written to WAVE_FORMAT_EXTENSIBLE files
offline. **The device stays stereo**: kira 0.12 renders `Frame { left, right }` to its cpal
backend, so multichannel output needs kira's renderer patched to carry more channels. That is
left for the owner (vendoring kira as wgpu is vendored).

### 83d: middleware beside the replay, through a shim

FMOD Studio and Wwise are proprietary and not installed. `ackee_audio_shim` builds
`ackee_audio_shim.dll` with a C interface (`include/ackee_audio_shim.h`): stubs without an SDK,
and C++ backends over FMOD Studio's C API and Wwise's sound engine compiled only where `FMOD_SDK`
or `WWISE_SDK` names the SDK, as `ackee_ngx` is with `DLSS_SDK`. `ackee_audio_middleware` loads it
with libloading and falls back to `NullMiddleware`, which says why. `[audio.middleware]` names
the backend, its banks directory and the banks to load. The backends have not been compiled here
(no SDK); their first build is their first check.

Middleware decides what it plays on its own thread and clock, so **nothing it does is in the game
report**, and the null backend changes nothing a report prints: a project with middleware replays
and compares between languages as one without. The engine keeps the last calls for the
debugger only.

### 83e: control buses are a function of the tick

A control bus's value is a pure function of the fixed tick's number, its settings and the ticks
gameplay gated or set it on: an LFO's phase is `rate × tick × dt` worked from the count, never
summed; an envelope's level from the ticks since its gate changed; a sample-and-hold's values
from a seeded hash of the cycle. Routes move a bus's volume and cutoffs where the record works
out the bus's mix (so the record's ducking hears them) and a voice's volume and pitch on the
device. Because the movement follows from settings and gates, it is not a report line; the gates
and sets are (`control <name> gate on|off frame <n>`, `control <name> set <v> frame <n>`).

**Any sound on the beat** is a `QuantizedSound` that holds a kira sound silent until the music
clock's next beat or bar line and then plays it from that sample, inside the buffer. The clock is
written at the end of the music's buffer, and kira mixes buses in the order they were made, so a
sound on a bus made before the music's (ambience, effects) is exact and one on a project bus made
after it can be a buffer late. The record writes the request with its frame (`quantized <h> <bus>
<file> <volume> <beat|bar> frame <n>`), so a report compares either way.

### What gameplay will call

None of 83's calls reach scripts yet (no ABI changes before 1.51). `ackee_engine::mix_desk` has
the engine's side of each (`control_set`, `control_gate`, `play_quantized`, `set_sound_shape`,
`set_hrtf`, `middleware_post`, `middleware_parameter`, `middleware_stop`); they act on the record
at once, and ABI 1.51 should give them `AudioRequest`s of their own, applied in order with the
loops.

*Built (2026-11-07, ABI 1.51, [ADR 0125](0125-abi-1-51.md)).* Gameplay calls `audio_control_set`,
`audio_control_gate`, `audio_control_get`, `sound_play_quantized`, `sound_shape_set`,
`audio_curve_find`, `audio_hrtf_set`, `audio_hrtf_get`, `audio_middleware_post`,
`audio_middleware_stop` and `audio_middleware_parameter`. Each change is an `AudioRequest` of its
own, applied by `audio::apply_requests` in the frame's order, and `mix_desk`'s functions now post
the same requests rather than acting at once; `middleware_post` takes an `Option<Entity>`, and
an entity named in a post or parameter is a middleware object placed every frame. Answers given
at once come from the record and `MiddlewareIds`, never from the device or the middleware.

## Consequences

- Every existing report is unchanged: the new lines appear only for a sound, bus or control that
  uses a new feature, and no sample does yet.
- A cooked game's sounds can be a sixth of their WAV size at `-q 5` with exactly the source's
  length; the loudness of every sound is in the cook report.
- HRTF and convolution cost the audio thread measurable time (Phase 83's roadmap note and
  `docs/perf.md`): one binaural voice 5.5 to 6.8 ms a second of audio (0.09 to 0.11 ms a 60 fps
  frame), a 2-second room 17 to 26 ms a second (0.29 to 0.43 ms a frame).
- The owner has to decide on a measured HRTF set, on patching kira for multichannel output, and on
  FMOD's and Wwise's licences before either backend ships (Phase 83's open questions).
