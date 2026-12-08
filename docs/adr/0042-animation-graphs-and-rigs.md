# ADR 0042: Poses are handles, and a rig is a correction

- **Status:** Accepted; extended by [ADR 0100](0100-full-body-ik-and-rig-nodes.md) (Phase 65:
  full-body IK, and IK and rig nodes inside the graph) and
  [ADR 0112](0112-the-animators-desk.md) (Phase 80: animation windows, chain retargeting)
- **Date:** 2026-09-19

## Context
Phase 20: a character's animation is a program — parameters, blend spaces, state machines,
layers — and the pose that program produces is then bent by inverse kinematics before physics
sees it.

Before this phase, animation was `Animator::play(clip, blend)` and a stack of layers. That is
enough for a robot with three clips and nothing like enough for a person: a walk that becomes a
run as a number rises, a jump that is three states with conditions between them, a wave that
plays on the arms while the legs keep walking, a hand that stays on a door handle while the
chest turns to look at something else. Every engine this phase takes its reference points from
answers with a graph — Unreal's Animation Blueprints, Unity's Animator Controller — and Ackee
already had a graph language, a compiler, a VM, an editor and a debugger from Phase 10.

So the question was never "what shape is an animation graph". It was: what does a *pose* pin
carry, given that the VM's registers are typed values and a pose is a few hundred bytes of
translation, rotation and scale that would be copied at every wire; and where do the solvers
that run *after* the graph put their answer, given that a pose already has three writers (the
animation, a ragdoll's read-back and now the graph) and that a solver which reads its own last
answer drifts.

## Decision

### A pose pin carries a `u32`, and the arena is walked afterwards
`ackee_graph`'s `Value` gains one variant, `Value::Pose(u32)`. It is a handle into a
[`PoseArena`](../../crates/ackee_anim/src/graph.rs) the host builds while the VM runs: every
`anim.*` native pushes one `PoseExpr` — `Clip`, `BlendSpace`, `Blend`, `Layer`, `Additive`,
`StateMachine`, `Rest` — and hands the index back. `REST` is handle 0 and is always in the
arena, so the rest pose costs no node at all.

**Running the graph does not touch a joint.** When the tick has run, `GraphState::evaluate`
walks the expression from `arena.output` and samples only what it reaches. A state machine with
ten states calls ten pose functions a tick — a few dozen handles — and samples the clips of the
one it is in, or of two during a cross-fade. That is what makes the VM's work independent of how
many clips a character has, and it is why the clip player is a *pure* node: it produces a value,
and whether that value is ever looked at is the output's business.

`Value` had to stay three machine words for this to be free. `crates/ackee_graph/src/vm/value.rs`
asserts `size_of::<Value>() <= 24` with the comment "Values stay small: a register is three
machine words", and a `Pose` variant of anything larger than a `u32` would have widened every
register in every graph in the project to pay for a feature only animation graphs use.

What persists between ticks — a clip's playback time, a machine's current state and fade — lives
in `GraphState`, keyed by the **graph node id** rather than by the arena handle, because the
arena is rebuilt from nothing every tick. Those ids are stable across edits elsewhere in the
file: `compile::codegen::anim_key` names a pose node by the section it sits in, the id the author
sees, and (for a node a macro brought in) its id inside that macro, and `hash32` is FNV-1a over
that text. Nothing else goes into it, so renaming a variable or moving a node in another function
does not reset a clip that was half-way through. State a tick did not reach is dropped
(`retain(|_, p| p.seen == tick)`), which is what makes re-entering a state replay its clip from
the start and what keeps the maps from growing with every node a graph ever visited.

### A state machine is a section of the asset, not a subgraph
`*.animgraph.ron` has a `state_machines:` list beside `variables:`, `event_graphs:` and
`functions:`. A state names a **pure function returning a pose** and a transition names a **pure
function returning a bool**:

```ron
state_machines: [
    (
        name: "Locomotion",
        entry: "Idle",
        states: [(name: "Idle", pose: "IdlePose"), (name: "Move", pose: "MovePose")],
        transitions: [
            (from: "Idle", to: "Move", condition: "IsMoving", duration: 0.2),
            (from: "Move", to: "Idle", condition: "IsStill", duration: 0.25, priority: 1),
        ],
    ),
],
```

The `anim.StateMachine` node's compiled code calls every state's pose function and every
transition's condition, and passes the two arrays to the host's `anim.state_machine` native. That
sounds like the eager evaluation the arena exists to avoid, and it is not: a pose function
returns a handle, so calling ten of them builds ten expressions and samples nothing.
`MachineState::step` then picks the highest-priority transition whose condition holds (earliest
wins a tie, since `max_by_key` over a reversed iterator keeps the first of equals), starts a
cross-fade of `duration` seconds eased with `t*t*(3-2*t)`, and an `automatic: true` transition
also fires when the state's clips are within the fade of their end.

Conditions being ordinary graph functions is the point. There is no expression mini-language to
learn, no separate editor for it, and a condition can read anything a graph can read.

### Blend spaces run on one phase
`weights_1d` and `weights_2d` turn a point into one weight per sample, and that is all the blend
space itself is. The evaluator advances a blend space on a **shared phase in 0..1** rather than
on each clip's own clock: the cycle length is the weighted mean of the sampled clips' durations,
and each clip is sampled at `phase * its own duration`. A walk and a run therefore put the same
foot down at the same moment whatever the mix, which is the one thing a blend between two
locomotion cycles has to get right.

### Root motion and clip events belong to the character, not the graph
A clip's named moments live in the `events:` map of `*.character.ron`, keyed by clip name,
because one graph plays many characters and where a footstep falls is the clip's business.
`ClipSet::set_events` sorts them; the evaluator fires the ones a tick passed over, and only from
branches whose weight can still reach the output — a state that is fading out at weight zero does
not stamp its feet.

They are published into the script host's ordinary event registry under the component name
`animation` (`ANIMATION_EVENTS`), with the clip's name as the single argument — the same path
physics contacts take — and `drain_animation_events` gives engine code the same list as a queue.
That path reaches engine code alone: `ScriptHost::subscribe` and `ScriptHost::take_events`, which
is a game's own Rust systems, the editor and a recorder.

### Gameplay polls clip events rather than being called back
Reusing the event registry does not, on its own, reach a module or a component graph: a module's
event tables declare what it *emits* and there is no receive callback, and a graph's
`on.<Type>.<event>` node exists only for a component the registry has a description of. An
animation event's name is the clip author's word, so no description could list one and no fixed
set of event nodes (as `physics` has) could either.

So gameplay reads them instead: the last evaluation's events are kept on the `AnimationGraph`
component, `animation_events(world, entity)` reads them, and ABI 1.14's `animation_event_count`
and `animation_event` poll them by count and index in every language. A count and an index are the
same in all three and the same on every run; a callback would have arrived in whatever order the
types were loaded in, which is exactly the kind of order a replay and a `--simulate` run must not
depend on.

The list is replaced by each evaluation and drained by nobody, so an event is offered for exactly
one fixed step and every reader of that entity sees it — a footstep audible to the sound component
and to the animation-debug overlay at once. Gameplay's fixed tick runs before the animation graphs
of the same step, so `on_fixed_tick` sees the step before's; that is why the lifetime is stated as
"until the graph is evaluated again" rather than "this step", and why it does not matter which
side of the graphs a component runs on.

Root motion is off by default (`root_motion: false` on the character), because a clip that walks
on the spot is the older behaviour and turning this on for it would leave the character standing
still. When it is on, the travel is taken out of the root joint and applied to the entity: the
turn always goes on the `Transform`, and the translation goes through `move_character` where the
entity has a `CharacterController` — so a root-motion walk still collides with walls and climbs
steps — and onto the `Transform` where it has not, which is what a cut-scene actor wants.

### Retargeting is by role, with the rest poses lined up
`HumanoidRole` names the roles (`hips`, `leftLowerArm`, `leftIndexProximal`, …) and
`RetargetProfile` is a `*.retarget.ron` mapping role name to joint name. `RetargetProfile::detect`
builds one from the joint names alone, recognising the four conventions free animation arrives
under — Mixamo's `mixamorig:LeftForeArm`, Blender/Rigify's `forearm.L`, Unreal's `lowerarm_l`, VRM's
`leftLowerArm`. **That is a naming convention and nothing more**: recognising a bone name is not
redistributing anybody's animation, and no file from any of those sources is in this repository.

`retarget_clip` bakes the clip for the target at `RETARGET_RATE` (60 Hz) at load. For each role
both skeletons have, the target's bone is turned by what the source's bone turned by in model
space, after `Quat::from_rotation_arc` has lined the two bones' rest directions up — so a
skeleton authored in a T-pose and one in an A-pose, with their bones rolled differently, point
the same way at every sample. The hips' travel is scaled by the ratio of the hips' rest heights,
so a short character takes short steps and its feet stay on the ground. Joints with no role
(twist bones, helpers) keep their rest pose.

### Parameters replicate; poses never do
`ackee_engine::replication` registers an `AnimationGraph` source with four fields — `bools`,
`floats` (quantized over ±1024 at 20 bits, a step of two millimetres), `graph` (the file playing)
and `ints` — each array holding that type's parameters **in name order**, which both ends work out
from the same compiled graph, so the names themselves are never sent. Clients evaluate their own
graphs. A handful of numbers against the hundreds a skeleton costs, and it stays right through a
lost packet because the client keeps evaluating. `graph` is written first when a snapshot
arrives, because the arrays that follow are that graph's. Vectors and text are not replicated:
they are configuration rather than per-tick state.

### The order in `FixedUpdate`, and the correction hook
The schedule (`game::labels`) runs, every fixed step and in this order: `scripts fixed`,
`animation fixed` (the clip-layer animators), **`animation graphs`**, **`faces`**, **`character
rigs`**, `ragdoll drive`, `terrain colliders`, `physics`, `ragdoll read-back`. Sockets are placed
in the frame update afterwards, at `sockets`, so a torch in a hand follows inverse kinematics and
a ragdoll alike.

Each of those three systems collects its entities, sorts them by `Entity::to_bits` and walks them
in that order, keeps its own state in `BTreeMap`s, and is stepped by the fixed step alone.
Nothing reads the frame time, the camera or the thread count.

The graph writes its result with `Animator::set_graph_pose`, which stands in for the clip layers
entirely. The face and the rig write theirs with **`Animator::set_corrected_pose`**, which is a
different slot: `Animator::posed` and `final_pose` read it, `Animator::pose` does not, and it is
cleared by `sample` and by `set_graph_pose`. So every step's solver starts from *that step's
animation* rather than from its own last answer.

That is not tidiness, it is the bug it prevents. A look-at chain turns the head part of the way
towards its target and stops at the chain's limits. Feed that back in and the next step turns it
part of the way again from where it already is, and the step after that again: the limits stop
being limits and the head ends up pointing at the target however far round it is. One slot that
is dropped every step is the whole fix.

### The solvers, in a fixed order, limbs last
`Rig::apply` runs, for one tick: the pelvis drop, then the look-at chains, then the reach
(FABRIK) chains, then the two-bone limbs, then the springs. **Limbs come last of the solvers**
because whatever moves a shoulder or a hip has moved it by now — a hand stays on its handle while
the chest turns to look. Targets are held in `BTreeMap`s and applied in name order.

Gameplay sets targets in **world space**; `apply_world_targets` converts them into the
character's model space every tick, so a character walking past a handle keeps reaching for the
handle rather than for a point that walks with it. A socket target
(`ik_set_target_socket`) is resolved through the same `socket_transform` a torch hung on that
socket would use, every tick, so the two entities need not spawn in any particular order.

Foot placement casts one ray per foot straight down against the physics world — which is where
the terrain's colliders are, so an island and a ramp are the same query — and smooths the result
through a critically damped filter with a time constant of 0.1 s. **How planted a foot is is
measured against the character's lowest foot**, not against its origin and not against the
ground: a skeleton's origin can be anywhere (the test figure's is at its hips), and measuring
against the ground would half-release both feet for standing on a step, which is the one case the
weight exists for. A foot that cannot reach its ground drops the pelvis rather than straightening
its leg, by the deepest of the offsets and at most `pelvis_max_drop`.

Springs live in **world space**: a tick's motion is integrated where the character actually is
and turned back into model space to write, so walking, turning and falling all swing a ponytail
and standing still does not. Their per-tick stiffness and damping are quoted at 60 Hz and raised
to `delta * 60` for the tick actually taken.

### `anim.ragdoll_blend` is a request, not a write
The `Ragdoll Blend` node sets `PoseArena::ragdoll_weight`, and the engine acts on it only when it
*crosses* zero: above zero puts a kinematic ragdoll into `Powered` over 0.2 s, at or below zero
puts a non-kinematic one that is not getting up back to `Kinematic`. The ragdoll owns its own
blend — it fades it, it replicates it, and a get-up drives it — so writing the weight every tick
would send one mode command a step to every client.

## Consequences

**Rigs attach only when asked.** A character gets a `CharacterRig` when its file names a
`*.rig.ron`, or turns `foot_placement` on, or plays an animation graph; a face comes with the rig
or with a `face:` section. A model that simply has a skinned mesh and an animator gets neither, so
every report, replay and parity run written before this phase produces the same numbers.

**A graph-driven animator is forced to fixed step.** An entity with a graph, a rig or a face gets
`fixed_step = true` and `always_sample = true`, because all three read the pose from the
simulation and the frame-rate animation level of detail must never skip one of them. That is a
real constraint: a character on a graph samples at the fixed rate whatever the frame rate is, and
is drawn interpolated like everything else the simulation owns.

**A tick that fails holds the last pose.** A runtime error in a graph is logged once per graph
and the character keeps the pose it had, rather than snapping to rest. One bad graph makes a
character stiff, not epileptic.

**A clip event is offered for one fixed step and must be polled within it.** A component that
polls less often than the simulation steps will miss one, which is the price of a list that is
replaced rather than queued; a queue would instead make a character that nobody is listening to
grow one, and would make what a component sees depend on when it last read. A component that wants
every footstep polls in `on_fixed_tick`, which runs once per step.

**The published `animation` events still reach engine code only.** Nothing subscribes to them
from gameplay and nothing can: the publish is kept because `ScriptHost::subscribe` and
`take_events` are a real reader, not because a module could ever be one.

**A pose node the engine does not implement would compile and quietly do nothing**, so
`ackee_engine::animation_graph::HANDLED_NATIVES` lists every native the engine answers and is
checked against `ackee_graph::animation_nodes()`. Adding a node in a later milestone is one entry
in the registry table plus the host's side of it plus a line here.

**A rig that names a joint the skeleton lacks is an error naming both**, at `Rig::new`, rather
than a chain that silently never fires — that is a long hunt, and it is the mistake a retargeted
or re-exported character makes most.

**The state kept per node is keyed by a hash**, so two nodes could in principle collide and share
a clip's playback time. FNV-1a over a string that is at most a few dozen bytes, in a graph with
tens of pose nodes, is not a risk worth a wider key; it is written down here rather than
discovered.

## Alternatives considered

- **Poses as VM values.** The obvious reading of "a pose pin". Every wire copies a few hundred
  bytes, every register in every graph in the project grows to the size of a pose, and a state
  machine samples all ten of its states to find out which one it is in. The handle costs four
  bytes and moves the decision about what to sample to the one place that knows: the output.
- **A separate animation VM.** Then blend spaces, conditions and parameters would be a second
  language with a second compiler, a second editor and a second debugger, and a condition could
  not call a function the gameplay graphs already have. Pose pins and state machines are the only
  two things `ackee_graph` gained; the canvas, the undo history, the node search, the compiler's
  diagnostics and the breakpoints are the ones that were there.
- **Evaluating every state eagerly**, and blending by the machine's weights. Simpler to write and
  linear in the number of states rather than in the number being played, which is exactly backwards
  for a character with twenty states and one leg on the ground.
- **A condition language of its own** (`speed > 3 && !crouching`). Another parser, another set of
  error messages, and no access to anything the graph can see. A pure function returning a bool is
  the same thing with none of that.
- **Replicating poses.** Hundreds of bytes an entity a tick where a dozen will do, and wrong on the
  first dropped packet — a client with the parameters keeps evaluating and stays plausible, a client
  with a stale pose freezes.
- **The face as a pose node.** It is deliberately a layer *after* the graph instead: a performance
  is a recording of a person, not one input among several, and a cross-fade between two states
  inside the tree would cross-fade the speech as well. If a later milestone needs to pick between
  performances inside the tree, that is an `anim.face` node feeding the same code.
- **Writing the rig's answer back as the animation.** One slot instead of two, and the look-at
  compounds on its own answer until the limits mean nothing. See the decision.
- **Running the limbs first.** Cheaper — the model-space pose is built once rather than after every
  chain — and the hand comes off the handle the moment the chest turns.
