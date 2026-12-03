# Full-body IK and rig nodes

Phase 65 adds a solver over the whole humanoid and five rig nodes for animation graphs. Phase 20's
rigs ([Rigs and IK](rigs-and-ik.md)) solve one limb or one chain at a time. The full-body solver
moves the hips, bends the spine and reaches with the arms and legs together. It is what a
character needs to reach a shelf, brace a hand against a wall or carry something with both hands
while keeping its feet planted. The rig nodes do the same work inside an animation graph,
alongside clips, blends and state machines. A rig debugger in the editor shows what each node did.

## Effectors

Every humanoid gets a full-body rig. The engine builds it from the skeleton's humanoid roles: the
hips, the joints from the hips up to the head, and each arm and leg with its three joints (and a
shoulder above the arm, if the skeleton has one). Gameplay drives it through six **effectors**:

| Effector | Joint |
|---|---|
| `hips` | the hips |
| `head` | the head |
| `left_hand`, `right_hand` | each hand |
| `left_foot`, `right_foot` | each foot |

An effector is given a world-space position, an optional rotation and a weight. The weight is how
far from the animation towards the target the joint goes. Zero releases the effector. An effector
can also be **pinned**: it holds its joint where the animation puts it, and the rest of the body
moves around it.

```rust
let me = ctx.entity();
let shelf = ctx.transform().translation + Vec3::new(-0.3, 1.0, 0.42);
ctx.set_effector(me, "right_hand", shelf, None, weight);
ctx.pin_effector(me, "left_foot", weight);
ctx.pin_effector(me, "right_foot", weight);
if let Some(miss) = ctx.effector_error(me, "right_hand") {
    // How far the hand ended from the shelf at the last solve, metres.
}
```

```cpp
set_effector(me, "right_hand", shelf, std::nullopt, weight);
pin_effector(me, "left_foot", weight);
pin_effector(me, "right_foot", weight);
if (const auto miss = effector_error(me, "right_hand")) { /* metres */ }
```

Targets are kept in world space and converted into the character's space every fixed tick. A hand
on a rail stays on the rail while the character moves. The solve runs after the animation graph
and after Phase 20's limb targets, look-ats and foot placement. Whatever has an effector ends where
it says, even if a look-at turned the chest, and a pinned foot holds where the ground put it.

### How a solve goes

1. **The body moves.** A hand that cannot reach its target from the shoulder drags the hips
   towards it. A hips effector puts the hips where it says. Feet that are pinned or targeted hold
   the body back: the hips go no further from a planted foot than the leg reaches.
2. **The torso bends.** The spine and neck turn, one joint at a time from the top down. They put
   the head on its effector, or lean the shoulders towards hands that still cannot reach. A
   shoulder joint shrugs towards a hand that is nearly out of reach.
3. **The limbs reach.** Each arm and leg with an effector bends onto it. The limb keeps the plane
   the animation bent it in, so elbows and knees never flip.

Steps 2 and 3 repeat eight times, since a bending spine moves the shoulders.

### Stiffness and limits

Each joint has a **stiffness**, from 0 to 1. It is the share of each turn of the spine, neck and
shoulders that the joint declines, so a stiff lower back leaves the bending to the chest. Each
joint also has a **limit**: the furthest it may turn from where the animation left it.

The detected rig starts with these defaults:

| Joints | Stiffness | Limit |
|---|---|---|
| Spine joints | 0.5 | about 34° |
| Neck | 0.6 | about 52° |
| Shoulders | 0.7 | about 26° |

```rust
ctx.set_ik_joint(me, "mixamorig:Spine", 0.8, 20.0); // stiffness, degrees
ctx.set_ik_body(me, 0.5, 0.5);                      // body pull, lean
```

`set_ik_body` sets how much of the gap that a hand cannot reach the body closes by moving the hips
(`body_pull`), and how much by leaning the spine (`lean`). Both are 0 to 1. Arms and legs are
solved exactly, so their stiffness does nothing, but their limits still hold.

## Rig nodes

The **Animation|Rig** category of an animation graph holds the five nodes below, and the two
warps of [The Animator's Desk](animators-desk.md) (**Orientation Warp** and **Slope Warp**). Each
takes a pose and corrects it in the character's model space, so it blends, layers and sits inside
states like any other pose node.

| Node | What it does |
|---|---|
| **Full Body IK** | The solver above, with a target and a weight for each effector as pins. With `PinFeet` set, a foot that has no effector stays where the source pose put it. |
| **Spline IK** | Lays the chain from `Root` down to `Tip` along a curve to `Target`. Tails, spines and tentacles bend evenly instead of kinking at one joint. Bones keep their lengths, and a target within reach has the tip on it to a tenth of a millimetre. |
| **Aim** | Turns `Joint` so that its `Axis` (in its own space) points at `Target`, for a turret's barrel, a head or a palm. |
| **Constraint** | Holds `Joint` to `Target` (another joint) by `Kind`. `Parent` follows it as a child would, keeping the offset between the two in the rest pose. `Point` sits where it is. `Orient` turns as it is turned. `Copy` takes its local rotation and scale, as a twist joint copying the wrist does. |
| **Spring** | The chain from `Root` to `Tip` swings on springs: ears, straps, antennae. The springs live in world space, so walking and turning swing them. Each node keeps its own motion from tick to tick. |

Every node takes a `Weight`. Joint names are the skeleton's own (`mixamorig:Tail1`). A name the
skeleton does not have leaves the pose as it was.

## The rig debugger

The inspector's Model section has a **Rig debugger** for the selected character. Tick **Record
what the rig does** and play the scene. Each tick, the list shows every rig node that ran, in
order, followed by gameplay's full-body solve. For each one it shows the furthest any joint moved
and the furthest any effector missed its target. Pick a row to draw that step over the scene:

- the skeleton **before** or **after** it;
- faint lines from each joint that moved to where it went;
- each effector's target as a cross, with a line from where its joint ended;
- each constraint's and aim's line.

A character that has no rig yet -- a skinned humanoid with no character file, such as the
character studio's figure, gets its full-body rig from the first effector gameplay sets -- can
be recorded all the same: the request is remembered, and the rig records from the tick it is
made, so the solve that attached it is in the list.

Nothing is recorded while the box is unticked, so a game that never opens the debugger pays
nothing for it.

## Determinism

Each solve iterates a fixed number of times over joints in a fixed order, with no randomness and
no reading of the frame time. The same pose and effectors give the same bits on every machine.
The character studio's figure reaches out with its right hand half a second in, with its feet
pinned. Its Rust and C++ modules report the same pose and the same `reach_miss`, which is how
`ackee parity` holds the solve to C++ and Rust. A skinned humanoid that the scene gives no rig
gets one, full body only, the first time gameplay sets an effector on it.