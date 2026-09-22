# Rigs and IK

An animation says where the bones go. A rig says where they go *instead*, when the world
disagrees: a foot on a slope the clip knew nothing about, a hand on a door handle the character
is walking past, a head that follows the thing it is interested in, a ponytail that lags behind
the head it hangs from.

A rig is a `*.rig.ron` file named by the character:

```ron
// hero.character.ron
(
    model: "models/hero.glb",
    rig: Some("hero.rig.ron"),
)
```

The solvers run once per fixed step, after the animation graph and the face and before the
ragdoll is driven, and they write their answer back as a **correction** of that step's pose
rather than as a new animation. The next step solves from the animation again. That is what
keeps a look-at's limits limits; see [Animation graphs](animation-graphs.md) for the order of
the whole fixed step.

## The file

Every section is optional, and a file that is one empty pair of brackets is a rig with nothing
to do.

```ron
(
    limbs: [
        (name: "left_arm",  root: "leftUpperArm",  mid: "leftLowerArm",  end: "leftHand",  pole: (0.0, -0.3, 1.0)),
        (name: "right_arm", root: "rightUpperArm", mid: "rightLowerArm", end: "rightHand", pole: (0.0, -0.3, 1.0)),
        (name: "left_leg",  root: "leftUpperLeg",  mid: "leftLowerLeg",  end: "leftFoot",  pole: (0.0, 0.0, -1.0)),
        (name: "right_leg", root: "rightUpperLeg", mid: "rightLowerLeg", end: "rightFoot", pole: (0.0, 0.0, -1.0)),
    ],
    feet: [
        (limb: "left_leg",  toes: Some("leftToes"),  ankle_height: 0.08, max_step: 0.35, max_slope: 0.7),
        (limb: "right_leg", toes: Some("rightToes"), ankle_height: 0.08, max_step: 0.35, max_slope: 0.7),
    ],
    pelvis: Some("hips"),
    pelvis_max_drop: 0.25,
    look_at: [
        (
            name: "head",
            joints: [
                (joint: "upperChest", share: 0.15, limit: 0.25),
                (joint: "neck",       share: 0.4,  limit: 0.5),
                (joint: "head",       share: 1.0,  limit: 0.7),
            ],
            forward: (0.0, 0.0, -1.0),
        ),
        (name: "left_eye",  joints: [(joint: "leftEye",  share: 1.0, limit: 0.6)]),
        (name: "right_eye", joints: [(joint: "rightEye", share: 1.0, limit: 0.6)]),
    ],
    reach: [
        (name: "spine", joints: ["hips", "spine", "chest", "upperChest"], iterations: 16),
    ],
    springs: [
        (name: "ponytail", joints: ["tail1", "tail2", "tail3"], stiffness: 0.08, damping: 0.1, gravity: (0.0, -9.81, 0.0)),
    ],
)
```

### `limbs` — two-bone IK

| Field | | |
|---|---|---|
| `name` | string | What gameplay calls the chain: `ik_target(e, "right_arm", …)` |
| `root`, `mid`, `end` | joint names | Parent, child and grandchild. Anything else is an error naming all three |
| `pole` | vector | The direction the middle joint bends towards, in the character's space |

`pole` is what keeps a knee from bending backwards: the solver pushes the middle joint towards
`mid + pole * 10 m`, so `-Z` (forwards) is a knee and `+Z` with a little `-Y` is an elbow. It is
closed form — two bones, a target, a pole — and reaches an in-range target exactly.

### `feet` — the legs that plant

| Field | Default | |
|---|---|---|
| `limb` | — | The name of a limb in `limbs`; anything else is an error |
| `toes` | none | The toe joint, for the roll |
| `ankle_height` | `0.08` | How far the ankle sits above the sole, metres |
| `max_step` | `0.35` | The furthest above or below the animated height a foot looks for ground |
| `max_slope` | `0.7` | The steepest slope the foot tilts to, **radians** (0.7 rad is about 40°) |

### `pelvis`, `pelvis_max_drop`

The joint that drops when a foot cannot reach its ground, and how far it may drop in metres. A
character standing with one foot on a kerb lowers its hips rather than straightening the low
leg.

### `look_at` — chains that turn to face something

A chain is a list of joints from the base outwards. `share` is how much of the remaining turn
that joint takes, `limit` is how far it may turn from its animated orientation in **radians**,
and `forward` is the last joint's forward axis in the character's space at rest (`-Z` by
default, glTF's forward). The shares are why a look-at reads as a person and not as a doll: the
chest contributes a little, the neck more, the head the rest.

### `reach` — FABRIK chains

A chain of joints, each the parent of the next, solved iteratively (`iterations`, 16 by
default). This is the one to lean a spine towards something the arms alone cannot get to.

### `springs` — chains that swing

| Field | Default | |
|---|---|---|
| `joints` | — | From the root of the chain outwards; the last joint swings nothing and only follows |
| `stiffness` | `0.08` | How hard a bone is pulled back towards where the animation put it, per tick at 60 Hz |
| `damping` | `0.1` | The share of the bone's motion lost per tick at 60 Hz |
| `gravity` | `(0.0, -9.81, 0.0)` | World-space, metres per second squared |

Springs are integrated in **world space** and written back into model space, so walking,
turning and falling all move a ponytail and standing still does not. Bones do not stretch: the
tip is pulled back onto its bone's length every step. Both factors are quoted per tick at 60 Hz
and raised to the power of the tick actually taken, so a project on a different fixed rate looks
the same.

## The rig you get for free

A character that names no `*.rig.ron` still gets one, as long as its joints play recognisable
humanoid roles: `RigAsset::detect` reads the same naming conventions retargeting reads — Mixamo's
`mixamorig:LeftForeArm`, Blender's `forearm.L`, Unreal's `lowerarm_l`, VRM's `leftLowerArm` — and
builds

- `left_arm`, `right_arm`, `left_leg`, `right_leg`, with the legs' `feet` at the defaults above;
- `pelvis` on the hips with `pelvis_max_drop: 0.25`;
- a `head` look-at through upper chest (share 0.15, limit 0.25), neck (0.4, 0.5) and head (1.0,
  0.7);
- a `left_eye` and a `right_eye` look-at, one joint each, limit 0.6.

That is the rig every chapter below assumes. If the skeleton has no recognisable arms, legs or
head, the character gets no rig at all rather than an empty one.

**A rig is only attached when something asks for it**: the character file names a `rig`, or turns
`foot_placement` on, or plays an animation graph. A model that is a skinned mesh with an animator
is untouched, which is why nothing written before this phase changed.

## Pointing a chain at something

Targets are given in **world space** and converted into the character's space every step, so a
character walking past a lever keeps reaching for the lever.

```rust
// Rust
let me = ctx.entity();
if let Some(lever) = ctx.find_entity("Lever")
    && let Some(grip) = ctx.socket_transform(lever, "Grip")
{
    ctx.ik_target(me, "right_arm", grip.0, Some(grip.1), 1.0);
} else {
    ctx.clear_ik_target(me, "right_arm");
}
```

```cpp
// C++
const ackee::Entity me = entity();
if (const auto lever = find_entity("Lever")) {
    if (const auto grip = socket_transform(*lever, "Grip")) {
        ik_target(me, "right_arm", grip->position, grip->rotation, 1.0f);
    }
} else {
    clear_ik_target(me, "right_arm");
}
```

`ik_target(entity, chain, position, rotation, weight)` takes an optional rotation: without one
the end joint keeps the orientation the animation gave it, which is usually what a foot wants
and rarely what a hand does. `weight` is how much of the way to the target the chain goes, so
fading a grab in over a few frames is a weight that rises; zero releases the chain, as
`clear_ik_target` does. Both answer `false` for an entity with no rig and for a chain the rig
has not got — a mistyped chain name is a returned `false`, not a silent nothing.

The same call reaches a `reach` chain: limbs and reach chains share one namespace of targets,
and the rig knows which kind each name is.

## Holding onto another character

A hand on the grip of a rifle another character is carrying is not a world-space point: both
ends move. `ik_target_socket` names the other entity and one of its sockets, and the point is
resolved every step.

```rust
// Rust
ctx.ik_target_socket(me, "left_arm", partner, "Grip", 1.0);
```

```cpp
// C++
ik_target_socket(me, "left_arm", partner, "Grip", 1.0f);
```

The socket is looked up through the same path a torch parented to that socket would take, so the
hand arrives exactly where the torch would be — including the offset the character file gives the
named socket. The other entity need not exist yet: a socket that resolves to nothing this step
simply leaves the chain alone, and the chain takes hold on the step it does resolve.

## Looking at something

```rust
// Rust
let me = ctx.entity();
match ctx.find_entity("Player") {
    Some(player) => {
        let Some(at) = ctx.transform_of(player) else { return };
        let head = at.translation + Vec3::new(0.0, 1.6, 0.0);
        ctx.look_at(me, "head", head, 1.0);
        ctx.look_at(me, "left_eye", head, 1.0);
        ctx.look_at(me, "right_eye", head, 1.0);
    }
    None => {
        ctx.clear_look_at(me, "head");
    }
}
```

```cpp
// C++
const ackee::Entity me = entity();
if (const auto player = find_entity("Player")) {
    const ackee::Vec3 head = get_transform(*player).value_or(ackee::Transform{}).translation
                             + ackee::Vec3{0.0f, 1.6f, 0.0f};
    look_at(me, "head", head, 1.0f);
    look_at(me, "left_eye", head, 1.0f);
    look_at(me, "right_eye", head, 1.0f);
} else {
    clear_look_at(me, "head");
}
```

`look_at(entity, chain, target, weight)` turns the chain by `weight` of the way, and never past
the chain's own limits. Turn a character away from what it is looking at and its head stops at
the limit rather than screwing round: the correction is worked out fresh from each step's
animation, so a limit is a limit however long the target has been behind the character.
`clear_look_at` is the one call here that fails only for an entity with no rig at all — clearing a
chain that is not looking is what the caller asked for either way.

The eyes are separate chains on purpose. A character can hold a conversation with its head and
glance elsewhere with its eyes, and a rig whose model has no eye joints simply has no eye chains.

## Feet on the ground

Foot placement is off by default and costs a ray per foot per fixed step, which a crowd in the
distance should not be paying. Turn it on in the scene:

```ron
(
    name: Some("Guard"),
    character: Some((asset: "characters/guard.character.ron", foot_placement: true)),
),
```

or from gameplay, so a character only pays for it while it is walking on something interesting:

```rust
// Rust
ctx.set_foot_placement(me, on_terrain);
```

```cpp
// C++
set_foot_placement(me, on_terrain);
```

What happens each step, per foot:

1. A ray is cast straight down from `max_step` above the animated ankle, for
   `max_step * 2 + ankle_height` metres, against the physics world. Terrain colliders are in that
   world, so an island, a ramp and a crate are the same query. The character's own bodies are
   excluded.
2. The offset that puts the **sole** — not the ankle — on what the ray found is smoothed through a
   critically damped filter with a time constant of 0.1 s. That is quick enough to follow a step
   onto a kerb and slow enough that a ray flickering between two surfaces does not shake the leg.
3. How much of the correction applies is measured against the character's **lowest** foot: a foot
   the clip has lifted three soles' worth above the lowest one takes none of it. Measuring against
   the character's origin would depend on where the rigger put it, and measuring against the
   ground would half-release both feet for standing on a step, which is the one case this exists
   for.
4. The ankle is tilted to the ground's normal, up to `max_slope`.
5. The deepest foot that still cannot reach its ground drops the pelvis, up to `pelvis_max_drop`.

A foot goes up as readily as down — a kerb is ground above the clip's floor — but only a foot that
has to reach *downwards* drops the pelvis, since that is the case where the leg would otherwise
straighten and leave the sole in the air. The ground ray's collision layers can be narrowed on the
`FootPlacement` component from engine code.

## Sockets

A socket is a named place on the skeleton with an offset, declared in the character file, and it
is how anything rides on a character:

```ron
sockets: [
    (name: "right_hand", joint: "rightHand", translation: (0.0, -0.02, 0.05)),
],
```

A child entity takes it with a `socket` section, and its local transform is overwritten every
frame from the joint's model-space transform — after the animation, the face, the rig *and* the
ragdoll's read-back, so a torch follows a hand that has just gone limp in the same frame:

```ron
(
    name: Some("Torch"),
    mesh: Some(Gltf("models/torch.gltf")),
    socket: Some((joint: "right_hand")),
),
```

Gameplay asks where a socket is with `socket_transform`, which takes either a socket's name or a
joint's name directly:

```rust
// Rust
if let Some((position, rotation)) = ctx.socket_transform(me, "right_hand") {
    ctx.spawn_prefab("prefabs/muzzle_flash.ron", &Transform { translation: position, rotation, ..Default::default() });
}
```

```cpp
// C++
if (const auto muzzle = socket_transform(me, "right_hand")) {
    spawn_prefab("prefabs/muzzle_flash.ron", ackee::Transform{muzzle->position, muzzle->rotation, {1.0f, 1.0f, 1.0f}});
}
```

Joints are looked up before named sockets, so a character that names a socket after one of its
own joints cannot move something that was already hanging there. A name that is neither is
warned about once and then left alone — a typo should be one line in the log, not one a frame.

## Determinism

Everything here repeats. Targets live in `BTreeMap`s and are applied in name order, entities are
walked in entity order, the ground rays are cast against the physics world as it stands after
the last step, the smoothing filters and the springs are stepped by the fixed step alone, and
nothing reads the frame time, the camera or the thread count. A replay of a walk across the
island puts the feet in the same places on every machine and at every thread count, which is what
`ackee parity` compares.

The one thing to know is that foot placement reads the *physics* world, so a character whose
ground is a terrain tile that has not streamed in yet finds no ground and takes no correction.
It picks the ground up on the step the tile arrives.

## What is not here yet

- **Aim offsets** — a pose picked from a pitch and a yaw — are not built. A two-dimensional blend
  space driven from an aim direction does the same job today; see
  [Animation graphs](animation-graphs.md).
- **Hand targets that follow a moving socket with an orientation.** `ik_target_socket` takes the
  socket's position; the end joint's rotation is left to the animation. Use `ik_target` with a
  rotation you work out yourself where the orientation matters.
- **Editor gizmos for rig chains.** The ragdoll has them (see [The editor](editor.md)); the rig's
  chains and limits are edited as text for now.
