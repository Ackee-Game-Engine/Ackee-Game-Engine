# Audio

```rust
ctx.play_sound("sounds/jump.wav", 0.8);
```

```cpp
play_sound("sounds/jump.wav", 0.8f);
```

The path is relative to the asset directory; the volume is linear (1.0 is the file's own
level). Ackee plays WAV and Ogg Vorbis files through
[kira](https://github.com/tesselode/kira) on its own audio thread.

Without an audio device (headless runs, CI, or `--mute`), sounds are silent but still recorded
in the game report, so tests can check that they were played.

## Loops and handles

A one-shot is fired and forgotten. A loop keeps playing until it is stopped, so starting one
gives back a `SoundHandle` to change it with:

```rust
use ackee_engine::audio::{self, Bus};

let rain = audio::play_loop_on(world, Bus::Ambience, "sounds/rain.ogg", 0.5);
audio::set_volume(world, rain, 0.8);   // at once
audio::fade_to(world, rain, 0.2, 2.0); // over two seconds
audio::set_pitch(world, rain, 1.1);    // 1.0 is the file's own pitch
audio::stop(world, rain, 1.5);         // fading out first
```

The handle comes back straight away, before the engine has started the sound, so the line
after the one that starts a loop can already fade it. Handles are a counter starting at 1, so
the third loop of a run is handle 3 on every machine and a replay compares.

## Sounds in the world

A sound can have a place (ABI 1.22): `play_sound_at(path, position, volume, spatial)` plays it at
a point, heard from the active camera — panned between the speakers by which side of the camera
it is on, and quieter with distance — and returns its handle. `attach_sound(handle, entity)`
makes it follow an entity: it is where the entity is at the end of every frame, and stays where
it last was when the entity goes.

```rust
// Rust
let engine = ctx.play_sound_at("sounds/engine.ogg", position, 0.9, Spatial::range(2.0, 40.0).looping());
ctx.attach_sound(engine, truck);
ctx.play_sound_at("sounds/shot.wav", muzzle, 1.0, Spatial::default());
```

```cpp
// C++
const ackee::Sound engine = play_sound_at("sounds/engine.ogg", position, 0.9f, ackee::Spatial::range(2.0f, 40.0f).looped());
attach_sound(engine, truck);
play_sound_at("sounds/shot.wav", muzzle, 1.0f);
```

`Spatial` says how it is heard: full volume within `min_distance` (1 m by default), silent
beyond `max_distance` (50 m), and between them either the **inverse** law of a real point source
(`min / distance`, eased so that it reaches silence at the maximum rather than jumping there; the
default) or a **linear** fall. Close to the camera, inside the minimum distance, a sound is
pulled towards the middle, so walking through one does not snap it from ear to ear. It plays on
a bus (`sfx` by default, `ambience` for a bed with a place), so the bus's volume and reverb
apply to it. A looping one is changed and stopped like any other loop.

**Direction.** The pan follows the angle from straight ahead in a straight line, hard over at
90 degrees, with equal power in the speakers across the sweep, so a sound moves across the
stereo field at an even rate as the camera turns. A sound behind is panned as its mirror in
front and given a **rear cue**: up to 4 dB quieter in both ears and low-passed at 6 kHz
directly behind, so behind and ahead do not sound alike.

**Motion.** A sound attached to an entity, and the camera, have velocities (how far they moved
in the frame), and the line between them gives a **Doppler** shift: a car passing at 30 m/s is
about 9% higher coming and 8% lower going. It is clamped to an octave either way, and
`[audio] doppler = 0.5` in `ackee.toml` gives half the physical amount (0 turns it off); games
often want less than physics gives.

The loudness, the pan and the pitch are worked out in `ackee_audio::spatial` without a device (the pan law
is kira's own), so tests read what reaches the speakers. A positional sound's start and what it
follows are report lines — `spatial 3 loop sfx sounds/engine.ogg 0.9 at 4 0 -2 range 2 40
inverse` and `spatial 3 attach Truck` — but not its movements, which happen every frame.

## Buses

Everything plays on a mixer bus — `master`, `ambience`, `sfx`, `music`, or one the project
adds ([below](#the-projects-mix)) — and each has a volume that multiplies what is playing on it, so a game can duck the music without
touching what is playing on it:

```rust
audio::set_bus_volume(world, Bus::Music, 0.3);
```

One-shots go to `sfx` unless another bus is named; `master` carries the other three.

A bus's volume is the player's to choose, so it is kept in their settings
(`audio.music_volume` and so on, beside the saves in `player_settings.ron`) and set again when
the game next starts: an options menu's music and effects sliders are a call each, and last.

## The project's mix

A project adds buses of its own, says which buses duck under which, puts a compressor and a
limiter on `master`, and names snapshots, all under `[audio]` in `ackee.toml`:

```toml
[[audio.bus]]
name = "dialogue"            # plays into master unless `parent` says otherwise

[[audio.bus]]
name = "radio"
parent = "dialogue"

[[audio.duck]]
bus = "music"                # music goes down...
by = "dialogue"              # ...while dialogue is louder than the threshold
amount_db = -12              # the defaults: -12 dB, from -40 dBFS, 0.05 s down, 0.6 s back
threshold_db = -40

[audio.master]
limiter_db = -1              # no sample leaves louder than -1 dBFS
compressor = { threshold_db = -18, ratio = 3 }

[audio.snapshots.underwater]
sfx = { volume = 0.6, low_pass = 600 }
ambience = { low_pass = 400, peak = { freq = 2500, gain_db = -6, q = 2 } }

[audio.snapshots.pause]
music = { volume = 0.4 }
sfx = { volume = 0 }
```

A bus a project adds is a `Bus` like the fixed four (`Bus::parse("dialogue")`), plays into its
parent, has a volume the player's settings keep, and reverb and filters of its own.

**Filters.** Every bus and every loop or positional sound has a low-pass, a high-pass and three
EQ bands (a low shelf, a peak and a high shelf), off until something sets them:

```rust
audio::set_bus_filter(world, Bus::Music, FilterSettings::low_pass(800.0), 0.5);
audio::set_voice_filter(world, radio_loop, FilterSettings::high_pass(400.0), 0.0);
// One EQ band (0 the low shelf, 1 the peak, 2 the high shelf), the cutoffs and the other
// bands left where they were:
audio::set_bus_eq(world, Bus::Music, 1, EqBand { freq: 3_000.0, gain_db: -6.0, q: 1.4 }, 0.5);
audio::set_voice_eq(world, radio_loop, 2, EqBand { freq: 4_000.0, gain_db: 5.0, q: 0.7 }, 0.0);
```

The low-pass and high-pass fall 12 dB an octave past their cutoff. Like the reverb, the filters
are Ackee's own rather than kira's, so they are measured without a device and give the same
output whatever the buffer size, and their maths is `libm`'s rather than the platform's, so the
same on every platform.

Gameplay modules set the cutoffs (ABI 1.27's `set_bus_filter` and `set_sound_filter`, in the
[gameplay API](gameplay-api.md)); setting an EQ band from a module waits for a later ABI. Until
then a module's EQ comes from snapshots, and native code sets bands with the calls above.

**Snapshots** blend bus settings by name: a weight of 1 is all the way in, 0 out. A snapshot's
volume multiplies the bus's, so the player's own slider still counts; its cutoffs blend on a
logarithmic scale, and its EQ bands (`low_shelf`, `peak`, `high_shelf`, each `{ freq, gain_db,
q }` with a Q of 0.707 when left out) blend their frequencies the same way and their gains in
decibels. Blends move with the game's clock, so one asked for over a second is all
the way in sixty frames later at 60 frames a second, on every machine:

```rust
audio::blend_snapshot(world, "underwater", 1.0, 0.5); // false: no such snapshot
```

Bus filters, voice filters and snapshots are report lines (EQ bands follow the cutoffs once any
is not flat):

```text
"bus music filter lp 800 hp 0 0.5", "loop 3 filter lp 20000 hp 400 0", "snapshot underwater 1 0.5",
"bus music filter lp 800 hp 0 eq 200 0 0.707 eq 3000 -6 1.4 eq 5000 0 0.707 0.5"
```

**Ducking** is the device's: a bus's effect follows its key bus's meter. The report cannot hear
the meter, so the record follows each `[[audio.duck]]` on its own: it takes the key bus's level
to be the loudest sound playing on it (or on a bus playing into it), as loud as its file peaks
(each file decoded once to know) times its volume and what distance and walls leave of a
positional one, and moves the gain frame by frame at the duck's attack and release
(`Audio::duck_gain_db`). Each change of where the ducking is heading is a report line with the
frame it happened on:

```text
"duck ambience -6 frame 212", "duck ambience 0 frame 240"
```

A file's peak is not the meter's running level, so a loud file with a quiet passage counts as
loud all the way through; and a sound that streams counts for nothing, since the record never
decodes one whole. The device ducks by what it measures.

### Equalisers from gameplay

Each bus and each loop or container voice has a three-band equaliser: a low shelf, a peak and a
high shelf. `set_bus_eq` and `set_sound_eq` (ABI 1.49) ease one band to a frequency, a gain in
decibels and a Q over some seconds, leaving the filters and the other bands as they are:

```rust
ctx.set_bus_eq(Bus::Music, EqBand::Peak, 3000.0, -6.0, 1.4, 0.5); // duck the voices' range
```

The frequency is held to 20 to 20,000 Hz, the gain to ±24 dB and the Q to 0.1 to 10; a bus or
band there isn't is refused. Occlusion's low-pass still goes on top of a voice's.

## Sound containers

A **sound container** is one name for a set of variations: a `*.sound.ron` asset that says
which files it can play, how to choose among them and how many may play at once.

```ron
(
    variations: [(path: "sounds/step1.wav"), (path: "sounds/step2.wav"), (path: "sounds/step3.wav", weight: 0.5)],
    mode: Random,           // Random (by weight), Sequence (in order) or Shuffle (each once a round)
    avoid_repeat: true,     // Random: never the same file twice running
    volume: (0.8, 1.0),     // drawn evenly between the two
    pitch: (0.95, 1.05),
    bus: "sfx",
    voice_limit: 4,         // mixed at once
    priority: 128,          // 0 to 255; higher keeps playing
    spatial: Some((min_distance: 1.0, max_distance: 30.0)),
)
```

```rust
audio::play_container(world, "sounds/steps.sound.ron", 1.0);
audio::play_container_at(world, "sounds/gunshot.sound.ron", muzzle, 1.0);
```

Each voice's file, volume and pitch are drawn from the **sound random numbers**: a stream
seeded from the scene's seed beside gameplay's own, so the same seed and the same calls give
the same voices in C++, Rust and graphs, and adding a sound to a game does not change any
random number its gameplay draws.

**Voice limits.** Past a container's `voice_limit`, or past 64 voices mixed from every
container at once, the lowest-priority voice (the oldest of equals) goes **virtual**: it is not
mixed but is kept in time, so when there is room again it comes back where it would have been
in its file, and a short one that would have finished by then never comes back. A virtual
voice of higher priority takes the place of a lower one. Voices end when their file would have,
at their pitch, whether or not there is a device, so the report and a replay agree.

The report says what each voice chose and on which frame, and when one went virtual or came
back:

```text
"container 4 sounds/steps.sound.ron sfx sounds/step2.wav 0.912 1.031 frame 37",
"voice 2 virtual", "voice 2 real 0.25"
```

## Music on the beat

A music track is a `*.music.ron` asset: stems that play together at a tempo, each faded by the
music's **intensity** across a range of its own, or always at full.

```ron
(
    bpm: 120.0,
    beats_per_bar: 4,
    stems: [
        (path: "music/explore_pads.ogg"),
        (path: "music/explore_drums.ogg", fade: Some((0.2, 0.5))),  // in as intensity rises
        (path: "music/combat_brass.ogg", fade: Some((0.6, 0.9))),
        (path: "music/calm_flute.ogg", fade: Some((0.4, 0.1))),     // out as it rises
    ],
)
```

```rust
audio::music_play(world, "music/explore.music.ron", Quantize::Now, 0.0);
audio::music_intensity(world, 0.8, 2.0);                 // combat: brass in over two seconds
audio::music_play(world, "music/boss.music.ron", Quantize::Bar, 1.5);
audio::music_stinger(world, "music/hit.ogg", Quantize::Beat, 1.0);
audio::music_stop(world, Quantize::Bar, 3.0);
```

A transition asked for with `Quantize::Bar` starts the new track on the next bar line of the
one playing (`Beat` on the next beat, `Now` at once) and fades the old one out over the given
seconds from there; a stinger lands on the next beat or bar of what can be heard. The music
counts samples itself and starts each stem at exactly the sample its bar line falls on, inside
whatever buffer that is, rather than at the next buffer as a clock-timed sound would, so the
music stays on the beat on any device. Long stems still stream.

Each call is a report line: `music play music/boss.music.ron bar 1.5`, `music stinger
music/hit.ogg beat 1`, `music intensity 0.8 2`, `music stop bar 3`.

## Impact sounds

`[[audio.impact]]` gives a pair of physics materials a sound container, played where two
bodies hit each other hard enough:

```toml
[[audio.impact]]
materials = ["wood.physmat.ron", "*"]  # either way round; `default` names no material, `*` any
container = "sounds/wood_knock.sound.ron"
threshold = 150.0                      # newtons
min_interval = 0.2                     # seconds a body waits before another impact sound
```

The physics reports every contact over the lowest threshold, without changing the
`ContactForce` events gameplay hears (those still need a collider's own
`force_event_threshold`). The first rule that matches a pair is its rule, and on the tick the
pair's force goes over that rule's threshold (it was not over it the tick before) the rule plays
its container at the moving body, from 0.3 of its volume at the threshold to all of it at eight
times. So a crate set down gently and then knocked hard knocks when it is knocked, though its
contact began under the threshold. A moving body that made an impact sound less than
`min_interval` ago makes no other; the ground and walls, which do not move, are never held back,
so two crates landing on one floor both knock. The impacts come in the physics' order and draw
from the sound random numbers, so a run plays the same impacts on the same ticks in every
language. The ragdoll playground knocks this way.

## Walls and rooms

With an `[audio.occlusion]` section, every positional sound is tested each fixed tick against
the collision layer the project names: a ray from the listener to the sound that hits a
collider on that layer puts the sound behind a wall, quieter by `attenuation_db` and low-passed
at `low_pass` Hz, eased over `seconds` so a door swinging shut takes it down smoothly:

```toml
[audio.occlusion]
layer = "walls"          # the collision layer walls are on
attenuation_db = -12     # the defaults
low_pass = 1200
seconds = 0.25
```

Where the scene has [rooms and portals](rendering.md#rooms-and-portals), a sound in another room is heard
through the open portals by the shortest way: from the first portal on it, as far away as the
whole way is long, so a radio two rooms away down a corridor sounds as if it were in the
doorway and the length of the corridor off. A sound every way to which is shut is heard
through the walls, fully occluded. This works without an `[audio.occlusion]` section; the
section adds the rays.

A sound starts where its first ray puts it, so a footstep behind a wall is muffled from its
first sample rather than easing in after it has ended. The work is done in handle order on the
fixed tick, off the parallel part, so it gives the same result whatever the number of threads.
Each change of a sound's target is a report line with its frame (a sound heard in the clear from
its start writes none):

```text
"occlusion 12 1 frame 96", "occlusion 12 0 frame 140"
```

The seasons sample plays Isla's footsteps at her feet, and the hut's walls (a collider on the
layer its `[audio.occlusion]` names) muffle the ones she takes behind it.

## Sounds that arrive late

Sound travels 343 m a second, so a strike a kilometre away is heard nearly three seconds after
it is seen:

```rust
audio::play_thunder(world, "sounds/thunder.wav", 1.0, distance_metres);
audio::play_delayed(world, "sounds/echo.wav", 0.4, 0.75);
```

The delay is counted in fixed ticks, not in wall-clock seconds, so a replay hears it on the
same tick every time.

A storm does this for itself. Give the scene's `environment.weather` a `thunder` path and every
bolt sounds it, delayed by how far the strike is from the active camera and dropped in volume
by `1 / (1 + d / 500)` — so a strike overhead is at full volume, one 500 m off is at a half and
one a kilometre away is at a third, arriving 2.9 s after the flash. A scene that names no
`thunder` has a silent storm. There is no pitch variation from the strike's seed, tempting as it
looks: a one-shot is fired by path and volume through the request queue and has no handle to set
a rate on (`set_pitch` takes a `SoundHandle`, which only a loop has). Thunder that varies is two
or three files and a seeded pick between them.

## Ambience

The `Ambience` resource holds three beds — wind, rain and snow — and the level of each. The
weather writes the levels ([Weather and time of day](weather.md#audio)); the engine starts a bed
when its level rises, fades it as the level changes and stops it when the weather passes, with
enough hysteresis that a level hovering around the threshold does not start and stop the loop
every tick:

```rust
let ambience = world.resource_mut::<Ambience>().unwrap();
ambience.loops.rain = Some("sounds/rain.ogg".into());
ambience.inputs.rain = 0.7;
```

## Reverb

Every bus carries a reverb, off until something turns it up. It is a Freeverb (eight comb
filters and four all-passes a channel, with a pre-delay in front) written for the engine in plain
Rust, and a bus whose reverb is off costs nothing at all: the audio goes through it untouched.
Four numbers say what a space sounds like:

| | | |
|---|---|---|
| `mix` | 0 to 1 | Dry to wet, crossfaded at equal power. 0 is no reverb. |
| `feedback` | 0 to 0.98 | The decay: 0.55 rings for about 0.35 s, 0.88 for about 1.7 s. |
| `damping` | 0 to 1 | How much sooner the high frequencies die than the low. |
| `pre_delay` | 0 to 0.25 s | How long before the reverb starts: how far away the walls are. |

The engine has five presets, which are also what a zone's `preset` names:

| Preset | mix | feedback | damping | pre_delay | Decay |
|---|---|---|---|---|---|
| `tunnel` | 0.25 | 0.55 | 0.6 | 0.008 | 0.36 s |
| `station` | 0.2 | 0.45 | 0.5 | 0.012 | 0.27 s |
| `stope` | 0.35 | 0.75 | 0.4 | 0.025 | 0.75 s |
| `chapel` | 0.4 | 0.85 | 0.5 | 0.02 | 1.3 s |
| `cavern` | 0.45 | 0.88 | 0.3 | 0.045 | 1.7 s |

Gameplay sets a bus's reverb outright and hands it back (ABI 1.19):

```rust
use ackee::{Bus, Reverb};

ctx.set_bus_reverb(Bus::Sfx, Reverb::CAVERN, 0.5);                        // over half a second
ctx.set_bus_reverb(Bus::Music, Reverb::new(0.2, 0.7, 0.5, 0.01), 0.0); // at once
ctx.clear_bus_reverb(Bus::Sfx, 0.5);                                      // back to the zones
```

```cpp
set_bus_reverb(ackee::Bus::Sfx, ackee::Reverb::cavern(), 0.5f);
clear_bus_reverb(ackee::Bus::Sfx, 0.5f);
```

and native code does the same with `audio::set_bus_reverb(world, Bus::Sfx, settings, seconds)`
and `audio::clear_bus_reverb`. A change eases linearly, sample by sample, over the time given, and
a bus that gameplay holds is left alone by the zones until it is handed back. The reverb is
deterministic: the same sounds through the same settings give the same samples, byte for byte,
whatever size of buffer the device asks for.

## Reverb zones

A `reverb_zone` section makes an entity a place that sounds like something:

```ron
(name: Some("Station"), transform: (translation: (0.0, -40.0, 0.0), scale: (12.0, 4.0, 8.0)),
 reverb_zone: Some((half_extents: (0.5, 0.5, 0.5), preset: Station, blend: 1.5, priority: 1))),
(name: Some("Mine"), transform: (translation: (0.0, -80.0, 0.0)),
 reverb_zone: Some((half_extents: (200.0, 70.0, 200.0), preset: Tunnel, blend: 0.0))),
(name: Some("Cavern"), reverb_zone: Some((shape: Sphere, radius: 30.0, preset: Cavern, blend: 4.0))),
```

A box's `half_extents` are in the entity's frame, so its scale scales the box (a box of half
extents 0.5 is exactly its scale); a sphere has a `radius`. The `blend` is metres in the world
whatever the scale. `preset: Custom` uses the zone's own `mix`, `feedback`, `damping` and
`pre_delay`.

Once a fixed tick the zones around the listener — the active camera — are blended into one reverb
for the `sfx` and `ambience` buses (the music is left dry: it is not in the room). A zone is heard
in full `blend` metres in from its face and fades to nothing at the face. Where zones overlap the
higher `priority` takes as much of the blend as its weight gives it and the lower ones share what
is left, so a station inside a mine-wide tunnel zone is the station in its middle, both at its
doors and the tunnel beyond them; zones of the same priority share by weight. The mix is the sum
of the parts, so a listener half out of every zone hears half the reverb, while the decay, damping
and pre-delay are their average, so a space keeps its character as it fades. Outside every zone
there is no reverb.

A change goes to the buses only when the blend has moved by 0.02 on some number (or turned on or
off), eased over a quarter of a second, so walking through a doorway writes a handful of report
lines rather than one a tick. The editor places zones from **Place Actors > Volumes** and draws
them with their blend (see [The editor](editor.md)).

## Memory, and what the report says

Decoded sounds are cached under a budget (64 MiB by default) and the entries that have gone
longest unused are dropped once it is over; a clip a loop is still playing is never dropped.
Long sounds can **stream** instead: set `stream_over_kb` under `[audio]` in `ackee.toml`, and a
sound whose file is larger than that many kilobytes is decoded as it plays rather than whole (a
few minutes of music decoded whole is ten times its file or more). An empty file named
`<sound>.stream` beside a sound (`music/theme.ogg.stream`) makes it stream whatever its size. A
streamed sound is read from the disk or the pack a piece at a time as it plays, so a track of
any length holds a fixed few hundred kilobytes; it never enters the cache. The cook packs the
side-cars and stores a marked sound as it is, since a compressed pack entry can only be read
whole (Ogg, FLAC and MP3 are always stored as they are; an unmarked WAV over the size limit that
the pack compressed is read whole). On the web everything is decoded whole.

Sounds can be WAV, Ogg Vorbis, MP3 or FLAC.

Loop starts, volume and pitch changes, fades, stops and bus changes are recorded like one-shots
and appear in the game report's `sounds`, after the one-shot lines:

```text
"sounds/pickup.wav", "loop 1 start ambience sounds/rain.ogg 0.5", "loop 1 volume 0.8",
"loop 1 fade 0.2 2", "bus ambience 0.6", "loop 1 stop 1.5"
```

A reverb change is a line too — the bus, then `mix feedback damping pre_delay seconds`, or
`off` and the seconds — whether gameplay or a zone made it:

```text
"bus sfx reverb 0.25 0.55 0.6 0.008 0.25", "bus sfx reverb off 0.5"
```

A run with no loops writes exactly the sound lines it always did.
