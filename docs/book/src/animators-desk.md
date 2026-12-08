# The Animator's Desk

Phase 80 gives animators tools inside the engine: a clip timeline for windows, events, sync
markers, curves and montage sections; retargeting any skeleton onto any other; motion-matching
databases and chooser tables; keying a pose; and a debugger that scrubs a run. They live in the
editor's **Animation** tab (Window > Animation), which has a view for each. Blender stays the
place to animate; these are the parts a game engine has to own. The design is in
[ADR 0112](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0112-the-animators-desk.md).

## Clips: windows, events, markers and curves

A character file says what happens in its clips besides their keys, by clip name:

```ron
(
    model: "models/knight.glb",
    animation_graph: Some("knight.animgraph.ron"),
    events: {"Swing": [(time: 0.3, name: "Whoosh")]},
    sync_markers: {"Walk": [(time: 0.1, name: "LeftFoot"), (time: 0.6, name: "RightFoot")]},
    notify_states: {
        "Swing": [(name: "Hit", begin: 0.2, end: 0.45)],
    },
    curves: {
        "Swing": [(name: "Trail", keys: [(time: 0.0, value: 0.0), (time: 0.3, value: 1.0, mode: Flat), (time: 0.6, value: 0.0)])],
    },
)
```

A **notify state** is a window: while a clip plays through it the graph fires `Hit:begin` on
the tick it enters, `Hit:tick` on every tick inside it, and `Hit:end` on the tick it leaves. It
also ends when the clip stops being played -- the state machine moved on, the blend faded the
clip out, a montage was interrupted -- so an attack window that turns a hitbox on is always
turned off again. Gameplay hears the three as ordinary clip events, in either language:

```rust
for event in ctx.animation_events(me) {
    match event.name.as_str() {
        "Hit:begin" => self.hitbox_on(ctx),
        "Hit:end" => self.hitbox_off(ctx),
        _ => {}
    }
}
```

```cpp
for (const ackee::AnimationEvent& event : animation_events(entity())) {
    if (event.name == "Hit:begin") hitbox_on();
    if (event.name == "Hit:end") hitbox_off();
}
```

A **float curve** is keys with tangents (`Auto`, the default, which never overshoots a key;
`Flat`, `Linear`, `Step` and `Free` with `in_tangent` and `out_tangent`). Each tick the graph
evaluates the curves of the clips it plays and averages each by how much of its clip shows;
engine code reads them with `AnimationGraph::curve("Trail")`, gameplay with
`ctx.animation_curve(entity, "Trail")` (`Option<f32>`; C++ `std::optional<float>`, the node
**Animation Curve** under Animation|Clips; ABI 1.51). `ctx.animation_notify_active(entity, "Hit")`
answers whether a notify state's window is open on the last tick, without counting events, and
`ctx.has_clip(entity, "Swing")` whether the entity can play a clip.

In the **Clips** view, name the character (or select one and press *Use selection*), pick a
clip, and the timeline shows its events, markers, montage sections, windows and curves. Drag a
window, a marker or a section to move it; *Add window here*, *Add event here*, *Add sync marker
here* and *Key curve here* add at the playhead with the name typed; *Remove named* removes. Name
a `*.montage.ron` to edit its sections the same way. Every change is an undo step of the file.

## Retargeting by chains

A clip library made for another skeleton -- a quadruped boss's walk on a second boss, a hound's
trot on a wolf -- plays through a **chain map** (`*.chainmap.ron`) named by the character:

```ron
(
    model: "models/wolf.glb",
    animations: ["animations/hound_moves.glb"],
    chain_map: Some("wolf.chainmap.ron"),
)
```

```ron
(
    source_root: "pelvis",
    target_root: "Hips",
    chains: [
        (name: "spine", source: ("spine1", "spine3"), target: ("Spine.001", "Spine.002")),
        (name: "back left", source: ("thigh_l", "foot_l"), target: ("Leg.Back.L.1", "Leg.Back.L.3"), ik: true),
        (name: "tail", source: ("tail1", "tail5"), target: ("Tail.001", "Tail.003")),
    ],
)
```

Chains need not have the same number of joints: the first bone follows the first, the last the
last, and those between their share. The root's travel is scaled by the ratio of the two roots'
heights (`root: Absolute` copies it, `root: Locked` keeps the character on the spot), and a
chain marked `ik` puts its end where the source's is, scaled, so a wolf with longer shins than
the hound still plants its paws where the hound's land. Without a chain map, foreign libraries
are retargeted by humanoid roles as before.

The **Retarget** view takes two models, proposes a map from their shapes (*Propose from their
shapes*: legs, spines, necks and tails found where the skeleton branches), lets you edit each
chain's ends and IK, and shows a source clip and the retargeted pose side by side as you scrub.
MCP's `animation.chain_map` proposes the same map. At run time,
`ackee_anim::ChainRetargeter::retarget_pose` retargets a pose tick by tick.

## Motion matching: databases and choosers

A motion-matching database file (`*.mmdb.ron`) lists clips with tags and whether a mirrored
copy goes in, the six feature channels' weights and the rate frames are taken at; a chooser
table (`*.chooser.ron`) picks a database, and tags to search it with, from the graph's
parameters:

```ron
(
    clips: [
        (clip: "Walk", tags: ["walk"]),
        (clip: "TurnLeft", tags: ["walk", "turn"], mirror: true),
        (clip: "Stop", looping: false),
    ],
    weights: (trajectory_direction: 2.0),
)
```

```ron
(
    rows: [
        (when: [(parameter: "stance", compare: Equal, value: "Crouch")], database: "crouch.mmdb.ron"),
        (when: [(parameter: "speed", compare: Greater, value: 3.5)], database: "run.mmdb.ron"),
    ],
    fallback: Some("walk.mmdb.ron"),
)
```

The character lists both in `motion_databases`; a graph's **Motion Match Database** node names
either. A mirrored copy is `TurnLeft.mirror`, made when the character loads (left and right
found by name). The **Matching** view edits both files, and with *Show the selected character's
candidates* on, the viewport fans the last search's candidates out from the character, longest
for the cheapest, with the one playing highlighted.

## Pose and key

A take (`*.take.ron`) keys a character's controls -- a joint's rotation, or one of Phase 65's
full-body effectors (`hips`, `head`, the hands and feet) -- over a base clip or the rest pose.
In the **Pose** view, pick a control, set its value and *Set key* at the time; each key's
tangent can be changed; *Onion skins* draws the frames around the time in the viewport over the
selected character. *Bake* writes the take as a clip in a `.glb` of its own, which the
character's `animations` list plays like any other clip.

## The animation debugger

The **Debugger** view records every character's animation graph once a fixed tick while it is
on: each state machine's state, time in it and blend weights, every clip sampled with the
weight it shows, each motion-matching node's choice with its candidates' costs by channel, the
events and notifies fired, the curves and the parameters. Scrub back over the last minute with
the tick slider. A replay can be recorded headless and opened afterwards:

```text
ackee run my_game --simulate --replay replays/boss.ron --anim-trace boss.animtrace
```

and MCP's `animation.debug` reads the same record from the game being played.

Gameplay reads one character's motion-matching choice with `ctx.motion_match_state(entity)`
(the clip, the time in it, the best candidate's cost, and whether the node searched and switched
on the last tick; the node **Motion Match State**; ABI 1.51). The first ask starts that
character's record, so it answers from the next tick on.

## The smaller pose nodes

- **Aim Offset** (Animation|Blending): single-frame poses placed by yaw and pitch, added over
  the source relative to a centre pose.
- **Distance Match**: a start or stop clip played by distance travelled or left to go.
- **Orientation Warp** (Animation|Rig): the legs turned toward the movement, the chest kept.
- **Slope Warp** (Animation|Rig): the feet on the slope, the pelvis lowered for the downhill leg.

A character's `layers` are named clip substitutions linked at run time, by engine code
(`AnimationGraph::link_layer("Rifle")`) or gameplay (`ctx.link_animation_layer(entity, "Rifle")`
and `unlink_animation_layer`, the nodes under Animation|Layers; ABI 1.51), and its `correctives`
drive morph targets from joint poses:

```ron
correctives: [(morph: "elbowFix", joint: "leftLowerArm", pose: (0.0, 0.0, 120.0), radius: 40.0)],
layers: {"Rifle": {"Idle": "RifleIdle", "Walk": "RifleWalk"}},
```

**Warping to a target.** `ctx.set_warp_target(entity, "Vault", ledge, 0.6)` bends a character's
root motion so that it lands on `ledge` (a world position for an unparented entity) when 0.6
seconds have passed, keeping the clips' pace and turn; `clear_warp` drops it. Several names wait
in order, and setting a name again moves its target. A clip that does not travel is not warped,
and a character whose root motion is off is refused. C++ has the same names, graphs **Set Warp
Target** and **Clear Warp** under Animation|Root Motion (ABI 1.51).
