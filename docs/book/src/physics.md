# Physics

Ackee uses [rapier](https://rapier.rs) with a fixed 60 Hz step. Physics is set up in the scene;
gameplay code moves bodies and asks questions.

## Bodies and colliders

```ron
(
    name: Some("Crate"),
    mesh: Some(Cube),
    rigid_body: Some((kind: Dynamic, linear_damping: 0.1)),
    collider: Some((shape: Cuboid(half_extents: (0.5, 0.5, 0.5)), friction: 0.8)),
)
```

`rigid_body`:

| Field | Default | |
|---|---|---|
| `kind` | `Dynamic` | `Dynamic` (simulated), `Fixed` (never moves) or `Kinematic` (moved by code) |
| `mass` | from density | `Some(kg)` to override |
| `linear_damping`, `angular_damping` | `0.0`, `0.05` | |
| `lock_rotations` | `false` | |
| `linear_velocity`, `angular_velocity` | zero | Initial velocity |

`collider`:

| Field | Default | |
|---|---|---|
| `shape` | `Cuboid(half_extents: (0.5, 0.5, 0.5))` | `Cuboid(half_extents: ...)`, `Ball(radius: ...)` or `Capsule(half_height: ..., radius: ...)` |
| `friction` | `0.7` | |
| `restitution` | `0.0` | Bounciness |
| `density` | `1.0` | |
| `sensor` | `false` | Detects overlaps without colliding |

Collider sizes are absolute: they don't follow the transform's scale. An entity with a collider
but no rigid body is fixed.

## Moving things

```rust
ctx.apply_impulse(crate_entity, Vec3::new(0.0, 5.0, 0.0));
ctx.set_velocity(ctx.entity(), Vec3::new(2.0, 0.0, 0.0));
```

For kinematic bodies, set the transform each frame; the engine moves the body to match.

## Character controllers

A `character_controller` moves a capsule through the level, sliding along walls, climbing
steps and slopes, and pushing dynamic bodies:

```ron
character_controller: Some((max_slope_degrees: 45.0, step_height: 0.3, snap_to_ground: 0.2, push_strength: 1.0)),
```

```rust
// Rust
if let Some(result) = ctx.move_character(desired_offset, dt) {
    grounded = result.grounded;
}
```

```cpp
// C++
if (const auto result = move_character(desired_offset, dt)) {
    grounded = result->grounded;
}
```

`desired_offset` is how far you want to move this frame, including gravity you apply yourself.

## Queries

- `raycast(origin, direction, max_distance, exclude)` returns the closest solid hit (entity,
  distance, point), ignoring sensors and the excluded entity.
- `overlaps()` lists the entities touching this entity's sensor collider. Pickups and the
  Blaster ship use it.

## Rewinding and determinism

Engine code can copy the simulation and go back to it:

```rust
let snapshot = physics.snapshot(&world); // bodies, contacts, and simulated transforms
// ... simulate ...
physics.restore(&mut world, &snapshot); // re-simulating from here gives identical results
let hash = physics.world_hash();         // fingerprint of every body's pose and velocity
```

Re-simulating from a snapshot is bit-exact on the same build. For results that match across
Windows, Linux and macOS (lockstep games, and predicted networking later), ask for
deterministic physics in `ackee.toml`:

```toml
[physics]
deterministic = true
```

Deterministic math is slower, so it is a separate player build:

```sh
cargo build --release -p ackee_player --features deterministic
```

`ackee run` and `ackee package` refuse to use a player built without it for such a project.
`ackee_player --build-features` shows what a player was built with.
