# ADR 0100: Full-body IK moves the body, then bends the spine, then solves the limbs exactly; rig nodes are pose nodes

- **Status:** Accepted (Phase 65)
- **Date:** 2026-10-09

## Context

Phase 65 asked for three things:

- a solver over the whole skeleton, with effectors on the hands, feet, hips and head, pins, and
  per-joint stiffness and limits, built from the rig's humanoid roles and evaluated on the fixed
  tick after the animation graph;
- rig nodes in the animation graph: full-body IK, spline IK, aim, a constraint set and springs,
  in the manner of Unreal's Control Rig, but as animation-graph nodes rather than a second graph
  type;
- a rig debugger in the editor, and an ABI for effector targets.

Like everything else in the engine, a run has to come out identical in C++ and Rust and at any
thread count.

## Decision

### The solve is three closed steps, repeated

A general full-body solver (a Jacobian, or FABRIK over a tree with sub-bases) converges to
whatever its iteration finds. Its knees and elbows can flip, and its stiffness and limits are
weights inside an optimisation that are hard to reason about. The humanoid has a known shape, so
the solve uses it:

1. **The body moves.** The hips go where a hips effector says, or are pulled towards hands that
   cannot reach from the shoulders (by `body_pull`). A planted or targeted foot holds them back:
   the hips are projected, four times round, to within each such leg's reach of its foot.
2. **The torso bends**, by cyclic coordinate descent from the top of the spine down. It puts the
   head on its effector, or leans the shoulders towards hands still out of reach (by `lean`).
   Each joint takes `1 - stiffness` of its turn and is held to its limit.
3. **The limbs are solved exactly**, by Phase 20's two-bone IK, in the plane the animation bent
   them in.

Steps 2 and 3 repeat eight times (or until every effector is within 0.1 mm), because a bending
spine moves the shoulders.

Stiffness means one thing: the share of each turn a spine, neck or shoulder joint declines,
which decides which joints do the bending. Limits mean another: how far a joint may turn from
where the animation left it. Arms and legs are solved exactly, so their stiffness does nothing,
but their limits hold. A pin is an effector whose target is where the animation put the joint.

### The rig is detected, not authored

The full-body rig comes from the skeleton's humanoid roles, through the same detection as the
retarget profile, so every humanoid the engine already understands has one. It gets defaults
that suit a person: a lower back stiffer than the chest, a neck that turns less than the spine,
and shoulders that only shrug. Gameplay can change any joint's stiffness and limit
(`fbik_set_joint`).

### Effectors are world-space, converted each tick

Gameplay's effectors are kept in world space and converted into the character's space each fixed
tick, so a hand on a rail stays on the rail as the character moves (the same as Phase 20's
targets). The solve runs in `update_rigs` **after** the limb targets, look-ats and feet. Whatever
gameplay put an effector on ends there even if a look-at through the chest turned the shoulders,
and a pin holds a foot where foot placement put it on the ground, not where the clip had it.

### Rig nodes are pose expressions

Each rig node is a `PoseExpr` that takes a source pose and corrects it. Full Body IK, Spline IK,
Aim, Constraint and Spring are evaluated lazily like every other pose node, blend and layer like
them, and sit inside states. There is no second graph type to learn, compile or debug. A Spring
node keeps its motion in the graph's state, keyed by the node, and forgets it when the node is
not reached (as a clip forgets its time). It swings in world space, so `GraphState::evaluate_in`
takes the character's world matrix.

### The debugger records only while it is open

With `record_rig` set on a graph or a rig, each rig node, and the gameplay solve, writes down a
`RigStep`: the joints in model space before and after, the effectors and where they were going,
and constraint lines. The editor lists the steps and draws one, before or after. Recording is
off by default, so a shipped game copies nothing.

## Consequences

- The solver is for humanoids. A quadruped or a creature gets the rig nodes (spline IK, aim,
  constraints, springs) but not the full-body solve.
- Leaning is a heuristic: the spine leans towards what the hands still cannot reach. That is
  convincing for reaching and bracing, but it is not a balance model. A character never shifts
  its weight over a foot to stay up.
- The hips translate but turn only when a hips effector gives a rotation. A whole-body twist
  towards a target behind the character is the spine's job and stops at the spine's limits.
- Nothing here is physical. A powered ragdoll's motors follow whatever pose the solve leaves,
  since the rigs run before the ragdolls are driven, which is how a reaching character pushes
  on the world.

## Amendment (2026-10-10, the audit of Phases 36-67)

- **Recording can be asked for before the rig exists.** A skinned humanoid with no rig gets its
  full-body rig from the first effector gameplay sets, so the debugger had nothing to switch on
  until then, and the editor said the figure had no rig. `ackee_engine::rigs::record_rig` now
  remembers the request on such an entity (a `RecordRig` marker) and the rig it is given records
  from its first solve; the editor calls it.
- **Spline IK puts the tip on a reachable target.** Its FABRIK passes were fixed at eight, and a
  1 m tail ended up to 8 cm short; it now runs up to 64 passes and stops once the tip is within
  a tenth of a millimetre (`SPLINE_TIP_TOLERANCE`), and the tests hold the tip to a millimetre.
- **Each rig node is tested as a graph node.** An animation graph asset with each node, on the
  test humanoid, compiled and evaluated by the engine: the node's promise (a hand on its point,
  a tip on its target, an axis on its target, a hand on another), a reference pose to a tenth of
  a millimetre, and the rig debugger's step for it; the Spring swings an arm while the figure is
  carried and repeats to the bit.
