# Animation graphs

`play_animation(e, "Walk", 0.2, true)` is enough for a robot with three clips. A person needs a
walk that becomes a run as a number rises, a jump that is three states with conditions between
them, a wave that plays on the arms while the legs keep walking, and a breath underneath all of
it. That is a program, and in Ackee it is a graph — the same graph language, canvas, compiler,
undo history and node search as [visual scripting](visual-scripting.md), with two things added:
**pose pins** and **state machines**.

An animation graph is a `*.animgraph.ron`, named by the character:

```ron
// characters/guard.character.ron
(
    model: "models/guard.glb",
    animations: ["animations/locomotion.glb"],
    animation_graph: Some("guard.animgraph.ron"),
)
```

`animations` lists other models whose clips this character can also play — a library of free clips
retargeted onto its skeleton, see [Retargeting](#retargeting) — and the character's own model
supplies the rest. An entity's `animator` section can name a graph too
(`animator: Some((graph: Some("guard.animgraph.ron")))`), which plays instead of the character's.

## How it runs

Once per fixed step, the graph is run and its output pose is handed to the entity's animator.

**Running the graph does not touch a joint.** A pose pin carries a handle, not a pose: each pose
node adds one expression to a per-tick arena and hands the index back, and only when the tick has
finished is the expression walked *from the output* and the clips it reaches sampled. A state
machine with ten states calls ten pose functions a tick — a few dozen handles — and samples the
clips of one, or of two during a cross-fade. What a character costs is what it is playing, not
what it could play.

Everything that persists between ticks — a clip's playback time, a machine's current state and
fade — is keyed by the graph node that owns it, and that key is hashed from where the node sits
rather than from the file's contents, so editing something else in the graph does not restart a
clip that was half-way through. State a tick did not reach is forgotten, which is what makes
re-entering a state replay its clip from the start.

## A locomotion graph

Here is the whole thing: a blend space driven by speed, a state machine with a jump, an
upper-body wave layered over it and a breath added underneath.

```ron
// guard.animgraph.ron
(
    version: 1,
    kind: Animation,
    variables: [
        (name: "speed", type: "f32", range: Some((0.0, 6.0)), tooltip: Some("Metres per second")),
        (name: "jump", type: "bool"),
        (name: "grounded", type: "bool"),
        (name: "wave", type: "f32", range: Some((0.0, 1.0))),
        (name: "breath", type: "f32", range: Some((0.0, 1.0))),
    ],
    state_machines: [
        (
            name: "Locomotion",
            entry: "Ground",
            states: [
                (name: "Ground", pose: "GroundPose"),
                (name: "Jump", pose: "JumpPose"),
                (name: "Land", pose: "LandPose"),
            ],
            transitions: [
                (from: "Ground", to: "Jump", condition: "Jumped", duration: 0.08, priority: 1),
                (from: "Jump", to: "Land", condition: "Grounded", duration: 0.1),
                (from: "Land", to: "Ground", duration: 0.15, automatic: true),
            ],
        ),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
                (id: 2, key: "anim.StateMachine", pos: (240.0, 160.0), settings: {"machine": "Locomotion"}),
                (id: 3, key: "anim.Clip", pos: (240.0, 320.0), pins: {"Clip": "Wave", "Looping": true}),
                (id: 4, key: "self.get.wave", pos: (240.0, 460.0)),
                (id: 5, key: "anim.LayeredBlend", pos: (540.0, 200.0), pins: {"MaskRoot": "spine"}),
                (id: 6, key: "anim.Clip", pos: (540.0, 420.0), pins: {"Clip": "BreathAdditive", "Looping": true}),
                (id: 7, key: "self.get.breath", pos: (540.0, 560.0)),
                (id: 8, key: "anim.Additive", pos: (820.0, 260.0)),
                (id: 9, key: "anim.Output", pos: (1100.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (9, "exec")),
                (from: (2, "Pose"), to: (5, "Base")),
                (from: (3, "Pose"), to: (5, "Layer")),
                (from: (4, "Value"), to: (5, "Weight")),
                (from: (5, "Pose"), to: (8, "Base")),
                (from: (6, "Pose"), to: (8, "Additive")),
                (from: (7, "Value"), to: (8, "Weight")),
                (from: (8, "Pose"), to: (9, "Pose")),
            ],
        ),
    ],
    functions: [
        (
            name: "GroundPose",
            outputs: [(name: "Pose", type: "pose")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.speed", pos: (0.0, 200.0)),
                (id: 3, key: "anim.BlendSpace1D", pos: (260.0, 120.0), settings: {"samples": [
                    {"clip": "Idle", "position": 0.0},
                    {"clip": "Walk", "position": 1.5},
                    {"clip": "Run",  "position": 5.0},
                ]}),
                (id: 4, key: "function.Return", pos: (580.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (4, "exec")),
                (from: (2, "Value"), to: (3, "X")),
                (from: (3, "Pose"), to: (4, "Pose")),
            ],
        ),
        (
            name: "JumpPose",
            outputs: [(name: "Pose", type: "pose")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (260.0, 120.0), pins: {"Clip": "Jump", "Looping": false}),
                (id: 3, key: "function.Return", pos: (580.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
        (
            name: "LandPose",
            outputs: [(name: "Pose", type: "pose")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (260.0, 120.0), pins: {"Clip": "Land", "Looping": false}),
                (id: 3, key: "function.Return", pos: (580.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
        (
            name: "Jumped",
            outputs: [(name: "Result", type: "bool")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.jump", pos: (180.0, 120.0)),
                (id: 3, key: "function.Return", pos: (500.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Value"), to: (3, "Result")),
            ],
        ),
        (
            name: "Grounded",
            outputs: [(name: "Result", type: "bool")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.grounded", pos: (180.0, 120.0)),
                (id: 3, key: "function.Return", pos: (500.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Value"), to: (3, "Result")),
            ],
        ),
    ],
)
```

Reading it back:

**Parameters are the graph's variables.** They may be `bool`, `i32`, `f32`, `vec2`, `vec3`,
`string` or an enum — anything a number gameplay sets per tick could be — and a `range` makes the
editor draw a slider. A variable cannot be flagged `replicated`: the engine replicates an
animator's parameters itself, and says so if you try.

**The blend space** places three clips on a line at the speeds they were authored for and takes
the weights from `speed`. The clips are advanced on **one shared phase**, not on their own clocks:
the cycle length is the weighted mean of their durations and each clip is sampled at that fraction
of its own, so a walk and a run put the same foot down at the same moment whatever the mix.

**The state machine** is a section of the asset rather than a subgraph. Each state names a pure
function returning a pose; each transition names a pure function returning a bool. When more than
one transition out of the current state could fire, the highest `priority` wins and equal
priorities keep the order they are written in — which is why the jump has priority 1. `automatic:
true` fires when the state's clips have played out to within the cross-fade as well as on the
condition, which is what takes `Land` back to `Ground` without gameplay noticing.

**The layered blend** plays the wave over the state machine's pose, but only from `spine`
downward through the hierarchy: `MaskRoot` names a joint and the layer reaches that joint and
everything below it. Leave it empty and the layer reaches everything.

**The additive** adds the breath clip's motion on top rather than blending towards it, so the
character keeps whatever it was doing and breathes while doing it. Author the additive clip as a
difference from the rest pose.

The one execution wire runs from `event.Evaluate` to `anim.Output`; everything else is pure. An
animation graph has **exactly one** event graph and **exactly one** Output Pose node, one event
(`Evaluate`) and no latent nodes, and the compiler says so by name when any of that is wrong.

## The nodes

| Key | Title | Pins (defaults) | Settings |
|---|---|---|---|
| `anim.Clip` | Clip Player | `Clip` (`""`), `Speed` (1.0), `Looping` (true), `Start` (0.0), `SyncGroup` (`""`) | — |
| `anim.BlendSpace1D` | Blend Space 1D | `X` (0.0), `Speed` (1.0), `SyncGroup` (`""`) | `samples`: `[{clip, position}]` with a number position |
| `anim.BlendSpace2D` | Blend Space 2D | `Point` ((0,0)), `Speed` (1.0), `SyncGroup` (`""`) | `samples`: `[{clip, position}]` with a `(x, y)` position |
| `anim.Blend` | Blend | `A`, `B` (poses), `Alpha` (0.0) | — |
| `anim.LayeredBlend` | Layered Blend | `Base`, `Layer` (poses), `Weight` (1.0), `MaskRoot` (`""`) | — |
| `anim.Slot` | Slot | `Source` (pose), `Slot` (`"UpperBody"`), `MaskRoot` (`""`) | — |
| `anim.Additive` | Additive | `Base`, `Additive` (poses), `Weight` (1.0) | — |
| `anim.StateMachine` | State Machine | — | `machine`: the name of one of the asset's state machines |
| `anim.MotionMatch` | Motion Match | `Velocity` ((0,0)), `Facing` ((0,0)), `FromController` (false), `Interval` (0.1), `Bias` (0.1), `Blend` (0.2) | `clips`: `[clip]` or `[{clip, looping}]`; empty is every clip |
| `anim.RagdollBlend` | Ragdoll Blend | `Pose`, `Weight` (0.0) | — |
| `anim.MotionMatchDatabase` | Motion Match Database | `Database` (`""`: a `*.mmdb.ron` or `*.chooser.ron`), then as Motion Match | — |
| `anim.AimOffset` | Aim Offset | `Base` (pose), `Point` ((0,0)), `Reference` (`""`), `Weight` (1.0) | `samples`: `[{clip, position}]` with a `(yaw, pitch)` position |
| `anim.DistanceMatch` | Distance Match | `Clip` (`""`), `Distance` (0.0), `Start` (false) | — |
| `anim.OrientationWarp` | Orientation Warp | `Source` (pose), `Angle` (0.0), `Weight` (1.0) | — |
| `anim.SlopeWarp` | Slope Warp | `Source` (pose), `Normal` ((0,1,0)), `Weight` (1.0) | — |
| `anim.FullBodyIk` | Full Body IK | `Source` (pose), a position and a `…Weight` (0.0) for `Hips`, `Head`, `LeftHand`, `RightHand`, `LeftFoot` and `RightFoot`, `PinFeet` (true) | — |
| `anim.SplineIk` | Spline IK | `Source` (pose), `Root` (`""`), `Tip` (`""`), `Target` ((0,0,0)), `Weight` (1.0) | — |
| `anim.Aim` | Aim | `Source` (pose), `Joint` (`""`), `Axis` ((0,0,1)), `Target` ((0,1.5,2)), `Weight` (1.0) | — |
| `anim.Constraint` | Constraint | `Source` (pose), `Kind` (`"Parent"`), `Joint` (`""`), `Target` (`""`), `Weight` (1.0) | — |
| `anim.Spring` | Spring | `Source` (pose), `Root` (`""`), `Tip` (`""`), `Stiffness` (0.2), `Damping` (0.1), `Gravity` (9.81), `Weight` (1.0) | — |
| `anim.RestPose` | Rest Pose | — | — |
| `anim.Output` | Output Pose | `exec`, `Pose` | — |

`Slot` is where [montages](sequences.md#montages) play. [The Animator's Desk](animators-desk.md) has
what Phase 80's five (Motion Match Database to Slope Warp) are for, with notify states, curves,
chain retargeting and the animation debugger, and [Full-body IK and rig nodes](full-body-ik.md) has
the five from Full Body IK to Spring. Every one but `Output
Pose` is a **pure** node with one `Pose` output. An unconnected pose input
is the rest pose. `Rest Pose` calls nothing at all — the rest pose is the arena's handle 0.

A 2D blend space blends barycentrically inside the Delaunay triangle containing the point and
along the nearest hull edge outside it; one sample takes everything and two blend along their
line. It is the node for an aim offset or a strafe set: put the clips at the pitch and yaw or the
forward and sideways speed they were authored for and feed it a `vec2`.

`anim.RagdollBlend` passes its pose through and tells the entity's ragdoll what the graph wants:
above zero puts a kinematic ragdoll into `Powered` over 0.2 s, at or below zero puts it back to
`Kinematic`. The weight is acted on when it *crosses* zero rather than written every tick, because
the ragdoll owns its own blend — it fades it, it replicates it, and a get-up drives it. See
[Ragdolls](ragdolls.md).

## Transitions: cross-fade or inertialize

A transition says how its two states meet with `blend`:

```ron
transitions: [
    (from: "Idle", to: "Walk", condition: "Moving", duration: 0.25),                       // cross-fade
    (from: "Walk", to: "Idle", condition: "Still", duration: 0.3, blend: inertialize),
],
```

- **`cross_fade`** (the default, and what a transition without `blend` does) plays both states
  for `duration` seconds and mixes them along a smoothstep. Both are sampled for the length of
  the fade.
- **`inertialize`** switches to the new state at once and hides the jump: on the tick the
  transition fires, the difference between the pose that was on screen and the new state's pose
  — per joint, in rotation, translation and scale, per morph weight, and in the root's travel —
  becomes an offset that is added back and decays to nothing over `duration`. The decay is a
  quintic that starts at the offset's own velocity and ends with no velocity and no
  acceleration, so the pose is continuous in position *and* velocity, and only the new state is
  sampled. It suits a stop, a turn, a reaction: anything where the new animation should start
  at once rather than fade in.

Inertialization matches velocity by reading the new state's velocity, which takes it one tick:
the tick a transition fires shows the outgoing pose exactly, and the decay starts on the next one
from the outgoing pose carried on at its velocity. It ends on the same tick a cross-fade of the
same duration would, and the two agree to the bit before the transition, on the tick it fires,
and once it is over.

**A transition taken during another blends from what is on screen.** A cross-fade that fires
while an earlier one is still running fades over that blend — the earlier fade carries on
underneath and finishes on its own schedule — so the pose and its velocity carry on through. An
inertialization that fires mid-fade takes the blend as it stands as its outgoing pose. (Up to four
cross-fades can be stacked like this; a fifth drops the oldest.) An inertialization still
decaying when another transition fires stays on top of whatever comes next, so nothing pops in
either order. A transition with no `duration` is a cut either way, and the validator warns about
`blend: inertialize` with no duration because that is what it would be.

A graph whose transitions say nothing about `blend` evaluates exactly as it did before
inertialization existed; the replay test in `crates/ackee_anim/tests/replay.rs` holds it to the
bit.

## Keeping in step: sync markers and sync groups

A blend space keeps its clips on one phase, so a walk and a run reach the end of their cycles
together. That only puts the feet down together if both clips' contacts are at the same fraction
of their cycles; a walk whose left foot lands a tenth of the way in and a run whose left foot lands
six tenths in would blend a planted foot with a swinging one. **Sync markers** fix that.

```ron
// characters/guard.character.ron
(
    model: "models/guard.glb",
    animation_graph: Some("guard.animgraph.ron"),
    sync_markers: {
        "Walk": [(time: 0.1, name: "LeftFoot"), (time: 0.6, name: "RightFoot")],
        "Run":  [(time: 0.43, name: "LeftFoot"), (time: 0.08, name: "RightFoot")],
    },
    foot_sync_markers: true,   // and find them from the feet for every clip not listed
)
```

A clip's markers split its cycle into segments, and its **sync phase** runs evenly through each
segment: with markers at 0.1 s and 0.6 s, phase 0 is the left foot landing and phase 0.5 the
right. Phase 0 is the first marker, in time, of the alphabetically first name, so clips with the
same markers agree on it without being told. When every clip a blend space is playing has the
same markers in the same order, the blend space advances the sync phase — each segment at the
weighted mean of its clips' segment lengths — and samples each clip at its own time for that
phase, so the feet meet whatever the mix. Clips without markers, or with markers that do not
match, blend by normalized time as before.

`foot_sync_markers: true` finds `LeftFoot` and `RightFoot` markers when the clip set is built:
each foot is scored by its height above its lowest point plus a quarter of its speed over the
ground, and a marker goes where a stretch in the bottom 30% of that score begins. Markers written
in `sync_markers` win over found ones. The feet are the skeleton's humanoid `leftFoot` and
`rightFoot` roles.

**Sync groups** keep step across nodes. Give a Clip Player or a blend space a `SyncGroup` name
and every node with that name shares one phase: the member that had the most weight last tick
leads, advancing the phase at its own rate, and the others follow it. A state machine's walk
fading to a run therefore stays foot for foot through the fade, and a state entered in a group
starts at the group's phase rather than at its start. A blend between two blend spaces in one
group stays in step the same way.

A graph with no markers and no groups evaluates exactly as before.

## Motion matching

A state machine says which clip plays. Motion matching asks instead: of every frame of a set of
clips, which one best continues the current pose along the path gameplay wants? A `Motion Match`
node plays from that frame, searches again every `Interval` seconds, and switches when it finds a
frame clearly better than carrying on, inertializing (as above) over `Blend` seconds.

```ron
(id: 4, key: "anim.MotionMatch", pos: (300.0, 100.0),
 settings: {"clips": ["Idle", "Walk", "Run", "TurnLeft", "TurnRight", (clip: "Stop", looping: false)]},
 pins: {"FromController": true}),
```

**The database** is built from the listed clips (or every clip the character has, when the list
is empty) the first time the node runs, sampled at 30 frames a second. Each frame is described by
30 numbers, all in the character's space at that frame: both feet's positions and velocities, the
hips' position and velocity, and where the root will be and which way it will face 0.2, 0.4 and
0.6 s later. Each group of numbers is normalized by the database's spread and weighted, so a
centimetre of foot and a metre a second of trajectory count as intended. A clip marked
`looping: false` (a start, a stop) plays to its last frame and is searched only up to 0.6 s before
it, where its trajectory is still known; when it ends the node searches again.

**The query** is the current frame's pose with the trajectory replaced by the one asked for: the
`Velocity` pin (x and z of the character's own space, metres a second; this engine's characters
face -Z, so `(0, -2)` is walking forward) and the `Facing` pin (a direction; zero faces along the
velocity). The trajectory starts from the velocity the current frame is moving at and takes up the
new one over about 0.2 s. With `FromController` on, `Velocity` is replaced by how fast the entity
actually moved over the last step, in its own space — which is how a character moved by gameplay
(a character controller, a path follower) is animated by matching: the simulation leads and the
animation follows. Run motion matching with root motion off for that; with root motion on, the
clips move the entity and the request comes from gameplay through `Velocity`.

**The search** finds the frame at the least squared distance. Frames are grouped in runs of 16
with a bounding box each, and a run whose box is already farther than the best frame so far is
skipped; the bound is exact, so the answer is the brute-force answer, the lowest index among
equal costs. A switch happens only if the best frame is not just ahead of the current one in the
same clip and costs at least `Bias` less than the current frame, which keeps a character from
dithering between near-equal frames. The root's travel is always taken out of the pose; with root
motion on it moves the entity, as for any clip.

It is deterministic: features are summed in a fixed order in `f32`, frames are visited in index
order, nothing is hashed, and the trajectory model uses no `exp` or trigonometry, so the same
inputs pick the same frames on every machine. A search of a 6,000-frame database (a few minutes of
capture) costs about 0.02 ms in a release build, and a node searching every 0.1 s adds about 3 µs a tick to what a clip player costs; see [`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md#motion-matching-phase-35d).

What it is not: there is no learned (neural) matching, and the database is only as good as the
clips — a set without start, stop and turn clips cannot start, stop or turn well, and motion
matching will keep running where a state machine would cut to a stop.

## Setting parameters

```rust
// Rust
let me = ctx.entity();
ctx.set_animation_parameter(me, "speed", velocity.length());
ctx.set_animation_parameter(me, "grounded", grounded);
if jump_pressed {
    ctx.set_animation_parameter(me, "jump", true);
}

if ctx.animation_state(me, "Locomotion").as_deref() == Some("Land") {
    ctx.set_animation_parameter(me, "jump", false);
}
```

```cpp
// C++
const ackee::Entity me = entity();
set_animation_parameter(me, "speed", velocity.length());
set_animation_parameter(me, "grounded", grounded);
if (jump_pressed) {
    set_animation_parameter(me, "jump", true);
}

if (animation_state(me, "Locomotion") == "Land") {
    set_animation_parameter(me, "jump", false);
}
```

The value is one tagged value rather than a call per type, so a `bool`, an `i32`, an `f32`, a
`Vec2`, a `Vec3` or text all go through `set_animation_parameter`; an enumerator is set by its
name as text. Reading one back gives an `AnimationParameter` with `as_f32()`, `as_bool()`,
`as_str()` and the rest.

`animation_state(entity, machine)` answers with the state a machine is in, once a tick has reached
it. It answers with nothing for an entity with no graph, a machine the graph has not got, and a
machine no tick has reached — the same answer for all three, because a name that is not being
played is not a name to act on.

`play_animation_graph(entity, path)` swaps the graph, keeping the clips the character can play.
Parameters start at the new graph's defaults, because the two graphs are different programs and a
name that is in both may mean something else.

From a component graph, a pin has one type and there is nothing for a tagged union to be on a
canvas, so there is one node per type:

| Node | |
|---|---|
| `native.set_animation_parameter_f32`, `_bool`, `_i32`, `_vec2`, `_vec3`, `_text` | Sets one parameter |
| `native.animation_parameter_f32`, `_bool`, `_i32`, `_vec2`, `_vec3`, `_text` | Reads one back; a parameter the graph holds as another type reads as that type's zero |
| `native.play_animation_graph`, `native.animation_state` | Swaps the graph; the state a machine is in |

## Clip events

A clip's named moments belong to the **character**, not to the graph — one graph plays many
characters, and where a footstep falls is the clip's business:

```ron
// characters/guard.character.ron
events: {
    "Walk": [(time: 0.15, name: "Footstep"), (time: 0.65, name: "Footstep")],
    "Run":  [(time: 0.11, name: "Footstep"), (time: 0.48, name: "Footstep")],
},
```

The graph fires them as it passes them, and only from branches whose weight can still reach the
output — a state fading out at weight zero does not stamp its feet. A moment is fired **once** as
the clip passes it, including across a loop, however many ticks the frame was behind.

### Hearing them from gameplay

Gameplay **polls** an entity for what its graph just fired, rather than being called back. A
callback would arrive in whatever order the types happened to be loaded in and would have to be
pushed at three languages; a count and an index read the same in all of them and the same on every
run, which is what a replay and a `--simulate` run are made of.

The events are the last evaluation's, and they stand until that entity's graph is evaluated again
— one fixed step. Reading them takes them from nobody, so two components on the same character
both hear the same footstep, and each hears it once because nothing else empties the list. Note
that gameplay's fixed tick runs **before** the animation graphs of the same step, so `on_fixed_tick`
sees the step before's events; `on_tick` sees those of the frame's last fixed step.

```rust
// Rust
fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, _step: f32) {
    let me = ctx.entity();
    for event in ctx.animation_events(me) {
        if event.name == "Footstep" {
            // `event.clip` tells a walk's step from a run's.
            let volume = if event.clip == "Run" { 0.9 } else { 0.6 };
            ctx.play_sound("sounds/step.wav", volume);
        }
    }
}
```

```cpp
// C++
void on_fixed_tick(float) override {
    const ackee::Entity me = entity();
    for (const ackee::AnimationEvent& event : animation_events(me)) {
        if (event.name == "Footstep") {
            // `event.clip` tells a walk's step from a run's.
            play_sound("sounds/step.wav", event.clip == "Run" ? 0.9f : 0.6f);
        }
    }
}
```

Where the clip does not matter, `ctx.animation_event_fired(me, "Footstep")` (`animation_event_fired`
in C++) answers the same question in one line. A component graph asks with
`native.animation_event_fired`, and reads the list with `native.animation_event_count`,
`native.animation_event_name` and `native.animation_event_clip`. There is no `on.animation.Footstep`
entry node and no module callback: an event node exists for a component the registry has a
description of, and a clip's moments are named by whoever authored the character rather than by any
description.

Engine code has a second way in. Every tick's events also go through the script host's event
registry under the component name **`animation`**, with the clip's name as their one argument,
which reaches `ScriptHost::subscribe` and `ScriptHost::take_events` — a game's own Rust systems,
the editor, a recorder. That path does **not** reach a C++ or Rust module or a component graph;
those poll. Engine code can also take the tick's list outright:

```rust
// engine code
host.subscribe("Footstep", |event| { /* event.entity, event.args[0] is the clip */ });

for event in ackee_engine::animation_graph::drain_animation_events(&mut world) {
    // event.entity, event.clip, event.name
}
```

`drain_animation_events` empties the queue for everyone, which is why it is engine code's and not
gameplay's; `ackee_engine::animation_graph::animation_events(&world, entity)` reads one entity's
list without taking it.

## Root motion

A clip authored with the character actually walking forward carries its travel in the root joint.
Turn root motion on and the entity moves instead of the pose:

```ron
// characters/guard.character.ron
root_motion: true,
```

It is **off** by default, because a clip that walks on the spot is the older behaviour and turning
this on for one would leave the character standing still.

With it on, the travel is taken out of the root joint (the hips, or the first joint of a skeleton
with no recognisable hips) and applied to the entity. The turn always goes on the transform. The
translation goes **through the character controller** where the entity has one, so a root-motion
walk still collides with walls, climbs steps and is pushed off ledges; where it has not, it goes
straight onto the transform, which is what a cut-scene actor wants.

```ron
(
    name: Some("Guard"),
    character: Some((asset: "characters/guard.character.ron")),
    character_controller: Some((radius: 0.3, height: 1.8)),
),
```

The root joint keeps its height and whatever rotation is not about the vertical; what is removed
is exactly what the controller should be doing instead.

## Retargeting

Free animation arrives on somebody else's skeleton. A clip is playable on a character once both
skeletons are described in terms of **humanoid roles** — `hips`, `leftLowerArm`,
`leftIndexProximal`, and fifty-odd others — and Ackee works the roles out from the joint names
where it can:

```ron
// guard.retarget.ron
(
    roles: {
        "hips": "Hips",
        "spine": "Spine",
        "leftUpperArm": "LeftArm",
        "leftLowerArm": "LeftForeArm",
        "leftHand": "LeftHand",
    },
)
```

A character that names no profile gets the detected one. The detector reads the four conventions
free animation comes under — Mixamo's `mixamorig:LeftForeArm`, Blender and Rigify's `forearm.L` and
`DEF-forearm.L`, Unreal's `lowerarm_l`, VRM's `leftLowerArm` and `J_Bip_L_LowerArm` — after
stripping namespaces and rig prefixes and splitting the side off either end. **That is a naming
convention and nothing else**: recognising a bone name is not redistributing anybody's animation,
and no file from any of those sources is in this repository.

Two rigs are read as a whole skeleton rather than a bone at a time, because one of their names
means a different bone elsewhere: MakeHuman's, whose spine is numbered from the pelvis up, and the
CMU motion-capture database's, whose `Spine` is the chest above `LowerBack`. The CMU names are read
in both of its common BVH conversions — `LowerBack`, `LHipJoint`, `LeftFingerBase`, `LThumb` in
one, `lCollar`, `lShldr`, `rThigh` in the Daz-friendly one — and a BVH take, imported as a
skeleton with one clip ([Importing assets](importing.md#what-an-import-reads)), is a clip library
like any other.

Name a clip library in the character and the engine bakes its clips for this skeleton at load, at
60 frames a second:

```ron
animations: ["animations/locomotion.glb", "animations/gestures.glb"],
```

For each role both skeletons have, the target's bone is turned by what the source's bone turned
by, in model space, after lining the two bones' rest directions up — so a skeleton authored in a
T-pose and one in an A-pose, with their bones rolled differently, point the same way at every
sample. The hips' travel is scaled by the ratio of the two hips' rest heights, so a short
character takes short steps and its feet stay on the ground. Joints with no role — twist bones,
helpers — keep their rest pose.

A library exported from the *same* rig as the character skips retargeting entirely: the joint
names in the same order means the clips are taken as they are, because resampling a clip onto the
skeleton it was made for would lose a little of it for nothing. A library that shares no roles at
all is logged and not played.

Write the profile by hand where the detector gets it wrong — a rig with two spine bones where the
engine guessed three, a bone named `arm` that is actually a shoulder — and name it with `retarget:`.
A role name the engine does not know is an error naming it.

## Networking

**No pose is ever sent.** What crosses the wire is the handful of numbers the graph reads: its
`bool`, `f32` and `i32` parameters, each array in name order so the names themselves never travel,
plus the path of the graph being played so that a client told to swap graphs does. Floats are
quantized over ±1024 at 20 bits, which is a step of two millimetres — finer than anything a blend
space or a speed reads differently.

Clients evaluate their own graphs. That is a few bytes against the hundreds a skeleton would cost,
and it stays right through a lost packet, because the client keeps evaluating from the last
parameters it was told. Vector and text parameters are not replicated: they are configuration
rather than the per-tick state a client needs.

A client's own `set_animation_parameter` changes only its copy, as with everything else in
[Networking](networking.md); set them on the server.

## In the editor

An animation graph opens in the graph editor tab, with the same canvas, node search, wiring rules,
copy and paste, comments and compile diagnostics as any other graph. Pose pins join pose pins
only, and the panel gains a **State Machines** section where machines, their states and their
transitions are added, renamed and removed through the same undo history as everything else; each
transition has its condition, its duration, a **cross-fade / inertialize** choice, its priority and
whether it is automatic. A
diagnostic names the section, the node and the pin:

```
error: state machine `Locomotion`: state `Ground` needs `GroundPose` to take nothing and return one pose
error: event graph `EventGraph`, node 9: this graph has no state machine `Nope`
error: asset: an animation graph has exactly one Output Pose node, not 2
```

Two things to know about debugging one. Breakpoints and stepping belong to component graphs run by
the script host; an animation graph is evaluated by the engine's own animation system, so it is
not paused by the graph debugger. And a graph whose tick fails is logged **once** and the
character holds the pose it had rather than snapping to rest — so one bad graph makes a character
stiff, not epileptic, and the log line is where to look.

To see what a graph is actually doing at run time, record it with the Animation tab's
[debugger](animators-desk.md#the-animation-debugger), or read it back from gameplay: `animation_state` says which
state a machine is in, and `animation_parameter` says what the graph is being told.

## Determinism

Everything here runs in `FixedUpdate`, stepped by the fixed step alone. Entities are walked in
entity order, machines, playback times, sync groups and motion-matching players are keyed by graph
node id (or group name) in sorted maps, and nothing reads the frame time, the camera or the thread
count. Two runs of one replay, at any thread count,
produce the same poses — which is what `ackee parity` compares and what the report's pose hashes
record.

An entity with a graph, a rig or a face is sampled on the fixed step and is never skipped by the
frame-rate animation level of detail, because all three read the pose from the simulation. A
character without any of them keeps the old behaviour exactly, so a scene written before this
existed reports the same numbers.

See also [Skeletal animation](animation.md) for the clip layer underneath all of this, and
[Rigs and IK](rigs-and-ik.md) for what corrects the pose after the graph has produced it.
