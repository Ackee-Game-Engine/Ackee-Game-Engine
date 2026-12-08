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
| `lock_rotations` | `false` | Locks all rotation |
| `linear_velocity`, `angular_velocity` | zero | Initial velocity |
| `gravity_scale` | `1.0` | `0` floats, `2` falls twice as hard, negative rises |
| `ccd` | `false` | Continuous collision detection, for fast small bodies |
| `soft_ccd` | `0.0` | A cheaper prediction distance in meters that catches most tunnelling |
| `lock_translation`, `lock_rotation` | none | `(x: true, ...)`: world axes the body can't move along or turn about |
| `dominance` | `0` | -127 to 127; in contacts the higher body isn't pushed |
| `can_sleep` | `true` | Whether the body may sleep when it comes to rest |
| `start_asleep` | `false` | Hang still until something touches or pushes it |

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
| `force_event_threshold` | none | Newtons; publish `ContactForce` events when pushed harder |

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
poorly. A concave model can be a moving one as a [compound](#compound-bodies) of the convex pieces
`collider: Decompose` in its import settings cuts it into ([Mesh tools](small-cards.md#mesh-tools)).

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

## Joints

A `joint` connects an entity's body to another entity's body, named by its scene `id`, or to
the world when `other` is left out:

```ron
(id: Some(3), name: Some("Door frame"), collider: Some((shape: Cuboid(half_extents: (0.1, 1.0, 0.1))))),
(
    name: Some("Door"),
    transform: (translation: (0.5, 1.0, 0.0)),
    rigid_body: Some(()),
    collider: Some((shape: Cuboid(half_extents: (0.5, 1.0, 0.05)))),
    joint: Some((
        other: Some(3),
        kind: Revolute(limits: Some((0.0, 110.0))),
        anchor: (-0.5, 0.0, 0.0),   // the hinge, in the door's space
        axis: (0.0, 1.0, 0.0),      // turning about Y
        motors: [(axis: AngularX, target_position: 0.0, stiffness: 20.0, damping: 4.0)],
    )),
),
```

The joint's frame sits at `anchor` with its X axis along `axis`, and is fixed to both bodies
where they are when the joint is made, so a joint starts at position 0. `other_anchor` puts the
other side's anchor somewhere else (in the other entity's space, or the world's), for example
to pull a rope taut.

| `kind` | Allows |
|---|---|
| `Fixed` | Nothing: the bodies move as one |
| `Revolute(limits: Some((min, max)))` | Turning about `axis`, within the limits in degrees (`None` for free) |
| `Prismatic(limits: ...)` | Sliding along `axis`, within the limits in meters |
| `Distance(min: a, max: b)` | Anchors between `a` and `b` meters apart |
| `Rope(max: b)` | Anchors at most `b` meters apart |
| `Spherical(swing1: ..., swing2: ..., twist: ...)` | A ball joint: swinging up to `swing1` and `swing2` degrees about the frame's Y and Z, and twisting within `twist` about `axis` |
| `Generic(axes: (...))` | Each of linear X, Y, Z and angular X, Y, Z `Locked`, `Free` or `Limited((min, max))` |

Other fields:

- `motors`: drive an axis (`LinearX` ... `AngularZ`, where X is `axis`) toward
  `target_position` and `target_velocity` with `stiffness` and `damping`, up to `max_force`.
  `model: Acceleration` (the default) scales them by the bodies' masses, so the same values
  work for a crate and a car; `Force` uses them as they are.
- `break_force`: the joint breaks when its force passes this many newtons.
- `solver: Multibody`: solve the joint in reduced coordinates. Chains (ropes, ragdoll limbs)
  stay exactly together, but multibody joints must form a tree (no loops, one parent per body)
  and can't break. The default `Impulse` solver can form loops and break, but long stiff
  chains stretch a little; `Physics::set_solver_iterations` (default 4) tightens them.
- `collide_connected`: let the two bodies collide with each other (off by default).

An entity has one joint. A body that needs more (the last plank of a bridge, tied to both its
neighbour and a post) gets a collider-only child for each extra joint: the child is part of
the body, and its joint acts on it.

Gameplay code reads a joint with `joint_position(entity, axis)` (meters or radians from where
it started; `JointAxis::AngularX` for a hinge, `LinearX` for a slider) and retargets a motor
with `set_joint_motor_target(entity, axis, position, velocity)`, keeping its stiffness and
damping:

```rust
// Rust: open the door at 90°/s.
ctx.set_joint_motor_target(door, JointAxis::AngularX, 0.0, 90f32.to_radians());
let angle = ctx.joint_position(door, JointAxis::AngularX).unwrap_or(0.0);
```

```cpp
// C++
set_joint_motor_target(door, ackee::JointAxis::AngularX, 0.0f, 90.0f * 3.14159f / 180.0f);
const float angle = joint_position(door, ackee::JointAxis::AngularX).value_or(0.0f);
```

Engine code has the same through `Physics`, plus `joint_anchor_distance`, `joint_swing` and
the frame's `broken_joints()`; gameplay code hears about breaks through the `JointBroken`
event (below).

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

Queries can be limited to some layers with a mask built from layer names:

```rust
// Rust
let enemies = ctx.layer_mask(&["enemy", "default"]);
let hit = ctx.raycast_layers(origin, direction, 50.0, None, enemies);
let pickups = ctx.overlaps_layers(ctx.layer_mask(&["pickup"]));
```

```cpp
// C++
const auto hit = raycast_layers(origin, direction, 50.0f, std::nullopt, layer_mask({"enemy", "default"}));
const auto pickups = overlaps_layers(layer_mask("pickup"));
```

Masks combine with `|`; `LayerMask::ALL` (Rust) and `ackee::LayerMask::all()` (C++) name every
layer, and an unknown name adds nothing. Engine code does the same with
`physics.collision_layers().mask(&[...])`, `Physics::raycast_layers` and `overlapping_layers`.

A query's mask only picks which layers it hits, whatever those layers collide with. Character
controllers stop at what their own layer collides with.

## Moving things

```rust
ctx.apply_impulse(crate_entity, Vec3::new(0.0, 5.0, 0.0));
ctx.set_velocity(ctx.entity(), Vec3::new(2.0, 0.0, 0.0));
```

For kinematic bodies, set the transform each frame; the engine moves the body to match.

The full set, in both languages:

- `add_force(entity, force)`, `add_force_at_point(entity, force, point)` and
  `add_torque(entity, torque)` push during the next fixed step only; call them every fixed
  tick (`on_fixed_tick`) for a steady push, such as a thruster or a hover spring.
- `apply_impulse`, `apply_impulse_at_point` and `apply_torque_impulse` change the velocity at
  once: an off-center impulse both moves and spins the body.
- `angular_velocity` / `set_angular_velocity`, in radians per second about each world axis.

```rust
// Rust: a thruster, every fixed tick.
fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, _step: f32) {
    let me = ctx.entity();
    ctx.add_force(me, Vec3::new(0.0, 12.0, 0.0));
    if ctx.action_pressed("Kick") {
        ctx.apply_impulse_at_point(me, Vec3::new(2.0, 0.0, 0.0), ctx.transform().translation + Vec3::Y * 0.5);
    }
}
```

```cpp
// C++
void on_fixed_tick(float) override {
    add_force(entity(), {0.0f, 12.0f, 0.0f});
    if (action_pressed("Kick")) {
        apply_impulse_at_point(entity(), {2.0f, 0.0f, 0.0f}, get_transform().translation + ackee::Vec3{0.0f, 0.5f, 0.0f});
    }
}
```

Engine code has these on `Physics` too, plus `gravity_scale` / `set_gravity_scale`, `set_ccd`,
`set_locked_axes`, `set_dominance` and `is_sleeping` / `set_sleeping` (the scene settings
above cover those for gameplay code). Changing any of these wakes the body. Velocity along a
locked axis is dropped.

**Friction at runtime.** `Physics::friction(entity)` reads a collider's friction and
`Physics::set_friction(entity, friction)` changes it:

```rust
// Ice over the whole floor while the spell lasts.
physics.set_friction(floor, 0.05);
```

It sets every collider the entity owns — its own, or the one a child contributes to an
ancestor's body — and wakes the body, since a body that had already fallen asleep would go on
sliding on the friction it fell asleep with. It returns whether the entity had a collider at
all. A terrain entity owns its tile colliders too, so one call re-surfaces the whole terrain;
`Physics::set_terrain_tile_friction(terrain, tile, friction)` does one tile, which is how the
weather makes wet ground slippery without rebuilding anything (see the terrain chapter's
[Surface state](terrain.md#surface-state)). Nothing here touches a collider's *shape*, so a
terrain's hash is unaffected.

**Fast objects.** rapier's predictive contacts stop most fast bodies at walls on their own (a
5 cm ball at 200 m/s stops at a 5 cm wall even without CCD). Turn on `ccd` for bullets and other
small fast bodies to be sure, including when they spin; `soft_ccd` is a cheaper middle ground.

**Dominance.** Contacts between bodies of different dominance only move the lower one. The
higher body keeps its motion, and the lower one is pushed out of its way rather than given the
higher body's speed, so it can briefly overlap it.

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

**Riding.** A character that ends a move standing on a kinematic body -- a lift, a train, a
turning platform moved by its transform -- is carried by it: the next move first takes it
wherever the body took the point it stood on (turning it with the body too), then applies
`desired_offset`. It arrives with a lift and doesn't slide on a train. Walking off the edge
ends the ride. Fixed ground and dynamic bodies don't carry anyone.

**Crouching.** `resize_character(half_height)` (ABI 1.26; `Physics::resize_character` in engine
code) changes the capsule's
height and keeps its feet where they are. Shrinking always works; growing is refused (it
answers `false` and nothing changes) when the taller capsule would overlap something solid the
character's layer collides with, so standing up under a low ceiling waits until the character
is out from under it.

## Queries

- `raycast(origin, direction, max_distance, exclude)` returns the closest solid hit (entity,
  distance, point, normal), ignoring sensors and the excluded entity; `raycast_layers` adds a
  layer mask.
- `overlaps()` lists the entities touching this entity's sensor collider (`overlaps_layers`
  with a mask, `overlaps_of` for another entity's sensor). Pickups and the Blaster ship use it.
- `overlap_sphere(center, radius, mask)`, `overlap_box(center, half_extents, rotation, mask)`
  and `overlap_capsule(center, half_height, radius, rotation, mask)` answer the same question
  for a shape placed anywhere, at once: no sensor collider and no step. They list the entities
  with solid colliders on the mask's layers that the shape overlaps, each once, in the same
  order a sensor of that shape would report after a step (sensors themselves are left out).
  An explosion's radius or a "is anything in the doorway" check is one call.
- `shape_cast(shape, position, rotation, direction, max_distance, exclude, mask)` sweeps a
  primitive shape (ball, box, capsule, cylinder, cone, rounded box) and returns the first solid
  collider it touches: the entity, how far it travelled, the point and the surface normal, and
  whether it started inside. A capsule cast down from a character finds the ground under its
  whole footprint where a ray would slip off an edge:

```rust
// Rust
let ground = ctx.shape_cast(
    Shape::Capsule { half_height: 0.5, radius: 0.3 },
    feet, Quat::IDENTITY, Vec3::NEG_Y, 0.2, Some(ctx.entity()), LayerMask::ALL,
);
```

```cpp
// C++
const auto ground = shape_cast(ackee::Shape::capsule(0.5f, 0.3f), feet, ackee::Quat::identity(),
                               {0.0f, -1.0f, 0.0f}, 0.2f, entity());
```

Engine code has two more on `Physics`, each limited to the layers in a mask:

- `project_point(point, max_distance, solid, mask)` finds the closest point on a collider.
  With `solid`, a point inside a collider is its own projection.
- `contacts(entity)` lists what the entity's collider touches: the other entity, the normal
  toward it, each contact point with its separation and impulse, and the total impulse.

## Ragdolls

A skinned character's bones can have bodies of their own that follow, replace or are motored
toward its animation, and hits name the bone: see [Ragdolls](ragdolls.md).

## Physics events

After every fixed step, the engine publishes that step's physics events through the event
registry, on both entities involved, under the component name `physics`:

| Event | Arguments | When |
|---|---|---|
| `CollisionBegin`, `CollisionEnd` | other entity | Two solid colliders start or stop touching |
| `TriggerEnter`, `TriggerExit` | other entity | A collider enters or leaves a sensor |
| `ContactForce` | other entity, magnitude (N), force on this entity (N) | A collider with a `force_event_threshold` is pushed harder than it |
| `JointBroken` | other entity (none for the world) | The entity's joint broke |

Engine code subscribes with `ScriptHost::subscribe("CollisionBegin", |event| ...)`, and reads
`Physics::events()`, `force_events()` and `broken_joints()` for the frame. Visual scripting
(Phase 10) builds its collision and trigger nodes on these events.

## Seeing the physics

Press **F3** in a running game (or start the player with `--physics-debug`) to draw every
collider's outline and every joint over the scene; the editor has the same under the
viewport's **Show > Physics Shapes**, which also shows contacts. Dynamic, fixed and kinematic bodies get different
colors, and sleeping bodies are dimmer.

Engine code controls it with the `PhysicsDebugDraw` resource (`enabled`, a `PhysicsDebugMode`
choosing colliders, body axes, joints, contacts and bounding boxes, and `on_top` to draw over
geometry instead of behind it). `Physics::debug_lines(mode)` returns the segments, and
`Renderer::draw_debug_lines` draws any lines for a frame.

## Rewinding and determinism

Engine code can copy the simulation and go back to it:

```rust
let snapshot = physics.snapshot(&world); // bodies, contacts, and simulated transforms
// ... simulate ...
physics.restore(&mut world, &snapshot); // re-simulating from here gives identical results
let hash = physics.world_hash();         // fingerprint of every body's pose and velocity
```

Re-simulating from a snapshot is bit-exact on the same build. For results that match across
Windows, Linux and macOS (lockstep games, and predicted networking with `predict_world`), ask for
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
