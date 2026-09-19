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
use ackee_anim::{IkTarget, Rig, RigAsset, ik};
use ackee_asset::animation::{JointPose, Skeleton};
use ackee_core::FixedTime;
use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{LayerMask, Physics};
use ackee_render::animation::Animator;
use ackee_scene::{GlobalTransform, Transform};

/// How fast a foot's ground offset catches up, as the time constant of a critically damped
/// filter in seconds. A tenth of a second is quick enough to follow a step onto a kerb and
/// slow enough that a ray that flickers between two surfaces does not.
const FOOT_SMOOTHING: f32 = 0.1;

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
}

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
        }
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
        Ok(Some(Self::new(Rig::new(asset, skeleton)?)))
    }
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

// ----- The system ------------------------------------------------------------------------

/// The world matrix of an entity, from its global transform where the hierarchy has worked one
/// out and from its own transform otherwise (the transforms are propagated in `PostUpdate`, so
/// the first fixed step of a scene has only the local one).
fn world_matrix(world: &World, entity: Entity) -> Mat4 {
    // An entity with no parent is where its own transform says, whether or not the hierarchy
    // has run yet; only a child needs the propagated one, and on the first fixed step of a
    // scene there is not one to have.
    let parented = world.get::<ackee_scene::Parent>(entity).is_some();
    let transform = parented
        .then(|| world.get::<GlobalTransform>(entity).map(|global| global.0))
        .flatten()
        .or_else(|| world.get::<Transform>(entity).copied());
    transform
        .map(|t| Mat4::from_scale_rotation_translation(t.scale, t.rotation, t.translation))
        .unwrap_or(Mat4::IDENTITY)
}

/// What one entity's rig needs from the world before it can be solved.
struct RigInput {
    entity: Entity,
    world: Mat4,
    pose: Vec<JointPose>,
    /// Ground under each foot, in model space: the point, the normal and how planted the foot
    /// is; `None` where no ground was found within the foot's reach.
    ground: Vec<Option<(f32, Vec3, f32)>>,
    /// Resolved socket targets, in model space.
    sockets: BTreeMap<String, (Vec3, f32)>,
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
        let ground = ground_under_feet(world, entity, &skeleton, &pose, matrix);
        let sockets = socket_points(world, entity);
        inputs.push(RigInput {
            entity,
            world: matrix,
            pose,
            ground,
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
        apply_world_targets(rig, input.world, &input.sockets);
        apply_foot_placement(rig, &skeleton, &input.pose, &input.ground, step);
        if !rig.rig.is_active() {
            continue;
        }
        rig.rig.apply(&skeleton, &mut input.pose, input.world, step);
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
fn socket_points(world: &World, entity: Entity) -> BTreeMap<String, (Vec3, f32)> {
    let Some(rig) = world.get::<CharacterRig>(entity) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (chain, (other, socket, weight)) in &rig.socket_targets {
        let Some(animator) = world.get::<Animator>(*other) else {
            continue;
        };
        let skeleton = animator.skeleton();
        let joint = match skeleton.joint_index(socket) {
            Some(joint) => joint,
            // A socket the character names rather than a joint of the skeleton.
            None => {
                let named = world
                    .get::<crate::characters::Character>(*other)
                    .and_then(|c| c.asset.sockets.iter().find(|s| &s.name == socket))
                    .and_then(|s| skeleton.joint_index(&s.joint));
                match named {
                    Some(joint) => joint,
                    None => continue,
                }
            }
        };
        let globals = skeleton.global_poses(&animator.final_pose());
        let Some(matrix) = globals.get(joint) else {
            continue;
        };
        let point = world_matrix(world, *other)
            .mul_mat4(matrix)
            .transform_point3(Vec3::ZERO);
        out.insert(chain.clone(), (point, *weight));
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
        .map(|foot| {
            let ankle = model.positions.get(foot.ankle).copied()?;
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

/// Turns the ground each foot found into a smoothed target for its leg, a tilt for the ankle
/// and a drop for the pelvis.
fn apply_foot_placement(
    rig: &mut CharacterRig,
    skeleton: &Skeleton,
    pose: &[JointPose],
    ground: &[Option<(f32, Vec3, f32)>],
    step: f32,
) {
    if !rig.feet.enabled || rig.rig.feet.is_empty() {
        rig.rig.pelvis_offset = 0.0;
        return;
    }
    rig.foot_states
        .resize(rig.rig.feet.len(), FootState::default());
    let model = ModelPose::new(skeleton, pose);
    let mut offsets: Vec<f32> = Vec::with_capacity(rig.rig.feet.len());
    let mut targets: Vec<(String, IkTarget)> = Vec::new();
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
        let Some(ankle) = model.positions.get(foot.ankle).copied() else {
            continue;
        };
        let rotation = model
            .rotations
            .get(foot.ankle)
            .map(|animated| ik::align_to_ground(*animated, state.normal, foot.max_slope));
        targets.push((
            foot.limb.clone(),
            IkTarget {
                position: ankle + Vec3::new(0.0, state.offset, 0.0),
                rotation,
                weight: state.weight,
            },
        ));
    }
    // A foot that cannot reach its ground pulls the whole character down rather than
    // straightening its leg: the pelvis drops by the deepest of them.
    rig.rig.pelvis_offset = ik::pelvis_offset(&offsets, rig.rig.pelvis_max_drop);
    for (chain, target) in targets {
        rig.rig.targets.insert(chain, target);
    }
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
