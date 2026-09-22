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

## Buses

Everything plays on one of four mixer buses — `master`, `ambience`, `sfx` and `music` — and
each has a volume that multiplies what is playing on it, so a game can duck the music without
touching what is playing on it:

```rust
audio::set_bus_volume(world, Bus::Music, 0.3);
```

One-shots go to `sfx` unless another bus is named; `master` carries the other three.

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

## Memory, and what the report says

Decoded sounds are cached under a budget (64 MiB by default) and the entries that have gone
longest unused are dropped once it is over; a clip a loop is still playing is never dropped.
Long ambience beds are decoded whole like everything else rather than streamed, because assets
reach the engine through the virtual file system and may live inside a pack, where streaming
would hold the same bytes in memory anyway.

Loop starts, volume and pitch changes, fades, stops and bus changes are recorded like one-shots
and appear in the game report's `sounds`, after the one-shot lines:

```text
"sounds/pickup.wav", "loop 1 start ambience sounds/rain.ogg 0.5", "loop 1 volume 0.8",
"loop 1 fade 0.2 2", "bus ambience 0.6", "loop 1 stop 1.5"
```

A run with no loops writes exactly the sound lines it always did.
