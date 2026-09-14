# Particles

A `particles` emitter spawns camera-facing billboards that move, shrink and fade. Use them for
exhaust, sparks, dust, magic, explosions and star fields, in 2D and 3D alike.

```ron
(
    name: Some("Exhaust"),
    particles: Some((
        rate: 60.0,
        max_particles: 80,
        lifetime: (0.2, 0.35),
        speed: (3.0, 5.0),
        direction: (0.0, -1.0, 0.0),
        spread_degrees: 15.0,
        flat: true,
        size: (0.35, 0.05),
        color_start: (2.0, 0.9, 0.3, 1.0),
        color_end: (1.0, 0.2, 0.05, 0.0),
        additive: true,
    )),
)
```

| Field | Default | |
|---|---|---|
| `rate` | `20.0` | Particles per second while emitting |
| `burst` | `0` | Particles emitted at once when the emitter starts |
| `max_particles` | `256` | |
| `lifetime` | `(0.8, 1.2)` | Random range, seconds |
| `speed` | `(1.0, 2.0)` | Random range of initial speed |
| `direction` | `(0.0, 1.0, 0.0)` | In the entity's local space |
| `spread_degrees` | `25.0` | Cone around `direction`; `180` is every direction |
| `flat` | `false` | Keep particles in the local XY plane (2D) |
| `area` | zero | Half extents of the box particles are born in |
| `gravity` | zero | Acceleration, world units/s² |
| `drag` | `0.0` | How fast particles slow down: speed falls off exponentially at this rate per second (with gravity, they settle at `gravity / drag`) |
| `size` | `(0.2, 0.05)` | At birth and at death |
| `color_start`, `color_end` | white to transparent white | Linear RGBA; values above 1 bloom |
| `texture` | soft round dot | Image file |
| `additive` | `true` | Add light (fire, sparks) instead of blending (smoke, dust) |
| `lit` | `false` | Shade particles with the scene's lights (smoke, dust, snow) instead of drawing their color as it is |
| `emitting` | `true` | |
| `duration` | none | Stop emitting after this many seconds |
| `despawn_when_done` | `false` | Remove the entity once emission stopped and every particle died |

Particles live in world space: moving the emitter leaves a trail.

On Full-tier GPUs a compute shader places, sizes and fades the particles, so emitters with tens of
thousands of particles stay cheap for the CPU; WebGL2-class GPUs do the same work on the CPU. Both
draw the same image.

## Lit particles

With `lit: true`, each particle is shaded like a small sphere by the main light (and its
shadow), the other lights near it and the ambient light, so smoke glows red next to a red lamp
and darkens in shadow:

```ron
particles: Some((rate: 30.0, speed: (0.2, 0.6), size: (0.6, 1.4), color_start: (0.6, 0.6, 0.6, 0.6), color_end: (0.6, 0.6, 0.6, 0.0), additive: false, lit: true)),
```

## One-shot effects

A prefab with a burst, a short duration and `despawn_when_done` is a fire-and-forget effect:

```ron
// prefabs/explosion.ron
(
    name: Some("Explosion"),
    particles: Some((
        rate: 0.0,
        burst: 60,
        max_particles: 60,
        lifetime: (0.3, 0.8),
        speed: (2.0, 9.0),
        spread_degrees: 180.0,
        flat: true,
        drag: 2.0,
        size: (0.55, 0.05),
        color_start: (3.0, 1.6, 0.5, 1.0),
        color_end: (1.0, 0.2, 0.05, 0.0),
        duration: Some(0.01),
        despawn_when_done: true,
    )),
)
```

```rust
ctx.spawn_prefab("prefabs/explosion.ron", &Transform::from_xyz(x, y, 0.0));
```

## From code

```rust
// Rust
ctx.burst_particles(emitter, 30);
ctx.set_particles_emitting(emitter, false);
```

```cpp
// C++
burst_particles(emitter, 30);
set_particles_emitting(emitter, false);
```

Particle randomness is seeded from the scene seed and the entity, so particle effects look the
same in every replay.
