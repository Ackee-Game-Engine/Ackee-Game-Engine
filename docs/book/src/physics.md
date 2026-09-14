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
| `shape` | `Cuboid(half_extents: (0.5, 0.5, 0.5))` | See [Shapes](#shapes) |
| `material` | none | A physics material file that replaces the next five fields |
| `friction` | `0.7` | |
| `restitution` | `0.0` | Bounciness |
| `density` | `1.0` | Kilograms per cubic meter |
| `friction_combine`, `restitution_combine` | `Average` | See [Physics materials](#physics-materials) |
| `sensor` | `false` | Detects overlaps without colliding |
| `layer` | `"default"` | See [Collision layers](#collision-layers) |

An entity with a collider but no rigid body is fixed.

### Shapes

| Shape | |
|---|---|
| `Cuboid(half_extents: (x, y, z))` | A box |
| `Ball(radius: r)` | |
| `Capsule(half_height: h, radius: r)` | Along Y |
| `Cylinder(half_height: h, radius: r)` | Along Y |
| `Cone(half_height: h, radius: r)` | Along Y, base down |
| `RoundCuboid(half_extents: (x, y, z), border_radius: b)` | A box with rounded edges, `b` larger all round |
| `ConvexHull(mesh: "models/rock.gltf")` | The convex hull of the model's first mesh, for dynamic props |
| `TriMesh(mesh: "models/level.gltf")` | The model's first mesh, triangle by triangle, for static level geometry |
| `HeightField(size: (x, y, z), rows: n, columns: m, heights: [...])` | A grid of `n` rows along Z and `m` columns along X, listed row by row from -Z; each height is multiplied by `y` |

The sizes of the primitive shapes are absolute: they don't follow the transform's scale. Mesh
shapes are the model scaled by the entity's world scale, so they match what it renders. Cooking
builds each `ConvexHull` model's hull once and stores it in the pack; loose files build it when
the scene loads. Triangle meshes are best left without a rigid body (fixed): moving ones collide
poorly.

### Compound bodies

A body can be built from several shapes: give the parent a `rigid_body` and each child a
`collider` (and no `rigid_body` of its own). The children's colliders join the parent's body at
their offsets. The body's mass and center of mass come from all of them, and it moves as one
piece. Contacts and ray hits name the child whose collider was touched.

```ron
(
    name: Some("Cart"),
    rigid_body: Some(()),
    children: [
        (transform: (translation: (0.0, 0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (1.0, 0.25, 0.5))))),
        (transform: (translation: (-0.8, 0.0, 0.0), rotation: (90.0, 0.0, 0.0)), collider: Some((shape: Cylinder(half_height: 0.1, radius: 0.3)))),
        (transform: (translation: (0.8, 0.0, 0.0), rotation: (90.0, 0.0, 0.0)), collider: Some((shape: Cylinder(half_height: 0.1, radius: 0.3)))),
    ],
)
```

A `mass` on the parent's rigid body applies to the parent's own collider, if it has one; the
children add their density's worth.

### Physics materials

Surfaces that feel the same can share a material file:

```ron
// ice.physmat.ron
(friction: 0.02, restitution: 0.1, density: 0.9, friction_combine: Min)
```

```ron
collider: Some((shape: Cuboid(half_extents: (5.0, 0.1, 5.0)), material: Some("ice.physmat.ron"))),
```

When two colliders touch, their friction (and restitution) combine by a rule: `Average` (the
default), `Min`, `Multiply` or `Max`. If the two colliders ask for different rules, the one later
in that list wins, so an icy `Min` floor stays slippery under any shoe and a `Max` ball bounces
off anything.

## Collision layers

Layers decide what collides with what. A project lists up to 32 in `ackee.toml`, and the pairs
that don't collide:

```toml
[physics.layers]
names = ["player", "enemy", "pickup", "debris"]
ignore = [["player", "pickup"], ["debris", "debris"]]
```

Layer `default` always exists and is where colliders go unless they name one. Every pair of
layers collides except the pairs in `ignore`; a layer paired with itself ignores its own kind.

```ron
collider: Some((shape: Ball(radius: 0.3), layer: "debris")),
```

Ignored pairs don't touch, push each other, or report contacts, and a sensor doesn't notice a
layer its own layer ignores. A collider naming an unknown layer is on `default` (with a warning).
In the editor, **Project > Project Settings** has the layer list and a matrix of checkboxes,
applied to the open scene as you click; the collider inspector picks a collider's layer.

Queries can be limited to some layers (engine code, and gameplay code from ABI 1.5):

```rust
let layers = physics.collision_layers();
let hit = physics.raycast_layers(origin, direction, 50.0, None, layers.mask(&["enemy", "default"]));
let pickups = physics.overlapping_layers(sensor, layers.mask(&["pickup"]));
```

A query's mask only picks which layers it hits, whatever those layers collide with. Character
controllers stop at what their own layer collides with.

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
