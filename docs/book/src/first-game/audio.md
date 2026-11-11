# Audio: a fire you can hear

The survival template's campfire crackles where it is: louder as you walk up to it, from the side
it is on. Make the game first:

```bash
target/debug/ackee new my_camp --template survival --lang rust --dir ..
```

## One-shots

Every sound the templates play is a one-shot from the starter pack's `sounds/`, fired and
forgotten ([Audio](../audio.md)):

```rust
ctx.play_sound("sounds/hit.wav", 0.7);   // C++: play_sound("sounds/hit.wav", 0.7f);
```

The pack's sounds are listed in the **Library** tab under **Starter pack > Sounds**, and
`assets/LICENSES.md` says how they were made: synthesised, every one, by a script in the engine.

## A sound in the world

A loop at a place, heard from the camera, keeps playing until it is stopped and can follow an
entity. Make the fire crackle when it is lit. In Rust, in `Campfire`:

```rust
if !self.lit {
    self.lit = true;
    ctx.apply_effect(me, "survival/burn.effect.ron", false);
    let at = ctx.transform().translation;
    let crackle = ctx.play_sound_at("sounds/fire_loop.wav", at, 0.8, Spatial::range(2.0, 30.0).looping());
    ctx.attach_sound(crackle, me);
}
```

In C++, in `src/campfire.cpp`:

```cpp
const auto crackle = play_sound_at("sounds/fire_loop.wav", get_transform().translation, 0.8f,
                                   ackee::Spatial::range(2.0f, 30.0f).looped());
attach_sound(crackle, me);
```

In graphs, after **Apply Effect** in the `Campfire` graph, a **Play Sound At**
(`native.sound_play_at`: path, position from **Location**, volume 0.8, min distance 2, max
distance 30, looping on) whose result goes to a **Sound Attach** (`native.sound_attach`).

`Spatial::range(2.0, 30.0)` is full volume within two metres and silent beyond thirty. Walk away
from the fire and back. [Sounds in the world](../audio.md#sounds-in-the-world) has the rest:
rolloff, buses, occlusion by walls.

## Wind, and footsteps

- **Wind** across the clearing: the pack's `sounds/wind_loop.wav` started the same way at the
  camera's place, on the ambience bus (`Spatial { bus: Bus::Ambience, ..Spatial::range(1.0, 1000.0).looping() }`).
- **Footsteps**: `sounds/step.wav` from `Survivor` every 0.35 seconds while it walks (a timer
  property, as the `cooldown` is).

The **Audio** panel (Window > Audio) shows every voice playing, its bus and level, and why a
sound you expect is silent ([The Mix Desk](../audio.md#the-mix-desk-seeing-the-mix-phase-83a)).
