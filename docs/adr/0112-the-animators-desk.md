# ADR 0112: The Animator's Desk -- windows are events, chains map ends to ends, the debugger records what the graph already knows

- **Status:** Accepted (Phase 80)
- **Date:** 2026-10-27

## Context

Phase 35 built motion matching and foot locking, Phase 42 montages and the sequencer, and Phase
65 rig nodes, all driven from code and data files. Phase 80 asks for the tools an animator works
with: clip authoring (notify states, float curves, sync markers, montage sections) on a
timeline; retargeting any skeleton, quadrupeds included; motion-matching databases, chooser
tables and a view of the search's costs; keying poses in the editor; a debugger that scrubs a
replay; and the smaller items -- aim offsets, linked layers, distance matching, orientation and
slope warping, warping to targets and corrective shapes. The C ABI is frozen at 1.50 for this
round, every result has to be the same in C++ and Rust, and a graph that uses none of it must
evaluate to the bit as before.

## Decision

### Notify states are events with a suffix, and an end always follows a beginning

A notify state is a window of a clip (`notify_states` in the character file, by clip, like
`events`). On a tick the playhead is inside it the graph fires `<name>:tick`, on the tick it
enters `<name>:begin` (with the tick), and on the tick it leaves `<name>:end`. The three are
ordinary clip events in `TickOutput::events`, so both SDKs hear them through ABI 1.14's
`animation_event_count` / `animation_event` with no new call, and a parity check compares them.

The evaluator keeps, per *player* of a clip (a clip node, one clip of a blend space, a montage
by id, a motion-matching node), which of the clip's windows are open. A window is left -- and
its end fired -- when the playhead passes its end, when the branch loses all its weight, when
the node is not reached on a tick (the machine moved on), when the montage is interrupted or
stopped, and when motion matching switches clips. A window passed over within one tick fires
its beginning and its end together. A window is cut at the clip's end, so a clip that holds its
last frame closes it. This is what a hit window that turns a hitbox on and off needs: no begin
without an end.

*Rejected:* a separate notify-state channel with a phase field. It would have needed new ABI
calls for anything to hear it in a module, and an event list is what gameplay already polls.

### Curves are a weighted mean of the clips that carry them

Float curves (keys with tangents: auto, flat, linear, step, free) are evaluated at each clip's
time and averaged by the weight each clip's branch can still reach (the weight events already
use). A curve only one playing clip carries is its value; one no playing clip carries is absent
rather than zero. *Rejected:* blending curves through every pose operation like joints, which
would need a curve vector on every pose and gives the same answer for the cases that matter
(blends and fades).

### Chains map ends to ends, after lining the chains up at rest

`ChainMap` (`*.chainmap.ron`) names each skeleton's root and pairs chains of any length. Target
joint `k` of a chain of `n` follows source place `k (m - 1) / (n - 1)` of a chain of `m`: first
bone to first bone, last to last, the turns between two source joints slerped. Each target
joint's model rotation is the source's turn from rest times a per-chain alignment (the rotation
taking the target chain's rest direction onto the source's) times its own rest rotation. The
root moves by the source root's travel scaled by the ratio of the roots' heights (or absolute,
or locked on the spot). An `ik` chain's end is then put where the source's end is from its root,
scaled the same way, by two-bone IK for three joints and FABRIK for more, so a target split
differently keeps its feet where the source's are -- on the ground included, since heights
scale with the hips.

The test is a hound's trot retargeted onto a wolf 1.4 times its size with other names, a shorter
spine and tail and legs split 60/40, against a reference keyed by hand on the wolf: every joint
within 1 mm and 0.1 degrees without goals, every foot within 1 mm of its goal with them.

Two-bone IK on a limb standing straight takes its bend plane from rounding noise in Phase 20's
solver and bends short. The new `limb_ik` uses the end's forward to choose the plane when the
limb is within a hundredth of a degree of straight; Phase 20's solver is unchanged, so no
existing output moves.

`ChainMap::detect` proposes a map from shape: the first joint with more than one child is the
root; chains run from each branch to the next; a chain whose end is below the root and to one
side is a leg (with an IK goal), others are named by where they reach. *Rejected:* name
matching -- the point of Phase 80b is skeletons whose names share nothing.

### A database is built per choice; choosers read last tick's parameters

A `*.mmdb.ron` lists clips with tags and a mirror flag, the six channels' weights and a rate. A
chooser (`*.chooser.ron`) is rows of conditions on graph parameters, first match wins, with a
fallback. The `Motion Match Database` node names either. The engine builds one
`MotionDatabase` per (database, tags) pair with only the allowed clips, cached, so the search
stays the Phase 35 exact search with no per-frame filter. A chooser is evaluated before the VM
runs, from the parameters as the previous tick left them (the VM holds the instance while it
runs); a node handed another database starts over in it. Mirrored copies (`<clip>.mirror`, the
model's YZ plane, left and right found by name) are baked when the character loads.

The overlay draws each candidate of the last search as a ray from the character, longest for
the cheapest; the debugger lists each one's cost by channel.

### Takes are offsets over a base pose

A `*.take.ron` keys controls: a joint's rotation over the base pose (Euler XYZ), or a full-body
effector's offset from where the base pose puts it, solved by Phase 65's rig with the untracked
feet pinned. Zero keys change nothing, so keying starts from what is there. Baking samples every
joint at the take's rate into a clip written as a skeleton-and-clip `.glb`, which a character's
`animations` list already plays. This is the lean version the roadmap asks for; Blender stays
the animation tool, and the take is not a sequencer track.

### The debugger records what the graph already computes

`GraphState::record_debug` makes the evaluation write down, as it goes, every clip it sampled
with its weight, each machine's state and blend, each motion-matching node's choice and its
cheapest eight candidates, and the tick's events and curves. Recording only copies what the
evaluation computes anyway (candidates are the one extra search, on searching ticks only), and a
test shows a recorded run's poses equal an unrecorded one's. The engine keeps a minute in an
`AnimationDebugger` resource; `--anim-trace` writes it as JSON lines at the end of a run, so a
replay simulated headless (`ackee run --simulate --replay r.ron --anim-trace t`) can be scrubbed
in the editor, and the MCP tool reads the live one.

### The smaller items

- **Aim offsets** are a pose node: single-frame poses placed by yaw and pitch, blended as a 2D
  blend space and added over the source relative to a centre pose.
- **Distance matching** plays a start or stop clip at the time its root has travelled (or has
  left to travel) a distance, never backwards, with the travel kept out of the pose.
- **Orientation warping** turns the hips about the vertical and the torso back by as much.
- **Slope warping** puts the feet on the slope's plane, lowers the pelvis for the downhill leg
  and turns the feet to the slope.
- **Warping to targets** is a step function: a clip's remaining root travel turned and scaled
  onto the target, so the steps left add up to it exactly.
- **Corrective shapes** drive a morph target by how near a joint is to a pose (a smoothstep
  inside a cone), written over the graph's weight for that target.
- **Linked layers** are named sets of clip substitutions linked and unlinked at run time,
  applied to the clip names a graph asks for. *Deviation:* Unreal's linked layers are
  sub-graphs behind an interface. Swapping clip sets is what a weapon set needs, keeps one graph
  per character, and needs no second VM in the evaluation; sub-graph layers are left for when a
  game asks.

## Consequences

- No ABI change. Scripts and graphs hear notify states today; reading curves, linking layers,
  setting a warp target and asking the debugger need calls, listed for ABI 1.51. *(2026-11-07:
  added in ABI 1.51, [ADR 0125](0125-abi-1-51.md): `animation_curve`, `animation_notify_active`,
  `animation_link_layer`, `animation_unlink_layer`, `animation_warp_target`,
  `animation_clear_warp`, `animation_match_state` and `animation_has_clip`. Warping to a target
  is now applied to root motion in the engine, so the entity lands on the target as its time runs
  out.)*
- Characters, graphs and samples that name none of this load and evaluate as before: the replay
  hash and every parity report are unchanged, and the physics hash is untouched.
- The cook copies the new files (`*.chainmap.ron`, `*.mmdb.ron`, `*.chooser.ron`, `*.take.ron`)
  as data and the character file lists the first three as references; it does not yet parse them
  at cook time.
