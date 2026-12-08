# Skeletal animation

Skinned glTF models play their animation clips with smooth cross-fades between them.

```ron
(
    name: Some("Player"),
    mesh: Some(Gltf("models/robot.gltf")),
    animator: Some((clip: Some("Idle"), speed: 1.0, looping: true, playing: true)),
)
```

Every skinned glTF mesh gets an animator. The `animator` field only sets the starting clip
(unset plays the first clip), playback speed, looping and whether it starts playing; `graph` names
an [animation graph](animation-graphs.md) to play instead of a clip.

## Switching clips

```rust
// Rust
let me = ctx.entity();
if moving {
    ctx.play_animation(me, "Walk", 0.15, true);
} else {
    ctx.play_animation(me, "Idle", 0.25, true);
}
```

```cpp
// C++
const ackee::Entity me = entity();
if (moving) {
    play_animation(me, "Walk", 0.15f, true);
} else {
    play_animation(me, "Idle", 0.25f, true);
}
```

`play_animation(entity, clip, blend_seconds, looping)` cross-fades from the current pose over
`blend_seconds`. Asking for the clip that is already playing does nothing, so call it every
frame with the clip you want, as the demo's `PlayerController` does.

`set_animation_speed(entity, speed)` scales playback (0 pauses), and `animation_time(entity)`
returns the current clip's time in seconds.

## A clip's time from gameplay

`animation_time` has a writable twin: the animator's reflected field `time` (seconds into the
base layer's clip), for a game that owns a clip's timing rather than letting the frame's delta
run it. A reload that takes as long as the gameplay says (a perk shortens it, an upgrade
shortens it again) plays its clip at the point the reload has reached:

```rust
ctx.play_animation(viewmodel, "reload", 0.08, false);
let time = progress * RELOAD_CLIP_SECONDS;
// The animator advances by this frame's delta after the scripts have run.
ctx.set_field(viewmodel, "Animator", "time", Value::F32((time - dt).max(0.0)));
```

Nothing is simulated from it, so a replay is the same at any frame rate and a paused game
(`set_animation_speed(entity, 0.0)`) holds the pose where it is.

## Pieces that follow one animator

A character or a first-person view model is often several models on one skeleton: a weapon
and the arms that hold it, the arms in either body, the sleeves of any outfit over them. Each
is its own skinned model with its own animator, and they have to move as one. An animator
that **follows** takes its pose from its nearest ancestor whose animator does not follow one:
each joint gets the pose of the leader's joint with the same name, and a joint the leader has
not got keeps its own rest pose. The pieces carry no clips of their own; the game plays one
animator.

```ron
(
    name: Some("warden_sleeve_f_suit"),
    mesh: Some(Gltf("models/arms/warden_sleeve_f_suit.glb")),
    animator: Some((follow: true)),
)
```

Spawn the piece as a child of the leader (or of another follower under it). It is posed the
same frame the leader is, after every leader has been sampled, whenever it was spawned, so a
piece swapped in the middle of a clip is never out of step. A follower with no animated
ancestor plays its own clips. Only joint poses follow: morph weights stay each model's own.
The field is also `follow` on the reflected `Animator`. See
[ADR 0059](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0059-animators-that-follow.md).

## Layers, overrides and poses (engine code)

Engine code (and the ragdoll system built on it) has more of the `Animator` than the gameplay
API exposes:

- **Layers.** `play` uses the base layer. `add_layer(weight, mask)` adds a layer on top that
  plays its own clip, blended over the layers below by its weight and a `JointMask`: an
  upper-body hit reaction over a walk is a layer masked to `JointMask::subtree(&skeleton,
  spine)`. `play_layer`, `set_layer_weight`, `set_layer_mask` and `stop_layer` control it;
  every layer cross-fades between its own clips.
- **The sampled pose.** `Animator::pose()` is the local pose of every joint (relative to its
  parent) after sampling and layering, before the skinning matrices. `joint_index(name)`
  finds a joint.
- **Overrides.** `override_joint(joint, pose, blend)` replaces (`blend` 1) or blends a joint's
  local pose with one from outside the animation, from the next palette until it is cleared.
  Ragdolls, look-at and inverse kinematics write these; `pose()` stays the pure animation.
- **Fixed-step sampling.** With `fixed_step` set, the animator samples once per fixed
  simulation step, in the fixed update before physics (instead of once per frame), so a
  ragdoll driven from `pose()` sees the pose of the physics tick it is about to run.

[Ragdolls](ragdolls.md) are built on these.

## What is supported

- Every skin of a glTF file, merged into one skeleton of up to 65,536 joints (the Downlevel tier draws a mesh weighted to more than 192 of them in skin sections), and up to 12 weights per vertex (8 on the Downlevel tier, which keeps the strongest). A model with several primitives draws all of them; see [Characters](characters.md).
- Translation, rotation, scale and morph weight channels, with linear, step or cubic spline
  interpolation.
- Skinned meshes cast shadows.

The demo's robot (`samples/demo_assets/models/robot.gltf`, with Idle, Walk and Wave clips) is
generated by `cargo run -p ackee_engine --example make_demo_assets`, which is a good reference
for exporting your own.
