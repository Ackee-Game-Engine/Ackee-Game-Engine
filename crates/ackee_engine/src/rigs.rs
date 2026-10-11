//! Rigs on entities: inverse kinematics, look-at and foot placement, as a correction of the
//! pose the animation produced.
//!
//! A character file names a `*.rig.ron`, or, for a skeleton whose joints play recognisable
//! humanoid roles, gets the one [`RigAsset::detect`] works out: both arms and legs, the head
//! and the eyes. The [`CharacterRig`] component holds that rig resolved against the skeleton
//! and the targets gameplay has set on it.
//!
//! [`update_rigs`] runs in `FixedUpdate` after the animation graphs and before the ragdolls
//! are driven: it takes the animator's pose, casts the ground rays a planted foot needs, runs
//! [`Rig::apply`] and writes the result back as a **correction**
//! ([`Animator::set_corrected_pose`]) rather than as a new animation. That is what keeps a
//! look-at's limits limits: the correction is dropped whenever the animator samples, so every
//! step is solved from that step's animation instead of from the last step's answer. The
//! ragdoll's per-joint overrides still sit on top, and sockets read the whole thing after the
//! read-back, which is what keeps a torch in a hand inverse kinematics has just moved.
//!
//! **Determinism.** Targets are kept in `BTreeMap`s and applied in name order, entities are
//! walked in entity order, the ground rays are cast against the physics world as it stands
//! after the last step, and the smoothing filter is stepped by the fixed step alone. Nothing
//! reads the frame time or the camera.

use std::collections::BTreeMap;

use ackee_anim::ik::ModelPose;
use ackee_anim::{
    Effector, EffectorGoal, FullBodyRig, Goal, IkTarget, JointSettings, Rig, RigAsset, RigStep,
    ToeGround, ik,
};
use ackee_asset::animation::{JointPose, Skeleton};
use ackee_core::FixedTime;
use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{LayerMask, Physics};
use ackee_render::animation::Animator;

use crate::characters::{socket_transform, world_matrix};

/// How fast a foot's ground offset catches up, as the time constant of a critically damped
/// filter in seconds. A tenth of a second is quick enough to follow a step onto a kerb and
/// slow enough that a ray that flickers between two surfaces does not.
const FOOT_SMOOTHING: f32 = 0.1;

/// How far an entity may move in one step before its feet are taken to have been teleported:
/// a pinned foot is let go of on the spot rather than dragged across the gap.
const TELEPORT_DISTANCE: f32 = 1.0;

/// The slowest root motion that stride warping compares the entity's speed with, m/s. Below it
/// the character is standing, and a ratio of two small numbers would only be noise.
const MIN_STRIDE_SPEED: f32 = 0.05;

/// A foot pinned where it planted, in world space.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pin {
    position: Vec3,
    rotation: Quat,
}

/// A foot blending from where it was pinned back to the animation.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Release {
    from: Pin,
    elapsed: f32,
}

/// Where a foot is at the moment, smoothed.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct FootState {
    /// How far above or below the animated ankle the ground is, metres.
    offset: f32,
    /// Its rate of change, which is what makes the filter critically damped rather than a
    /// lag that overshoots.
    velocity: f32,
    /// The ground's normal, in the character's model space.
    normal: Vec3,
    /// How much of the correction applies: one for a planted foot, zero for one in the air.
    weight: f32,
    /// Where the foot is pinned, while it is (foot locking).
    pin: Option<Pin>,
    /// The blend back to the animation after the foot lifted.
    release: Option<Release>,
    /// The animated (and stride-warped) ankle at the last step, in model space: how fast the
    /// foot moves over the ground is measured from it.
    last_ankle: Option<Vec3>,
}

/// What one of a character's feet is doing, for gameplay and the ABI to read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootReport {
    /// Pinned where it planted (foot locking).
    pub locked: bool,
    /// Where it is pinned, in world space; the origin while it is not.
    pub pinned_at: Vec3,
    /// How far the foot rolled onto its ball at the last step, radians.
    pub toe_roll: f32,
    /// The ratio its stride is scaled by along the direction of travel: one unless stride
    /// warping is on and the character is outpacing or lagging its root motion.
    pub stride_ratio: f32,
}

/// [`set_foot_features`]: foot locking.
pub const FOOT_LOCK: u32 = 1;
/// [`set_foot_features`]: toe roll.
pub const FOOT_TOE_ROLL: u32 = 2;
/// [`set_foot_features`]: stride warping.
pub const FOOT_STRIDE_WARP: u32 = 4;
/// Every foot feature [`set_foot_features`] knows.
pub const FOOT_FEATURES: u32 = FOOT_LOCK | FOOT_TOE_ROLL | FOOT_STRIDE_WARP;

/// Feet that follow the ground under them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootPlacement {
    pub enabled: bool,
    /// Which collision layers the ground rays hit.
    pub layers: LayerMask,
    /// The ankle height above which a foot counts as swinging and takes no correction, as a
    /// multiple of the foot's own `ankle_height`.
    pub lift: f32,
}

impl Default for FootPlacement {
    fn default() -> Self {
        Self {
            enabled: false,
            layers: LayerMask::ALL,
            lift: 3.0,
        }
    }
}

/// A rig playing on an entity.
pub struct CharacterRig {
    pub rig: Rig,
    pub feet: FootPlacement,
    /// Per foot of the rig, in the rig's order.
    foot_states: Vec<FootState>,
    /// Look-at targets in world space, converted to model space each tick so that a character
    /// walking past a fixed point keeps looking at the point rather than at a point that walks
    /// with it.
    world_look: BTreeMap<String, (Vec3, f32)>,
    /// Targets that follow another entity's socket: chain to (entity, socket, weight).
    socket_targets: BTreeMap<String, (Entity, String, f32)>,
    /// Targets given in world space, converted to model space each tick.
    world_targets: BTreeMap<String, (Vec3, Option<Quat>, f32)>,
    /// Where the entity was at the last step, for how far it moved since.
    last_origin: Option<Vec3>,
    /// The entity's speed along its root motion's direction over the root motion's own speed,
    /// smoothed: what stride warping scales a stride by, before each foot's limits.
    stride_ratio: f32,
    /// The skeleton's humanoid for full-body IK (Phase 65a), if it is one.
    pub full_body: Option<FullBodyRig>,
    /// What gameplay asked of each effector, in world space.
    effectors: BTreeMap<Effector, WorldEffector>,
    /// How far each effector ended from its target at the last solve, metres.
    effector_errors: BTreeMap<Effector, f32>,
    /// Whether the last full-body solve is written down for the rig debugger (Phase 65c).
    pub record: bool,
    last_solve: Option<RigStep>,
}

/// An effector as gameplay set it: in world space, converted to the character's space each
/// tick, so a hand on a rail stays on the rail as the character moves.
#[derive(Debug, Clone, Copy, PartialEq)]
enum WorldEffector {
    Target {
        position: Vec3,
        rotation: Option<Quat>,
        weight: f32,
    },
    Pin {
        weight: f32,
    },
}

impl Component for CharacterRig {}

impl std::fmt::Debug for CharacterRig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CharacterRig")
            .field("feet", &self.feet.enabled)
            .field("targets", &self.world_targets.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl CharacterRig {
    pub fn new(rig: Rig) -> Self {
        let foot_states = vec![FootState::default(); rig.feet.len()];
        Self {
            rig,
            feet: FootPlacement::default(),
            foot_states,
            world_look: BTreeMap::new(),
            socket_targets: BTreeMap::new(),
            world_targets: BTreeMap::new(),
            last_origin: None,
            stride_ratio: 1.0,
            full_body: None,
            effectors: BTreeMap::new(),
            effector_errors: BTreeMap::new(),
            record: false,
            last_solve: None,
        }
    }

    /// What the last full-body solve did, if it was recorded.
    pub fn last_solve(&self) -> Option<&RigStep> {
        self.last_solve.as_ref()
    }

    /// The effectors gameplay has set, by name, with their world-space targets (a pin's is
    /// `None`) and weights.
    pub fn effectors(&self) -> Vec<(&'static str, Option<Vec3>, f32)> {
        self.effectors
            .iter()
            .map(|(effector, goal)| match *goal {
                WorldEffector::Target {
                    position, weight, ..
                } => (effector.name(), Some(position), weight),
                WorldEffector::Pin { weight } => (effector.name(), None, weight),
            })
            .collect()
    }

    /// What one foot (by its index in the rig) is doing.
    pub fn foot_report(&self, foot: usize) -> Option<FootReport> {
        let desc = self.rig.feet.get(foot)?;
        let state = self.foot_states.get(foot).copied().unwrap_or_default();
        let stride_ratio = if desc.stride.enabled && self.feet.enabled {
            stride_limits(self.stride_ratio, &desc.stride)
        } else {
            1.0
        };
        Some(FootReport {
            locked: state.pin.is_some(),
            pinned_at: state.pin.map_or(Vec3::ZERO, |pin| pin.position),
            toe_roll: self.rig.toe_rolls.get(foot).copied().unwrap_or(0.0),
            stride_ratio,
        })
    }

    /// Which of [`FOOT_LOCK`], [`FOOT_TOE_ROLL`] and [`FOOT_STRIDE_WARP`] are on for a foot.
    pub fn foot_features(&self, foot: usize) -> Option<u32> {
        let desc = self.rig.feet.get(foot)?;
        let bit = |on: bool, bit: u32| if on { bit } else { 0 };
        Some(
            bit(desc.lock.enabled, FOOT_LOCK)
                | bit(desc.toe_roll.enabled, FOOT_TOE_ROLL)
                | bit(desc.stride.enabled, FOOT_STRIDE_WARP),
        )
    }

    /// The rig a character asks for: its `*.rig.ron`, else the one its skeleton's joint names
    /// suggest, else nothing (a skeleton that is not a humanoid and names no rig has no chains
    /// to solve). The error names the file and the chain.
    pub fn for_skeleton(
        asset: Option<&RigAsset>,
        skeleton: &Skeleton,
    ) -> Result<Option<Self>, String> {
        let detected;
        let asset = match asset {
            Some(asset) => asset,
            None => {
                detected = RigAsset::detect(skeleton);
                if detected.limbs.is_empty() && detected.look_at.is_empty() {
                    return Ok(None);
                }
                &detected
            }
        };
        let mut rig = Self::new(Rig::new(asset, skeleton)?);
        rig.full_body = FullBodyRig::detect(skeleton);
        Ok(Some(rig))
    }
}

// ----- Full-body IK (Phase 65a) ---------------------------------------------------------

/// The rig debugger asked to record an entity that has no rig yet (Phase 65c): a skinned
/// humanoid whose full-body rig gameplay attaches with its first effector. That rig records
/// from the moment it is made, so the solve that attached it is already written down.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RecordRig;

impl Component for RecordRig {}

/// Switches the rig debugger's recording (Phase 65c) on or off for an entity: its animation
/// graph's rig nodes and its gameplay full-body solve. A skinned humanoid with neither yet --
/// the character studio's figure before its first reach -- is remembered, and records from
/// the moment gameplay gives it a rig. False for an entity with no graph, no rig and no
/// humanoid skeleton.
pub fn record_rig(world: &mut World, entity: Entity, record: bool) -> bool {
    let mut found = false;
    if let Some(graph) = world.get_mut::<crate::animation_graph::AnimationGraph>(entity) {
        graph.set_record_rig(record);
        found = true;
    }
    if let Some(rig) = world.get_mut::<CharacterRig>(entity) {
        rig.record = record;
        found = true;
    }
    let humanoid = world
        .get::<Animator>(entity)
        .is_some_and(|animator| FullBodyRig::detect(animator.skeleton()).is_some());
    match record {
        true if humanoid && !world.has::<CharacterRig>(entity) => {
            found = world.insert(entity, RecordRig).is_ok() || found;
        }
        _ => {
            world.remove::<RecordRig>(entity);
        }
    }
    found
}

/// The entity's rig with a full body to solve. A skinned humanoid that was given no rig (a mesh
/// with an animator and no character file) gets one the first time gameplay asks for an
/// effector: its full body and nothing else, so its limbs and feet are left as they were.
fn full_body_rig(world: &mut World, entity: Entity) -> Option<&mut CharacterRig> {
    if !world.has::<CharacterRig>(entity) {
        let skeleton = world.get::<Animator>(entity)?.skeleton().clone();
        let full_body = FullBodyRig::detect(&skeleton)?;
        let mut rig = CharacterRig::new(Rig::new(&RigAsset::default(), &skeleton).ok()?);
        rig.full_body = Some(full_body);
        // Recording asked for before the rig existed starts with it.
        rig.record = world.remove::<RecordRig>(entity).is_some();
        world.insert(entity, rig).ok()?;
        // As for a character that names a rig: the animator samples on the fixed step, before
        // the rigs correct it, and never at the frame rate, which would drop the correction.
        if let Some(animator) = world.get_mut::<Animator>(entity) {
            animator.always_sample = true;
            animator.fixed_step = true;
        }
    }
    world
        .get_mut::<CharacterRig>(entity)
        .filter(|rig| rig.full_body.is_some())
}

/// Puts an effector (`hips`, `head`, `left_hand`, `right_hand`, `left_foot` or `right_foot`) at
/// a world-space position, and its joint at a world-space rotation if one is given. `weight`
/// is how far from the animation towards it; zero releases it. False for an entity whose
/// skeleton is not a humanoid, or a name that is not an effector.
pub fn fbik_set_effector(
    world: &mut World,
    entity: Entity,
    effector: &str,
    position_world: Vec3,
    rotation_world: Option<Quat>,
    weight: f32,
) -> bool {
    let (Some(effector), Some(rig)) = (Effector::parse(effector), full_body_rig(world, entity))
    else {
        return false;
    };
    if weight <= 0.0 || !position_world.is_finite() {
        rig.effectors.remove(&effector);
        return true;
    }
    rig.effectors.insert(
        effector,
        WorldEffector::Target {
            position: position_world,
            rotation: rotation_world.filter(|q| q.is_finite()),
            weight: weight.min(1.0),
        },
    );
    true
}

/// Holds an effector where the animation puts it, so the rest of the body moves around it: a
/// foot that stays planted while the hands reach.
pub fn fbik_pin_effector(world: &mut World, entity: Entity, effector: &str, weight: f32) -> bool {
    let (Some(effector), Some(rig)) = (Effector::parse(effector), full_body_rig(world, entity))
    else {
        return false;
    };
    if weight <= 0.0 {
        rig.effectors.remove(&effector);
    } else {
        rig.effectors.insert(
            effector,
            WorldEffector::Pin {
                weight: weight.min(1.0),
            },
        );
    }
    true
}

/// Releases an effector.
pub fn fbik_clear_effector(world: &mut World, entity: Entity, effector: &str) -> bool {
    let (Some(effector), Some(rig)) = (Effector::parse(effector), full_body_rig(world, entity))
    else {
        return false;
    };
    rig.effectors.remove(&effector);
    rig.effector_errors.remove(&effector);
    true
}

/// Sets a joint's stiffness (0 to 1) and how far it may turn from the animation, in degrees
/// (180 or more is no limit). False for a joint the skeleton has not got.
pub fn fbik_set_joint(
    world: &mut World,
    entity: Entity,
    joint: &str,
    stiffness: f32,
    max_degrees: f32,
) -> bool {
    let index = world
        .get::<Animator>(entity)
        .and_then(|animator| animator.skeleton().joint_index(joint));
    let (Some(index), Some(rig)) = (index, full_body_rig(world, entity)) else {
        return false;
    };
    let Some(full_body) = rig.full_body.as_mut() else {
        return false;
    };
    full_body.joints.insert(
        index,
        JointSettings {
            stiffness: if stiffness.is_finite() {
                stiffness.clamp(0.0, 1.0)
            } else {
                0.0
            },
            max_angle: if max_degrees.is_finite() {
                max_degrees.to_radians().clamp(0.0, std::f32::consts::PI)
            } else {
                std::f32::consts::PI
            },
        },
    );
    true
}

/// How much of the gap a hand cannot reach the body closes by moving (`body_pull`) and by
/// leaning (`lean`), each 0 to 1.
pub fn fbik_set_body(world: &mut World, entity: Entity, body_pull: f32, lean: f32) -> bool {
    let Some(full_body) = full_body_rig(world, entity).and_then(|rig| rig.full_body.as_mut())
    else {
        return false;
    };
    let unit = |v: f32| {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    full_body.body_pull = unit(body_pull);
    full_body.lean = unit(lean);
    true
}

/// How far an effector ended from its target at the last solve, metres; `None` for one that
/// has not been solved.
pub fn fbik_effector_error(world: &World, entity: Entity, effector: &str) -> Option<f32> {
    let effector = Effector::parse(effector)?;
    world
        .get::<CharacterRig>(entity)?
        .effector_errors
        .get(&effector)
        .copied()
}

/// Solves the full body towards gameplay's effectors, in the character's model space. Returns
/// whether it ran.
fn solve_full_body(
    rig: &mut CharacterRig,
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    matrix: Mat4,
) -> bool {
    let Some(full_body) = rig.full_body.as_ref() else {
        return false;
    };
    if rig.effectors.is_empty() {
        rig.effector_errors.clear();
        rig.last_solve = None;
        return false;
    }
    let to_model = matrix.inverse();
    let turn = to_model.to_scale_rotation_translation().1;
    let goals: BTreeMap<Effector, EffectorGoal> = rig
        .effectors
        .iter()
        .map(|(&effector, goal)| {
            let goal = match *goal {
                WorldEffector::Target {
                    position,
                    rotation,
                    weight,
                } => EffectorGoal::Target(Goal {
                    position: to_model.transform_point3(position),
                    rotation: rotation.map(|q| (turn * q).normalize()),
                    weight,
                }),
                WorldEffector::Pin { weight } => EffectorGoal::Pin { weight },
            };
            (effector, goal)
        })
        .collect();
    let before = rig.record.then(|| ModelPose::new(skeleton, pose).positions);
    rig.effector_errors = full_body.solve(skeleton, pose, &goals);
    rig.last_solve = before.map(|before| {
        let after = ModelPose::new(skeleton, pose).positions;
        let effectors = goals
            .iter()
            .filter_map(|(&effector, goal)| {
                let joint = full_body.joint(effector)?;
                let target = match goal {
                    EffectorGoal::Target(goal) => {
                        before[joint].lerp(goal.position, goal.weight.clamp(0.0, 1.0))
                    }
                    EffectorGoal::Pin { .. } => before[joint],
                };
                Some((after[joint], target))
            })
            .collect();
        RigStep {
            node: 0,
            kind: "Full Body IK",
            before,
            after,
            effectors,
            lines: Vec::new(),
        }
    });
    true
}

// ----- The gameplay API ------------------------------------------------------------------

/// Points a chain's end at a world-space position, optionally setting its rotation too.
/// `weight` is how much of the way there the chain goes; zero releases it, as
/// [`ik_clear_target`] does. False for an entity with no rig, or a chain the rig has not got.
pub fn ik_set_target(
    world: &mut World,
    entity: Entity,
    chain: &str,
    position_world: Vec3,
    rotation_world: Option<Quat>,
    weight: f32,
) -> bool {
    let Some(rig) = world.get_mut::<CharacterRig>(entity) else {
        return false;
    };
    if !rig.rig.has_chain(chain) {
        return false;
    }
    rig.socket_targets.remove(chain);
    rig.world_targets
        .insert(chain.to_owned(), (position_world, rotation_world, weight));
    true
}

/// Releases a chain. False for an entity with no rig or a chain it has not got.
pub fn ik_clear_target(world: &mut World, entity: Entity, chain: &str) -> bool {
    let Some(rig) = world.get_mut::<CharacterRig>(entity) else {
        return false;
    };
    if !rig.rig.has_chain(chain) {
        return false;
    }
    rig.world_targets.remove(chain);
    rig.socket_targets.remove(chain);
    rig.rig.targets.remove(chain);
    true
}

/// Puts a chain's end on another entity's socket -- a hand on the grip of a rifle another
/// character is holding -- and keeps it there as both move. The socket is resolved each tick,
/// so the two need not spawn in any particular order.
pub fn ik_set_target_socket(
    world: &mut World,
    entity: Entity,
    chain: &str,
    other_entity: Entity,
    socket_name: &str,
    weight: f32,
) -> bool {
    let Some(rig) = world.get_mut::<CharacterRig>(entity) else {
        return false;
    };
    if !rig.rig.has_chain(chain) {
        return false;
    }
    rig.world_targets.remove(chain);
    rig.socket_targets.insert(
        chain.to_owned(),
        (other_entity, socket_name.to_owned(), weight),
    );
    true
}

/// Turns a look-at chain towards a world-space point. The point is converted into the
/// character's space every tick, so a character walking past a lamp keeps looking at the lamp.
/// False for an entity with no rig or a chain it has not got.
pub fn look_at(
    world: &mut World,
    entity: Entity,
    chain: &str,
    target_world: Vec3,
    weight: f32,
) -> bool {
    let Some(rig) = world.get_mut::<CharacterRig>(entity) else {
        return false;
    };
    if !rig.rig.has_chain(chain) {
        return false;
    }
    rig.world_look
        .insert(chain.to_owned(), (target_world, weight));
    true
}

/// Stops a look-at chain looking.
pub fn clear_look_at(world: &mut World, entity: Entity, chain: &str) -> bool {
    let Some(rig) = world.get_mut::<CharacterRig>(entity) else {
        return false;
    };
    rig.world_look.remove(chain);
    rig.rig.look_targets.remove(chain);
    true
}

/// Turns foot placement on or off for an entity. False without a rig.
pub fn set_foot_placement(world: &mut World, entity: Entity, enabled: bool) -> bool {
    match world.get_mut::<CharacterRig>(entity) {
        Some(rig) => {
            rig.feet.enabled = enabled;
            true
        }
        None => false,
    }
}

/// Turns foot locking, toe roll or stride warping (any of [`FOOT_LOCK`], [`FOOT_TOE_ROLL`] and
/// [`FOOT_STRIDE_WARP`] in `features`) on or off for one foot, named by its leg's limb
/// (`left_leg`), or for every foot when `foot` is `None`. The rest of each setting stays as
/// the rig file has it. All three act while foot placement is on.
///
/// False for an entity with no rig, a foot the rig has not got, bits it does not know, and
/// toe roll on a foot without toes under its ankle; for every foot, toe roll goes to the feet
/// that have them and is refused only where none has. Nothing changes when it is false.
pub fn set_foot_features(
    world: &mut World,
    entity: Entity,
    foot: Option<&str>,
    features: u32,
    enabled: bool,
) -> bool {
    if features & !FOOT_FEATURES != 0 {
        return false;
    }
    let Some(skeleton) = world
        .get::<Animator>(entity)
        .map(|animator| animator.skeleton().clone())
    else {
        return false;
    };
    let Some(rig) = world.get_mut::<CharacterRig>(entity) else {
        return false;
    };
    let feet: Vec<usize> = match foot {
        Some(name) => match rig.rig.foot_index(name) {
            Some(index) => vec![index],
            None => return false,
        },
        None => (0..rig.rig.feet.len()).collect(),
    };
    let rollable: Vec<usize> = feet
        .iter()
        .copied()
        .filter(|&index| rig.rig.can_toe_roll(&skeleton, index))
        .collect();
    if features & FOOT_TOE_ROLL != 0 && enabled {
        let refused = match foot {
            Some(_) => rollable.len() != feet.len(),
            None => rollable.is_empty(),
        };
        if refused {
            return false;
        }
    }
    for index in feet {
        let desc = &mut rig.rig.feet[index];
        if features & FOOT_LOCK != 0 {
            desc.lock.enabled = enabled;
        }
        if features & FOOT_TOE_ROLL != 0 && (!enabled || rollable.contains(&index)) {
            desc.toe_roll.enabled = enabled;
        }
        if features & FOOT_STRIDE_WARP != 0 {
            desc.stride.enabled = enabled;
        }
    }
    true
}

/// The foot features on for one foot, by its leg's limb. `None` for an entity with no rig and
/// a foot the rig has not got.
pub fn foot_features(world: &World, entity: Entity, foot: &str) -> Option<u32> {
    let rig = world.get::<CharacterRig>(entity)?;
    rig.foot_features(rig.rig.foot_index(foot)?)
}

/// What one foot, by its leg's limb, is doing: pinned or not and where, how far it rolled onto
/// its ball, and the ratio its stride is warped by. `None` for an entity with no rig and a foot
/// the rig has not got.
pub fn foot_report(world: &World, entity: Entity, foot: &str) -> Option<FootReport> {
    let rig = world.get::<CharacterRig>(entity)?;
    rig.foot_report(rig.rig.foot_index(foot)?)
}

// ----- The system ------------------------------------------------------------------------

/// What one entity's rig needs from the world before it can be solved.
struct RigInput {
    entity: Entity,
    world: Mat4,
    pose: Vec<JointPose>,
    /// Ground under each foot, in model space: the point, the normal and how planted the foot
    /// is; `None` where no ground was found within the foot's reach.
    ground: Vec<Option<(f32, Vec3, f32)>>,
    /// Each foot's animated ankle in model space, moved along the direction of travel, where
    /// stride warping is on for some foot; `None` reads the ankles from the pose as before.
    ankles: Option<Vec<Option<Vec3>>>,
    /// The smoothed stride ratio after this step.
    stride_ratio: f32,
    /// Resolved socket targets, in model space.
    sockets: BTreeMap<String, (Vec3, f32)>,
}

/// How the entity moved over this step, for what foot locking and stride warping measure.
struct Motion {
    matrix: Mat4,
    /// How far the entity moved since the last step, in world space; `None` on its first.
    moved: Option<Vec3>,
    step: f32,
}

/// Solves every rig for one fixed step and writes the corrected poses back.
pub fn update_rigs(world: &mut World) {
    let step = world
        .resource::<FixedTime>()
        .map_or(0.0, FixedTime::step_secs);
    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &CharacterRig)>()
        .map(|(entity, _)| entity)
        .collect();
    if entities.is_empty() {
        return;
    }
    entities.sort_unstable_by_key(|entity| entity.to_bits());

    // Reading the world first and solving afterwards: the solvers need the pose, the physics
    // world and other entities' joints at once, and a component borrow reaches one of those.
    let mut inputs: Vec<RigInput> = Vec::with_capacity(entities.len());
    for &entity in &entities {
        let Some(animator) = world.get::<Animator>(entity) else {
            continue;
        };
        let pose = animator.posed().to_vec();
        let skeleton = animator.skeleton().clone();
        let matrix = world_matrix(world, entity);
        let (ankles, stride_ratio) = warped_ankles(world, entity, &skeleton, &pose, matrix, step);
        let ground = ground_under_feet(world, entity, &skeleton, &pose, ankles.as_deref(), matrix);
        let sockets = socket_points(world, entity);
        inputs.push(RigInput {
            entity,
            world: matrix,
            pose,
            ground,
            ankles,
            stride_ratio,
            sockets,
        });
    }

    let mut solved: Vec<(Entity, Vec<JointPose>)> = Vec::with_capacity(inputs.len());
    for mut input in inputs {
        let Some(animator) = world.get::<Animator>(input.entity) else {
            continue;
        };
        let skeleton = animator.skeleton().clone();
        let Some(rig) = world.get_mut::<CharacterRig>(input.entity) else {
            continue;
        };
        let origin = input.world.transform_point3(Vec3::ZERO);
        let motion = Motion {
            matrix: input.world,
            moved: rig.last_origin.map(|last| origin - last),
            step,
        };
        rig.last_origin = Some(origin);
        rig.stride_ratio = input.stride_ratio;
        apply_world_targets(rig, input.world, &input.sockets);
        let balls = apply_foot_placement(
            rig,
            &skeleton,
            &input.pose,
            &input.ground,
            input.ankles.as_deref(),
            &motion,
        );
        // The ground under the balls of the feet, found where the legs are about to put them:
        // a second borrow of the world, so the rig's is given back first.
        if balls.iter().any(Option::is_some) {
            let toe_grounds = ground_under_balls(world, input.entity, &balls, input.world);
            let Some(rig) = world.get_mut::<CharacterRig>(input.entity) else {
                continue;
            };
            rig.rig.toe_grounds = toe_grounds;
        }
        let Some(rig) = world.get_mut::<CharacterRig>(input.entity) else {
            continue;
        };
        let active = rig.rig.is_active();
        if active {
            rig.rig.apply(&skeleton, &mut input.pose, input.world, step);
        }
        // The whole body last (Phase 65a), so what gameplay put an effector on ends there
        // whatever a look-at did to the chest, and a pinned foot holds where the ground put it.
        let full_body = solve_full_body(rig, &skeleton, &mut input.pose, input.world);
        if !active && !full_body {
            continue;
        }
        solved.push((input.entity, input.pose));
    }

    for (entity, pose) in solved {
        if let Some(animator) = world.get_mut::<Animator>(entity) {
            // A correction, not a new animation: the next step solves from the animation
            // again, so a look-at's limits hold instead of compounding one tick at a time.
            animator.set_corrected_pose(&pose);
            animator.always_sample = true;
        }
    }
}

/// Moves this tick's world-space targets into the character's model space.
fn apply_world_targets(
    rig: &mut CharacterRig,
    matrix: Mat4,
    sockets: &BTreeMap<String, (Vec3, f32)>,
) {
    let to_model = matrix.inverse();
    for (chain, (position, rotation, weight)) in &rig.world_targets {
        rig.rig.targets.insert(
            chain.clone(),
            IkTarget {
                position: to_model.transform_point3(*position),
                rotation: rotation
                    .map(|q| (to_model.to_scale_rotation_translation().1 * q).normalize()),
                weight: *weight,
            },
        );
    }
    for (chain, (position, weight)) in sockets {
        rig.rig.targets.insert(
            chain.clone(),
            IkTarget {
                position: to_model.transform_point3(*position),
                rotation: None,
                weight: *weight,
            },
        );
    }
    for (chain, (target, weight)) in &rig.world_look {
        rig.rig
            .look_targets
            .insert(chain.clone(), (to_model.transform_point3(*target), *weight));
    }
}

/// The world-space point of every socket target an entity's rig is holding.
///
/// Through [`socket_transform`], so a hand reaching for a socket arrives exactly where a torch
/// hung on that socket would be. That includes the offset a named character socket carries,
/// which this resolved for itself and dropped before now.
fn socket_points(world: &World, entity: Entity) -> BTreeMap<String, (Vec3, f32)> {
    let Some(rig) = world.get::<CharacterRig>(entity) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (chain, (other, socket, weight)) in &rig.socket_targets {
        if let Some((point, _)) = socket_transform(world, *other, socket) {
            out.insert(chain.clone(), (point, *weight));
        }
    }
    out
}

/// The ground under each of a character's feet, in the character's model space.
///
/// One ray per foot, straight down from the foot's reach above the animated ankle, cast
/// against the physics world -- which is where the terrain's colliders are too, so an island
/// and a ramp are the same query. The character's own bodies are excluded, or every ray would
/// stop on the leg it started in.
fn ground_under_feet(
    world: &World,
    entity: Entity,
    skeleton: &Skeleton,
    pose: &[JointPose],
    ankles: Option<&[Option<Vec3>]>,
    matrix: Mat4,
) -> Vec<Option<(f32, Vec3, f32)>> {
    let Some(rig) = world.get::<CharacterRig>(entity) else {
        return Vec::new();
    };
    if !rig.feet.enabled || rig.rig.feet.is_empty() {
        return vec![None; rig.rig.feet.len()];
    }
    let Some(physics) = world.resource::<Physics>() else {
        return vec![None; rig.rig.feet.len()];
    };
    let model = ModelPose::new(skeleton, pose);
    let to_model = matrix.inverse();
    // How planted a foot is is measured against the character's **lowest** foot, not against
    // its origin and not against the ground: a skeleton's origin can be anywhere (the test
    // figure's is at its hips), and measuring against the ground would half-release both feet
    // for standing on a step, which is the one case this exists for.
    let lowest = rig
        .rig
        .feet
        .iter()
        .filter_map(|foot| model.positions.get(foot.ankle).map(|p| p.y))
        .fold(f32::INFINITY, f32::min);
    rig.rig
        .feet
        .iter()
        .enumerate()
        .map(|(index, foot)| {
            // Where stride warping has moved it, which is where the foot is going to be.
            let ankle = match ankles {
                Some(ankles) => ankles.get(index).copied().flatten()?,
                None => model.positions.get(foot.ankle).copied()?,
            };
            let origin_model = ankle + Vec3::new(0.0, foot.max_step, 0.0);
            let origin = matrix.transform_point3(origin_model);
            let reach = foot.max_step * 2.0 + foot.ankle_height;
            let hit = physics.raycast_layers(
                origin,
                Vec3::NEG_Y,
                reach,
                Some(entity),
                rig.feet.layers,
            )?;
            let point = to_model.transform_point3(hit.point);
            let normal = to_model.transform_vector3(hit.normal).normalize_or_zero();
            // The sole, not the ankle: the offset is how far the ankle has to move for the
            // sole to sit on what the ray found.
            let wanted = point.y + foot.ankle_height;
            let offset = wanted - ankle.y;
            // Full weight while the animated ankle is down with the lowest one, falling to
            // none once the clip has lifted it `lift` soles' worth above it.
            let lifted = (ankle.y - lowest) / (foot.ankle_height * rig.feet.lift).max(1e-3);
            let weight = (1.0 - lifted).clamp(0.0, 1.0);
            Some((offset, normal, weight))
        })
        .collect()
}

/// Each foot's animated ankle in model space, moved along the direction of travel where stride
/// warping is on, and the smoothed stride ratio after this step. `None` where no foot of the
/// character warps (or foot placement is off): the ankles are then the pose's own, read where
/// they always were, and nothing here costs a thing.
///
/// The ratio is the entity's speed along its root motion's direction — however it moved: its
/// controller, the root motion itself, or gameplay — over the root motion's own speed. A foot's
/// distance from the pelvis along that direction is scaled by it (within the foot's limits), so
/// a walk whose entity moves at 1.4 times the clip's speed takes strides 1.4 times as long and
/// its planted foot stays where it landed. Without root motion (a graph whose character does
/// not extract it, or a clip standing still) the ratio drifts back to one.
fn warped_ankles(
    world: &World,
    entity: Entity,
    skeleton: &Skeleton,
    pose: &[JointPose],
    matrix: Mat4,
    step: f32,
) -> (Option<Vec<Option<Vec3>>>, f32) {
    let Some(rig) = world.get::<CharacterRig>(entity) else {
        return (None, 1.0);
    };
    if !rig.feet.enabled || !rig.rig.feet.iter().any(|foot| foot.stride.enabled) {
        return (None, 1.0);
    }
    let model = ModelPose::new(skeleton, pose);
    let animated: Vec<Option<Vec3>> = rig
        .rig
        .feet
        .iter()
        .map(|foot| model.positions.get(foot.ankle).copied())
        .collect();
    // The root motion's travel this step, in the character's space, and as the entity would
    // have been moved by it in the world (root motion turns but does not scale).
    let travel = world
        .get::<crate::animation_graph::AnimationGraph>(entity)
        .map_or(Vec3::ZERO, |graph| graph.root_travel().translation);
    let travel = Vec3::new(travel.x, 0.0, travel.z);
    let rotation = matrix.to_scale_rotation_translation().1;
    let reference = rotation * travel;
    let reference = Vec3::new(reference.x, 0.0, reference.z);
    let origin = matrix.transform_point3(Vec3::ZERO);
    let alpha = smoothing_alpha(FOOT_SMOOTHING, step);
    let speed = if step > 0.0 {
        reference.length() / step
    } else {
        0.0
    };
    let (direction, raw) = match (travel.try_normalize(), rig.last_origin) {
        (Some(direction), Some(last)) if speed >= MIN_STRIDE_SPEED => {
            let moved = origin - last;
            if moved.length() > TELEPORT_DISTANCE {
                (None, 1.0)
            } else {
                let along = moved.dot(reference.normalize_or_zero()) / step;
                (Some(direction), along / speed)
            }
        }
        _ => (None, 1.0),
    };
    let ratio = rig.stride_ratio + (raw - rig.stride_ratio) * alpha;
    let Some(direction) = direction else {
        return (Some(animated), ratio);
    };
    let pelvis = rig
        .rig
        .pelvis
        .and_then(|joint| model.positions.get(joint).copied())
        .unwrap_or(Vec3::ZERO);
    let ankles = rig
        .rig
        .feet
        .iter()
        .zip(animated)
        .map(|(foot, ankle)| {
            let ankle = ankle?;
            if !foot.stride.enabled {
                return Some(ankle);
            }
            let scale = stride_limits(ratio, &foot.stride) - 1.0;
            let along = (ankle - pelvis).dot(direction);
            Some(ankle + direction * (along * scale))
        })
        .collect();
    (Some(ankles), ratio)
}

/// A stride ratio held to a foot's limits.
fn stride_limits(ratio: f32, stride: &ackee_anim::StrideDesc) -> f32 {
    ratio.clamp(stride.min_ratio, stride.max_ratio.max(stride.min_ratio))
}

/// Turns the ground each foot found into a smoothed target for its leg, a tilt for the ankle
/// and a drop for the pelvis, pins the feet that have planted, and returns where the ball of
/// each foot that rolls is about to be (model space), for the toe probes.
fn apply_foot_placement(
    rig: &mut CharacterRig,
    skeleton: &Skeleton,
    pose: &[JointPose],
    ground: &[Option<(f32, Vec3, f32)>],
    ankles: Option<&[Option<Vec3>]>,
    motion: &Motion,
) -> Vec<Option<Vec3>> {
    let step = motion.step;
    rig.rig.toe_grounds.clear();
    rig.rig.toe_rolls.clear();
    if !rig.feet.enabled || rig.rig.feet.is_empty() {
        rig.rig.pelvis_offset = 0.0;
        // A foot that comes back to placement plants afresh.
        for state in &mut rig.foot_states {
            state.pin = None;
            state.release = None;
            state.last_ankle = None;
        }
        return Vec::new();
    }
    rig.foot_states
        .resize(rig.rig.feet.len(), FootState::default());
    if motion
        .moved
        .is_some_and(|moved| moved.length() > TELEPORT_DISTANCE)
    {
        // Teleported: a pinned foot would be dragged across the gap. Each plants afresh.
        for state in &mut rig.foot_states {
            state.pin = None;
            state.release = None;
            state.last_ankle = None;
        }
    }
    let model = ModelPose::new(skeleton, pose);
    let mut offsets: Vec<f32> = Vec::with_capacity(rig.rig.feet.len());
    let mut targets: Vec<(String, IkTarget)> = Vec::new();
    let mut balls: Vec<Option<Vec3>> = vec![None; rig.rig.feet.len()];
    for (index, foot) in rig.rig.feet.iter().enumerate() {
        let found = ground.get(index).copied().flatten();
        let (wanted, normal, weight) = found.unwrap_or((0.0, Vec3::Y, 0.0));
        let state = &mut rig.foot_states[index];
        critically_damped(
            &mut state.offset,
            &mut state.velocity,
            wanted,
            FOOT_SMOOTHING,
            step,
        );
        state.normal = normal;
        state.weight += (weight - state.weight) * smoothing_alpha(FOOT_SMOOTHING, step);
        offsets.push(state.offset.min(0.0) * state.weight);
        let ankle = match ankles {
            Some(ankles) => ankles.get(index).copied().flatten(),
            None => model.positions.get(foot.ankle).copied(),
        };
        let Some(ankle) = ankle else {
            continue;
        };
        let rotation = model
            .rotations
            .get(foot.ankle)
            .map(|animated| ik::align_to_ground(*animated, state.normal, foot.max_slope));
        let placed = ankle + Vec3::new(0.0, state.offset, 0.0);
        let target = if foot.lock.enabled || state.pin.is_some() || state.release.is_some() {
            let rotation = rotation.unwrap_or(Quat::IDENTITY);
            lock_foot(state, &foot.lock, placed, rotation, ankle, weight, motion)
        } else {
            IkTarget {
                position: placed,
                rotation,
                weight: state.weight,
            }
        };
        if foot.lock.enabled {
            state.last_ankle = Some(ankle);
        }
        // Where the ball is about to be: the foot as the animation has it, carried to the
        // target the leg is about to reach.
        if foot.toe_roll.enabled
            && let Some(toes) = foot.toes
            && let (Some(ball), Some(animated)) =
                (model.positions.get(toes), model.rotations.get(foot.ankle))
        {
            let from_ankle = *ball - model.positions[foot.ankle];
            let turned = target.rotation.unwrap_or(*animated) * animated.inverse();
            balls[index] = Some(target.position + turned * from_ankle);
        }
        targets.push((foot.limb.clone(), target));
    }
    // A foot that cannot reach its ground pulls the whole character down rather than
    // straightening its leg: the pelvis drops by the deepest of them.
    rig.rig.pelvis_offset = ik::pelvis_offset(&offsets, rig.rig.pelvis_max_drop);
    for (chain, target) in targets {
        rig.rig.targets.insert(chain, target);
    }
    balls
}

/// Foot locking for one foot: the target its leg reaches this step.
///
/// A pinned foot stays where it planted (in world space, so the character turning or moving
/// over it does not carry it along) until the animation lifts it, it is switched off, or the
/// animation has gone further from it than `max_distance`; then it blends back to `placed`, the
/// target foot placement alone gives it, over `release_time`. A free foot plants when its
/// smoothed planted weight is at least `weight` and its animated ankle moves over the ground
/// no faster than `speed`, where the ground speed counts the entity's travel but not its turn.
fn lock_foot(
    state: &mut FootState,
    lock: &ackee_anim::FootLockDesc,
    placed: Vec3,
    placed_rotation: Quat,
    ankle: Vec3,
    planted: f32,
    motion: &Motion,
) -> IkTarget {
    let matrix = motion.matrix;
    let to_model = matrix.inverse();
    let turn = matrix.to_scale_rotation_translation().1;
    let into_model = |rotation: Quat| (turn.inverse() * rotation).normalize();
    if let Some(pin) = state.pin {
        let here = matrix.transform_point3(placed);
        let strayed = Vec3::new(here.x - pin.position.x, 0.0, here.z - pin.position.z).length();
        if lock.enabled && planted >= lock.weight && strayed <= lock.max_distance {
            return IkTarget {
                position: to_model.transform_point3(pin.position),
                rotation: Some(into_model(pin.rotation)),
                weight: 1.0,
            };
        }
        state.pin = None;
        state.release = Some(Release {
            from: pin,
            elapsed: 0.0,
        });
    }
    if let Some(release) = &mut state.release {
        release.elapsed += motion.step;
        let t = if lock.release_time > 0.0 {
            (release.elapsed / lock.release_time).clamp(0.0, 1.0)
        } else {
            1.0
        };
        if t < 1.0 {
            let s = t * t * (3.0 - 2.0 * t);
            let from = to_model.transform_point3(release.from.position);
            return IkTarget {
                position: from.lerp(placed, s),
                rotation: Some(into_model(release.from.rotation).slerp(placed_rotation, s)),
                weight: 1.0 + (state.weight - 1.0) * s,
            };
        }
        state.release = None;
    }
    let speed = match (state.last_ankle, motion.moved) {
        (Some(last), Some(moved)) if motion.step > 0.0 => {
            (matrix.transform_vector3(ankle - last) + moved).length() / motion.step
        }
        _ => f32::INFINITY,
    };
    if lock.enabled && state.weight >= lock.weight && speed <= lock.speed {
        state.pin = Some(Pin {
            position: matrix.transform_point3(placed),
            rotation: (turn * placed_rotation).normalize(),
        });
        return IkTarget {
            position: placed,
            rotation: Some(placed_rotation),
            weight: 1.0,
        };
    }
    IkTarget {
        position: placed,
        rotation: Some(placed_rotation),
        weight: state.weight,
    }
}

/// The ground under the ball of each foot that rolls, in model space: one ray each, straight
/// down from a step's height above where the ball is about to be, as the ankle's ray is cast.
fn ground_under_balls(
    world: &World,
    entity: Entity,
    balls: &[Option<Vec3>],
    matrix: Mat4,
) -> Vec<Option<ToeGround>> {
    let Some(rig) = world.get::<CharacterRig>(entity) else {
        return Vec::new();
    };
    let Some(physics) = world.resource::<Physics>() else {
        return Vec::new();
    };
    let to_model = matrix.inverse();
    rig.rig
        .feet
        .iter()
        .enumerate()
        .map(|(index, foot)| {
            let ball = balls.get(index).copied().flatten()?;
            let weight = rig.foot_states.get(index)?.weight;
            let origin = matrix.transform_point3(ball + Vec3::new(0.0, foot.max_step, 0.0));
            let reach = foot.max_step * 2.0 + foot.ball_height;
            let hit = physics.raycast_layers(
                origin,
                Vec3::NEG_Y,
                reach,
                Some(entity),
                rig.feet.layers,
            )?;
            Some(ToeGround {
                point: to_model.transform_point3(hit.point),
                normal: to_model.transform_vector3(hit.normal).normalize_or_zero(),
                weight,
            })
        })
        .collect()
}

/// The share of the way to the target a filter of this time constant covers in one step.
fn smoothing_alpha(time_constant: f32, step: f32) -> f32 {
    if time_constant <= 0.0 {
        return 1.0;
    }
    (step / time_constant).clamp(0.0, 1.0)
}

/// One step of a critically damped spring, which is the filter that reaches a moving target
/// without overshooting it. Stepped by the fixed step alone, so a replay repeats.
fn critically_damped(
    value: &mut f32,
    velocity: &mut f32,
    target: f32,
    time_constant: f32,
    step: f32,
) {
    if time_constant <= 0.0 || step <= 0.0 {
        *value = target;
        *velocity = 0.0;
        return;
    }
    let omega = 2.0 / time_constant;
    let x = omega * step;
    // The standard stable approximation of exp(-x) for a spring integrated this way.
    let decay = 1.0 / (1.0 + x + 0.48 * x * x + 0.235 * x * x * x);
    let change = *value - target;
    let temp = (*velocity + omega * change) * step;
    *velocity = (*velocity - omega * temp) * decay;
    *value = target + (change + temp) * decay;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_foot_filter_settles_on_its_target_without_passing_it() {
        let (mut value, mut velocity) = (0.0f32, 0.0f32);
        let mut highest = 0.0f32;
        for _ in 0..120 {
            critically_damped(&mut value, &mut velocity, -0.1, FOOT_SMOOTHING, 1.0 / 60.0);
            highest = highest.max(-value);
        }
        assert!((value + 0.1).abs() < 1e-3, "settled at {value}");
        assert!(highest <= 0.1 + 1e-3, "overshot to {highest}");
    }

    #[test]
    fn a_step_of_zero_leaves_the_filter_where_it_is() {
        let (mut value, mut velocity) = (0.25f32, 1.0f32);
        critically_damped(&mut value, &mut velocity, 0.0, FOOT_SMOOTHING, 0.0);
        assert_eq!((value, velocity), (0.0, 0.0));
    }
}
