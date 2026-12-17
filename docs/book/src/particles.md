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
| `wind` | `0.0` | How much of the wind these particles follow, 0 to 1 |
| `emitting` | `true` | |
| `duration` | none | Stop emitting after this many seconds |
| `despawn_when_done` | `false` | Remove the entity once emission stopped and every particle died |
| `size_curve`, `color_gradient`, `alpha_curve`, `speed_curve`, `drag_curve`, `rotation_curve` | none | [Over a particle's life](#over-a-particles-life) |
| `rotation` | `(0.0, 0.0)` | Random turn at birth, degrees |
| `flipbook`, `soft` | none, `0.0` | [Flipbooks and soft particles](#flipbooks-and-soft-particles) |
| `collision`, `sub_emitters` | none | [Collision and sub-emitters](#collision-and-sub-emitters) |
| `mesh`, `stretch` | none, `0.0` | [Meshes and streaks](#meshes-and-streaks) |
| `trail` | none | [Trails](#trails) |
| `keep_density` | `false` | Drawn whole at every [particle density](#fewer-particles-on-a-slower-card) |
| `heat` | none | Kelvin hotter than the air, to a [thermal sight](rendering.md#a-thermal-sight); none: the entity's `Heat`, or told from how brightly they shine |
| `blocks_thermal` | `false` | Hides what is behind it from a thermal sight too: the smoke of a grenade made for that |

Particles live in world space: moving the emitter leaves a trail.

On Full-tier GPUs a compute shader places, sizes and fades the particles, so emitters with tens of
thousands of particles stay cheap for the CPU; WebGL2-class GPUs do the same work on the CPU. Both
draw the same image.

## Wind

`wind` is how much of the world's wind a particle follows, from `0` (nothing, the default) to
`1` (it drifts downwind at the wind's own speed). Smoke, dust and falling leaves want `1`; a
spark or a splash wants `0`, because a spark is heavy and fast and the air barely touches it.

The wind is read once, when a particle is born, and carried for the rest of its life as a
constant velocity added to the closed form — so a particle that is `wind: 1.0` and two seconds
old in a five-metre-a-second wind is ten metres downwind of where still air would have left it.
A gust that arrives after a puff of smoke has left moves the next puff, not that one. On the Full
tier, particles the GPU places also answer the change in the wind where they now are, read from
the [wind volume](weather-map.md#the-wind-field) round the camera.

```ron
particles: Some((rate: 20.0, speed: (0.1, 0.4), size: (0.8, 2.0), additive: false, lit: true, wind: 1.0)),
```

The wind itself is the world's, which the weather drives; a world where nothing sets
one is still air, and an emitter whose `wind` is zero never looks at it either way. An emitter
standing inside a [wind zone](weather.md#wind-zones) — a fan, a vent, the lee of a wall — is born
into that zone's wind instead: the field is sampled once per emitter, at where the emitter stands.
[Weather and time of day](weather.md#wind) is where the wind comes from.

## Lit particles

With `lit: true`, each particle is shaded like a small sphere by the main light (and its
shadow), the other lights near it and the ambient light, so smoke glows red next to a red lamp
and darkens in shadow:

```ron
particles: Some((rate: 30.0, speed: (0.2, 0.6), size: (0.6, 1.4), color_start: (0.6, 0.6, 0.6, 0.6), color_end: (0.6, 0.6, 0.6, 0.0), additive: false, lit: true)),
```

## Over a particle's life

`size` and the two colours are straight lines from birth to death. A curve or a gradient
replaces one, keyed by the fraction of its life a particle has lived, 0 at birth and 1 at death:

```ron
size_curve: Some((keys: [(t: 0.0, value: 0.3), (t: 0.15, value: 0.55), (t: 1.0, value: 0.04)])),
color_gradient: Some((keys: [
    (t: 0.0, color: (4.0, 3.6, 3.0, 1.0)),
    (t: 0.25, color: (3.0, 1.6, 0.5, 1.0)),
    (t: 1.0, color: (0.6, 0.1, 0.03, 0.0)),
])),
alpha_curve: Some((keys: [(t: 0.0, value: 0.0), (t: 0.12, value: 1.0), (t: 1.0, value: 0.0)])),
rotation: (-40.0, 40.0),
rotation_curve: Some((keys: [(t: 0.0, value: 0.0), (t: 1.0, value: 35.0)])),
```

`alpha_curve` multiplies the colour's alpha; `rotation` is a random turn at birth and
`rotation_curve` the degrees added over life. `speed_curve` multiplies how fast a particle moves
and `drag_curve` its drag; an emitter with either is stepped on the CPU (1/120 s steps, so the
same frame times give the same paths) rather than placed in closed form. Curves are baked into 64
samples an emitter, read the same way by the compute pass and the CPU, so both tiers draw the
same picture. An emitter with none of these draws exactly as it did before them.

## Flipbooks and soft particles

A `flipbook` plays the texture as a sprite sheet, left to right and top to bottom, once over a
particle's life or at `fps` frames a second (looping), crossfading between frames with
`blend`. `soft` is the metres over which a particle fades where it meets the scene behind it,
so smoke shows no hard line on the ground:

```ron
texture: Some("textures/smoke_sheet.tga"),
flipbook: Some((columns: 4, rows: 2, blend: true)),
soft: 0.4,
```

Both work on both tiers and on lit and unlit particles. Soft particles read the depth pre-pass,
which a frame with any of them runs.

## Collision and sub-emitters

```ron
collision: Some((response: Bounce, bounce: 0.3, friction: 0.1, physics: true, layers: ["world"])),
sub_emitters: [(on: Collision, particles: "effects/spark.particles.ron", count: 2)],
```

`collision` decides what a particle does where it meets something: `Bounce` (keeping `bounce`
of the speed into the surface and losing `friction` of the speed along it), `Stick` or `Die`.
With `physics: true` particles are tested against the physics scene's colliders on `layers`
(every layer if empty), on the CPU on every tier: they are what the game sees, and they fire
events. With `depth: true` they are tested against the frame's depth on the Full tier: rain
that splashes on whatever the camera sees, with no collider needed. The GPU finds the particles
behind the depth, and the emitter bounces, sticks or kills them a frame or two later, when the
GPU's answer comes back, with the same response the physics test gives (the drawing keeps them
out of the floor in the meantime). Because it follows what the camera sees and how quickly the GPU
answers, a depth collision does not replay exactly; use `physics` for anything gameplay reads.
The Downlevel tier has no depth collision and draws such particles without it.

A sub-emitter is another emitter, from its own `*.particles.ron` file, fired at a particle's
`Birth`, `Death` or `Collision`: `count` of its particles where the event was, given
`inherit_velocity` of the particle's velocity. Its particles are drawn beside the emitter's own
and are seeded from it, so they replay. Sub-emitters may have sub-emitters, three levels deep.

## Meshes and streaks

`mesh` draws each particle as a mesh instead of a billboard -- debris, leaves, shell casings --
through the ordinary vertex path, lit and shadowed, scaled by the particle's size, tinted by its
colour and faded by its alpha (as an [appearance override](appearance.md) fades a model):

```ron
mesh: Some((mesh: Gltf("models/shard.glb"), orient: Tumble)),
```

`orient: Tumble` turns it by the particle's turn about an axis across the way it was thrown;
`Velocity` points its +Y along its velocity. Mesh particles are placed on the CPU on both tiers.

`stretch` lays a billboard along its velocity as the screen sees it: its length grows by its
speed times `stretch` seconds, its head where the particle is and the rest trailing behind, so
sparks streak and rain falls in lines. The Full tier works the velocity out on the GPU as the
CPU does, and both draw the same.

## Trails

A trail is a ribbon through the points something has passed, each kept for `lifetime` seconds,
wide and coloured from its head (where the thing is now) to its tail as `width` and the colours
or their curves say. A particle's trail is `trail` on its emitter, tinted by the particle; an
entity's is `trail` on the entity -- a sword's tip, a car's lights -- and follows the entity
wherever its parents take it:

```ron
(name: Some("Tail light"), transform: (translation: (0.0, 0.6, -2.1)),
 trail: Some((lifetime: 0.5, min_distance: 0.1, width: (0.15, 0.0),
              color_start: (3.0, 0.2, 0.1, 1.0), color_end: (3.0, 0.2, 0.1, 0.0)))),
```

| Field | Default | |
|---|---|---|
| `lifetime` | `0.5` | Seconds a point lasts |
| `min_distance` | `0.05` | Metres the head moves before it leaves a point |
| `max_points` | `64` | The oldest go first |
| `width`, `width_curve` | `(0.1, 0.0)` | Metres at the head and the tail, or a curve along it |
| `color_start`, `color_end`, `color_gradient`, `alpha_curve` | white to transparent | Along the trail |
| `texture` | the soft dot's middle | Stretched head to tail |
| `additive` | `true` | |
| `inherit_color` | `true` | A particle's trail takes the particle's colour too |

The ribbon faces the camera, widened in the vertex shader the way hair's strands are. Trails are
built on the CPU, so both tiers draw the same ones.

## The particle editor

The editor's **Particles** tab edits a `*.particles.ron` file (double-click one in the Content
panel, or **New Particles** on a folder) or the selected entity's emitter. Its preview runs the
emitter on the CPU from a fixed seed: play, pause, restart, loop, and a timeline that shows
exactly what playing to that time shows. It draws the emitter's bounds -- what the rooms cull it
by -- and every curve and gradient, trails' included, is edited with one widget: drag a key,
double-click to add one, right-click to remove it. **Save** writes the file, or **Apply** the
entity, as an undo step.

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

## Fewer particles on a slower card

A game's graphics presets turn particles down with the `particle_density` graphics setting
([Graphics presets](scalability.md)): `set_graphics("particle_density", 0.5)` draws half of
every emitter's live particles. Which half is a stable hash of each particle's number in its
emitter, so a particle is drawn for the whole of its life or not at all, and a lower setting
keeps a subset of a higher one: a preset change thins a fire rather than reshuffling it. Trails
and mesh particles are thinned with their particles.

Only what is drawn changes. Every particle is still simulated, so replays, game reports,
`particle_count` and physics collisions are the same at every density.

Two kinds of emitter are left whole:

- one whose description says `keep_density: true`, for an effect the game must show: a muzzle
  flash of one particle, a hit marker, a pickup's sparkle;
- one whose particles collide with the frame's depth (`collision: (depth: true)`), whose hits
  come back into the simulation.

An emitter's own cap and spawn box are fields too (`max_particles`, `area`), for a game that
wants to scale one effect by hand; see *From code* below.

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

`particle_count(entity)` and `particle_state_hash(entity)` (ABI 1.49) read an emitter's live
particles, its sub-emitters' with them, and their hash, as the game report counts and hashes a
named emitter: for a test comparing two runs of an effect.

## Effects: module stacks (Phase 76)

An effect (`*.fx.ron`) is one or more emitters, each a **spawn**, an **update** and a **render**
stack of modules. An entity names one with `effect`:

```ron
(
    name: Some("Fire"),
    effect: Some("effects/fire.fx.ron"),
)
```

Its first emitter is the entity's own; the others are children named `<entity>/<emitter>`
(`Fire/smoke`), which gameplay finds by name and the game report hashes like any named emitter.

```ron
(
    emitters: [
        (
            name: "flames",
            spawn: [Rate(60.0), Capacity(160), Lifetime((0.5, 0.9)), Speed((0.6, 1.2)),
                    Cone(direction: (0.0, 1.0, 0.0), spread: 12.0)],
            update: [Gravity((0.0, 1.2, 0.0)), Drag(0.6)],
            render: [Size((0.35, 0.05)),
                     SizeOverLife(Smooth([(time: 0.0, value: 0.2), (time: 1.0, value: 0.05)])),
                     Additive(true),
                     Light((color: (1.0, 0.55, 0.2), intensity: 60.0, range: 3.0,
                            max_lights: 6, fade_with_alpha: true))],
        ),
    ],
    budget: (particles: Some(400), lights: Some(8), cpu_ms: Some(1.0)),
)
```

Every field this chapter describes is one **built-in module**:

- spawn: `Rate`, `Burst`, `Capacity`, `Lifetime`, `Speed`, `Cone`, `Flat`, `Area`, `Rotation`,
  `InheritWind`, `Duration`, `StartStopped` and `DespawnWhenDone`;
- update: `Gravity`, `Drag`, `SpeedOverLife`, `DragOverLife`, `Collision` and `SubEmitter`;
- render: `Size`, `SizeOverLife`, `Color`, `ColorOverLife`, `AlphaOverLife`,
  `RotationOverLife`, `Texture`, `Additive`, `Lit`, `KeepDensity`, `Heat`,
  `BlocksThermal`, `Flipbook`, `Soft`, `Mesh`, `Stretch` and `Trail`.

A curve module takes `Linear` keys or a `Smooth` curve with tangents (the sequencer's curve
type). An emitter's stacks **lower** to the particle settings above, so an effect runs on the same
simulation. A later module of a kind replaces an earlier one, and the editor marks the earlier
one.

**Converting.** A `*.particles.ron` converts to an effect that lowers back to exactly the same
settings, so it simulates and renders byte for byte as it did. Every emitter in the samples is
tested this way. Anything that names an effect may name a `*.particles.ron` directly; the
Particles tab and `effects.convert` write the `*.fx.ron`.

**CPU modules.** A CPU module is a function of a graph function library, run for each particle on
the fixed step through the graph VM, in the spawn or the update stack:
`Cpu((graph: "modules/drift.graph.ron", function: "Update"))`. Its inputs and outputs are matched
by name:

- in: `position`, `velocity`, `age`, `lifetime`, `life`, `delta`, `time`, `id` and `random`;
- out: `velocity`, `position`, `lifetime` and `kill`.

It gives the same particles at any thread count and in either language, so it may affect
gameplay.

**GPU modules.** A GPU module is a material function graph. Its Function Inputs are `Position`,
`Velocity`, `Color`, `Age`, `Life`, `Size`, `Random` and `Time`, and its outputs are `Color`,
`Size` and `Offset`. The material compiler turns it into a compute kernel that naga validates, held
to the material CPU evaluator under the tools' `--verify`. It is visual only, and may not sample
textures or read the frame. An effect compiles its GPU modules when it loads, and the debugger
shows their size; drawing them in the renderer's particle pass is still to come.

**Grids.** A `Grid` module simulates smoke or a simple fluid on a 2D or 3D grid on the Full tier:
advection, buoyancy and a pressure projection, with neighbour queries for particle fluids. The
Downlevel tier keeps CPU particles at `downlevel_fraction` of the count instead. So far the solver runs
only in `ackee_fx`: the engine does not yet run or draw a grid in a game.

**Light.** A `Light` module makes up to `max_lights` of the emitter's particles point lights
through the clustered lights, each in its particle's colour. At most 64 particle lights a frame
are kept, the nearest to the camera. `Lit` particles take the cluster's lights and the light
probes, forward, on both pipelines.

**Data channels.** An effect with a `channel` makes the entity naming it a pool. Gameplay writes
small events (an impact, a footstep) to the channel by name. Each frame the nearest are taken
within the channel's `events_per_second` and `max_particles`, the ones past `cull_distance` from
the camera are dropped, and each taken event bursts `particles_per_event` from the pool's emitter.

```ron
channel: Some((name: "impacts", particles_per_event: 6, events_per_second: 120.0,
               max_particles: 1024, cull_distance: 60.0)),
```

Gameplay writes with `ctx.write_channel("impacts", position, normal, strength)` (strength 0 to
1 scales the burst; C++ `write_channel(name, position, normal, strength = 1.0f)`) and reads what
the channel did with `ctx.channel_stats("impacts")`: how many events were written, taken,
culled and over budget, and the particles alive (ABI 1.51). Graphs have **Write To Channel** and
the pure **Channel Stats** under Effects. A write is refused in a parallel tick and answers false
when no loaded effect declares the channel. Rust engine code calls
`ackee_engine::effects::write_channel(world, "impacts", event)`.

**The debugger.** Opening a `*.fx.ron` in the Particles tab shows:

- its stacks, edited a module at a time;
- a preview with an exact timeline scrubber (scrubbing re-simulates in the fixed steps playing
  takes);
- a table of each emitter's live particles, capacity, CPU cost (ms and fps), GPU module size and
  lights;
- warnings for an emitter at its capacity and for an effect past its `budget`.

The `effects.*` MCP tools do the same for an assistant.

The [fire-and-smoke sample](samples.md) (`samples/fire_smoke_*`) has all of it: flames that light
the stones, smoke a CPU module swirls, and embers with a GPU module. See
[ADR 0121](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0121-effect-graphs.md).
