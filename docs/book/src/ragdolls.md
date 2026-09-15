# Ragdolls

A ragdoll gives a skinned character's bones physics bodies. The bodies can follow the
animation, fall loose, or be motored toward the animation, and the character can get back
up. They live inside the physics world (they are not entities): a ray or contact that hits one
names the character entity and the bone.

```ron
(
    name: Some("Guard"),
    mesh: Some(Gltf("models/guard.gltf")),
    ragdoll: Some((mode: Kinematic, strength: 1.0)),
)
```

Every skinned mesh has an animator; `ragdoll` adds the bodies. Without an `asset`, the ragdoll
is generated from the skeleton (see below). The settings:

- `asset`: a `*.ragdoll.ron` file, relative to the asset directory.
- `mode`: how the ragdoll starts (`Kinematic`, `Dynamic`, `Powered` or
  `Partial(root_bone: "spine")`).
- `strength` (0 to 1) scales the motors of powered and partial modes; `balance` (0 to 1) adds
  a spring holding the root bone to its animated orientation while powered.
- `total_mass` in kilograms for a generated ragdoll (a file carries its own).
- `get_up_face_down_clip` and `get_up_face_up_clip`: the clips a get-up plays (`GetUpFront`
  and `GetUpBack` by default).
- `network`: how a replicated entity's ragdoll plays on clients, `Cosmetic` (the default) or
  `Replicated` (see [Networking](#networking)).

## Modes

| Mode | Bodies | Use |
|---|---|---|
| `Kinematic` | Follow the animation, carrying its velocity | The default: the character pushes things and is ready to hand over |
| `Dynamic` | Fall freely; the animation follows them | Deaths and knockdowns, starting from the animation's velocity |
| `Powered` | Motored toward the animation's local bone rotations | Hit reactions and stumbles that keep the character's shape |
| `Partial { root_bone }` | Powered (or loose with `strength` 0) from a bone down; kinematic above | An upper-body reaction while the legs keep walking |

Gameplay code switches modes, reads the state, shoots bones and gets characters up. A hit
reaction from a shot, in both languages:

```rust
// Rust
if let Some(shot) = ctx.raycast_bone(origin, direction, 100.0, Some(me), LayerMask::ALL)
    && let Some(bone) = shot.bone
{
    let target = shot.hit.entity;
    ctx.ragdoll_set_mode(target, RagdollMode::Partial { root_bone: "spine".into() }, 0.1);
    ctx.ragdoll_apply_impulse(target, bone, direction * 20.0, shot.hit.point);
}
```

```cpp
// C++
if (const auto shot = raycast_bone(origin, direction, 100.0f, entity()); shot && shot->bone) {
    ragdoll_set_mode(shot->hit.entity, ackee::RagdollMode::Partial, 0.1f, "spine");
    ragdoll_apply_impulse(shot->hit.entity, *shot->bone, direction * 20.0f, shot->hit.point);
}
```

`ragdoll_set_mode(entity, mode, blend_seconds)` blends the visible pose between the animation
and the bodies over that time; `ragdoll_state(entity)` reports the mode, blend, bone count and
whether a get-up is running; `ragdoll_set_strength(entity, strength, balance)` tunes the
motors; `ragdoll_bone_index(entity, name)` and `ragdoll_bone_transform(entity, bone)` find and
place bones; `ragdoll_get_up(entity, seconds)` starts a get-up. Bones are numbered as in the
asset. Engine code has the same on the `Ragdoll` component (`set_mode`, `apply_impulse`,
`get_up`, `bone_transform`) and `RayHit::bone`.

Motors are PD torques on each bone toward the animated rotation relative to its parent,
scaled by the bone's inertia, its `drive` and the ragdoll's `strength`. They act on the bone
alone, like a puppet string, which keeps a branching chain stable at 60 steps a second.

## Getting up

`Ragdoll::get_up(seconds)` brings a fallen character back: it plays the face-down or face-up
clip by which way the root bone faces, moves the entity under the root bone (on the ground,
turned to where the head points), and blends the pose from the bodies to the clip over
`seconds`. The bodies follow the blended pose meanwhile and stay kinematic afterwards, and the
pose ends exactly on the animation. Author the two clips lying along the character's -Z, head
away from the origin.

## The asset

`*.ragdoll.ron` lists, for each bone that gets a body, its shape (a capsule along the shape's
Y, a box or a sphere), the shape's offset and rotation in the bone's space, its share of the
total mass, the joint to its parent bone (swing limits about the joint's Y and Z, twist about
the bone, in degrees) and its motor `drive`:

```ron
(
    total_mass: 70.0,
    bones: [
        (bone: "hips", shape: Box(half_extents: (0.14, 0.08, 0.09)), offset: (0.0, 0.08, 0.0), mass_share: 0.15),
        (bone: "thigh.L", shape: Capsule(half_height: 0.13, radius: 0.07), offset: (0.0, -0.2, 0.0),
         mass_share: 0.1, joint: Some((swing1: 80.0, swing2: 60.0, twist: (-30.0, 30.0))), drive: 1.0),
    ],
)
```

Bones not listed keep animating relative to the nearest listed ancestor; exactly one bone is
the root (no listed ancestor). The file is checked against the skeleton when the character
spawns and when the game is cooked.

## Generation

Without an asset, `ackee_ragdoll::generate` builds one from the skeleton and the mesh's skin
weights. It recognises humanoid bones by name under Mixamo (`mixamorig:LeftForeArm`),
Unreal (`lowerarm_l`), VRM (`J_Bip_L_LowerArm`, `leftLowerArm`) and Blender (`forearm.L`)
naming: hips, spine, chest, neck, head, upper and lower arms, hands, upper and lower legs and
feet. Each gets a capsule from its joint to the child that continues the chain (a sphere for
the head, a box for the hips, spine and chest), sized from the vertices skinned mostly to it,
with humanoid mass shares, joint limits and drives. Fingers, toes and twist bones get no body.
A skeleton with no recognised names gets a capsule per joint with generic limits.

## In the editor

The inspector's Ragdoll section generates the asset, shows the skeleton with its bones, edits
every bone's shape and limits in the file with undo, and previews the ragdoll falling in a
copy of the scene; the scene view outlines the bones and their limits. See
[The editor](editor.md).

## Networking

A ragdoll on a [replicated](networking.md) entity is driven on the server; gameplay changes
its mode, shoves it and gets it up there, as in single-player. What clients see depends on
the ragdoll's `network` setting:

- **`Cosmetic`** (the default): the server sends what was done to the ragdoll (each mode
  change, impulse and get-up) to the clients the entity is relevant to, reliably and in
  order, and each client does the same to its own copy, which then falls by itself. Ten times
  a second the server also sends where its root bone is, and a client's root bone is pulled
  gently toward it, so the bodies end up in the same place even when the limbs land a little
  differently. It costs a few bytes per hit.
- **`Replicated`**: for ragdolls gameplay depends on (a body blocking a door, a corpse to
  loot). While it is not kinematic, the server sends its root bone's position and every
  bone's rotation (smallest-three quaternions, about four bytes a bone) ten times a second,
  and clients show that pose with every body kinematic, blending from one pose to the next.
  Once the server's ragdoll is kinematic again (a get-up has finished), clients let go and
  blend back to the animation, which replicates as usual.

Either way the mode itself replicates, so a late-joining client sees a fallen ragdoll fall.
Clients never send ragdoll commands: a client's own calls change only its copy.

## In the frame

Each fixed step: the animator samples (ragdolls sample on fixed steps), the ragdoll drives its
bodies from that pose, physics steps, and the bodies are read back into the animator as
per-joint overrides. The frame update then builds the skinning palette from the blended pose.
Snapshots and rewinds include the bodies.
