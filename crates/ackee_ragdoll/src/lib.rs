//! Ragdolls: physics bodies for a skinned character's bones.
//!
//! A [`Ragdoll`] component sits next to an `Animator`. Its bodies live inside the physics
//! world (they are not entities) and are built from a [`RagdollAsset`] the first time the
//! ragdoll is driven. Every fixed step, before physics, [`drive_ragdolls`] moves or motors the
//! bodies from the animation's pose by the ragdoll's [`RagdollMode`]; after physics,
//! [`read_back_ragdolls`] writes the bodies' poses back into the animator as per-joint
//! overrides, blended by [`Ragdoll::blend`]. The skinning palette built afterwards shows the
//! result.
//!
//! - **Kinematic:** the bodies follow the animation as kinematic targets, so they carry the
//!   right velocity for a later hand-off (and push dynamic things around).
//! - **Dynamic:** a full ragdoll for deaths and knockdowns, starting from those velocities.
//! - **Powered:** an active ragdoll: PD motors on every joint track the animation's local
//!   bone rotations, scaled by [`Ragdoll::strength`], with an optional balance spring on the
//!   root ([`Ragdoll::balance`]).
//! - **Partial:** powered or dynamic only from a bone down (an upper-body hit reaction while
//!   the legs keep animating).
//!
//! [`Ragdoll::get_up`] brings a fallen ragdoll back to animation: it picks the face-up or
//! face-down clip from the root bone, moves the entity under it, and blends the pose from the
//! ragdoll to the clip.

pub mod asset;
pub mod generate;

use std::sync::Arc;

use ackee_asset::animation::{JointMask, JointPose, Skeleton};
use ackee_core::math::{EulerRot, Mat4, Quat, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{BoneBodyDesc, BoneId, BoneJointDesc, BoneJointId, Physics};
use ackee_render::animation::Animator;
use ackee_scene::Transform;
use ackee_scene::hierarchy::{set_world_transform, world_transform};

pub use asset::{RagdollAsset, RagdollBoneDesc, RagdollJointDesc, RagdollShape};
pub use generate::{GenerateOptions, HumanoidBone, Side, generate};

/// How a ragdoll relates to its animation.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum RagdollMode {
    /// Bodies follow the animation.
    #[default]
    Kinematic,
    /// Bodies fall freely; the animation follows them.
    Dynamic,
    /// Bodies are motored toward the animation.
    Powered,
    /// Dynamic (with `strength` 0) or powered from `root_bone` down; kinematic above.
    Partial { root_bone: String },
}

/// The PD gains a bone's motor uses at drive 1 and strength 1: an angular frequency of 20
/// rad/s, critically damped, scaled by the bone's inertia. Higher gains make the explicit
/// torques unstable at 60 steps a second.
const MOTOR_STIFFNESS: f32 = 400.0;
const MOTOR_DAMPING: f32 = 40.0;

#[derive(Debug, Clone)]
struct Bone {
    /// The skeleton joint.
    joint: usize,
    /// The parent bone (an index into `bones`), or none for the root.
    parent: Option<usize>,
    id: BoneId,
    joint_id: Option<BoneJointId>,
    drive: f32,
    /// The bone's world pose after the last physics step.
    position: Vec3,
    rotation: Quat,
    /// Kinematic last time it was driven.
    kinematic: bool,
}

#[derive(Debug, Clone)]
struct GetUp {
    started: bool,
    remaining: f32,
}

/// A character whose bones have physics bodies. See the crate docs.
#[derive(Debug, Clone)]
pub struct Ragdoll {
    pub asset: Arc<RagdollAsset>,
    /// Scales every motor in powered and partial modes (0 is a plain ragdoll, 1 is full).
    pub strength: f32,
    /// A spring turning the root bone toward its animated orientation in powered mode
    /// (0 is none, 1 is as strong as a motor).
    pub balance: f32,
    /// Joints the ragdoll may override, or all of them.
    pub bone_mask: Option<JointMask>,
    /// The clips [`Ragdoll::get_up`] plays, by how the character lies.
    pub get_up_face_down_clip: String,
    pub get_up_face_up_clip: String,
    mode: RagdollMode,
    /// How much of the visible pose comes from the bodies (0 animation, 1 ragdoll).
    blend: f32,
    blend_target: f32,
    /// Blend change per second while blending.
    blend_rate: f32,
    get_up: Option<GetUp>,
    last_get_up_face_up: Option<bool>,
    bones: Vec<Bone>,
    built: bool,
    pending_impulses: Vec<(usize, Vec3, Vec3)>,
    /// Per bone: at or below the partial root (all when not partial).
    active: Vec<bool>,
}

impl Component for Ragdoll {}

impl Ragdoll {
    pub fn new(asset: Arc<RagdollAsset>) -> Self {
        Self {
            asset,
            strength: 1.0,
            balance: 0.0,
            bone_mask: None,
            get_up_face_down_clip: "GetUpFront".into(),
            get_up_face_up_clip: "GetUpBack".into(),
            mode: RagdollMode::Kinematic,
            blend: 0.0,
            blend_target: 0.0,
            blend_rate: 0.0,
            get_up: None,
            last_get_up_face_up: None,
            bones: Vec::new(),
            built: false,
            pending_impulses: Vec::new(),
            active: Vec::new(),
        }
    }

    pub fn mode(&self) -> &RagdollMode {
        &self.mode
    }

    /// Switches mode, blending the visible pose over `blend_seconds` (0 switches at once).
    pub fn set_mode(&mut self, mode: RagdollMode, blend_seconds: f32) {
        self.get_up = None;
        self.blend_target = match mode {
            RagdollMode::Kinematic => 0.0,
            _ => 1.0,
        };
        self.blend_rate = if blend_seconds > 0.0 {
            1.0 / blend_seconds
        } else {
            f32::INFINITY
        };
        if self.blend_rate.is_infinite() {
            self.blend = self.blend_target;
        }
        self.mode = mode;
    }

    /// How much of the visible pose comes from the bodies right now.
    pub fn blend(&self) -> f32 {
        self.blend
    }

    /// Whether the bodies exist yet (after the first fixed step with a physics world).
    pub fn is_built(&self) -> bool {
        self.built
    }

    /// Brings a fallen ragdoll back to animation over `seconds`: at the next read-back the
    /// animator plays [`Ragdoll::get_up_face_down_clip`] or [`Ragdoll::get_up_face_up_clip`]
    /// by which way the root bone faces, the entity moves under the root bone (on the ground,
    /// facing where the head points), and from there the pose blends from the bodies to the
    /// clip. The bodies follow the blended pose meanwhile and stay kinematic afterwards.
    pub fn get_up(&mut self, seconds: f32) {
        self.mode = RagdollMode::Kinematic;
        self.blend_target = 0.0;
        self.blend_rate = if seconds > 0.0 {
            1.0 / seconds
        } else {
            f32::INFINITY
        };
        self.get_up = Some(GetUp {
            started: false,
            remaining: seconds.max(0.0),
        });
    }

    /// Whether a get-up is in progress.
    pub fn is_getting_up(&self) -> bool {
        self.get_up.is_some()
    }

    /// Whether the last get-up found the character on its back (face up).
    pub fn last_get_up_face_up(&self) -> Option<bool> {
        self.last_get_up_face_up
    }

    /// The bones' names in body order (the order of the asset).
    pub fn bone_names(&self) -> impl Iterator<Item = &str> {
        self.asset.bones.iter().map(|b| b.bone.as_str())
    }

    /// The index of a bone by name (the bone numbers physics hits report).
    pub fn bone_index(&self, name: &str) -> Option<usize> {
        self.asset.bones.iter().position(|b| b.bone == name)
    }

    /// The skeleton joint a bone is on.
    pub fn bone_joint(&self, bone: usize) -> Option<usize> {
        self.bones.get(bone).map(|b| b.joint)
    }

    /// A bone body's world pose after the last physics step.
    pub fn bone_transform(&self, bone: usize) -> Option<(Vec3, Quat)> {
        self.bones.get(bone).map(|b| (b.position, b.rotation))
    }

    /// The physics body of a bone.
    pub fn bone_id(&self, bone: usize) -> Option<BoneId> {
        self.bones.get(bone).map(|b| b.id)
    }

    /// The joint from a bone to its parent bone.
    pub fn bone_joint_id(&self, bone: usize) -> Option<BoneJointId> {
        self.bones.get(bone).and_then(|b| b.joint_id)
    }

    /// Applies an impulse (N·s) at a world point to a bone at the next fixed step (a shot, a
    /// punch). Pairs with `RayHit::bone`.
    pub fn apply_impulse(&mut self, bone: usize, impulse: Vec3, point: Vec3) {
        self.pending_impulses.push((bone, impulse, point));
    }

    fn advance_blend(&mut self, step: f32) {
        if self.blend != self.blend_target {
            let delta = self.blend_rate * step;
            self.blend = if self.blend < self.blend_target {
                (self.blend + delta).min(self.blend_target)
            } else {
                (self.blend - delta).max(self.blend_target)
            };
        }
    }

    /// Whether a bone is simulated (dynamic or powered) in the current mode.
    fn is_dynamic(&self, bone: usize) -> bool {
        match self.mode {
            RagdollMode::Kinematic => false,
            RagdollMode::Dynamic | RagdollMode::Powered => true,
            RagdollMode::Partial { .. } => self.active.get(bone).copied().unwrap_or(false),
        }
    }

    /// Whether simulated bones are motored.
    fn is_powered(&self) -> bool {
        match self.mode {
            RagdollMode::Powered => true,
            RagdollMode::Partial { .. } => self.strength > 0.0,
            _ => false,
        }
    }

    /// Creates the bodies and joints at the animator's current pose.
    fn build(
        &mut self,
        physics: &mut Physics,
        entity: Entity,
        skeleton: &Skeleton,
        pose_globals: &[Mat4],
        entity_world: Mat4,
    ) -> Result<(), String> {
        self.asset.validate(skeleton)?;
        physics.remove_bones(entity);
        let asset = self.asset.clone();
        let total_share: f32 = asset.bones.iter().map(|b| b.mass_share).sum();
        let rest_globals = skeleton.global_poses(&skeleton.rest_pose());
        // Parents first, so joints can refer to the parent's body.
        let depth = skeleton.depth_order();
        let mut order: Vec<(usize, usize)> = asset
            .bones
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                let joint = skeleton.joint_index(&b.bone)?;
                Some((depth.iter().position(|j| *j == joint)?, i))
            })
            .collect();
        order.sort_unstable();

        // Bones keep the asset's order (the bone numbers physics hits report), built parents
        // first.
        let mut bones: Vec<Option<Bone>> = vec![None; asset.bones.len()];
        let mut ids: Vec<Option<BoneId>> = vec![None; asset.bones.len()];
        for (_, asset_index) in order {
            let desc = &asset.bones[asset_index];
            let joint = skeleton
                .joint_index(&desc.bone)
                .ok_or_else(|| format!("no joint `{}`", desc.bone))?;
            let (position, rotation) = world_pose(entity_world, pose_globals[joint]);
            let shape_rotation = Quat::from_euler(
                EulerRot::XYZ,
                desc.rotation[0].to_radians(),
                desc.rotation[1].to_radians(),
                desc.rotation[2].to_radians(),
            );
            let id = physics
                .add_bone(
                    entity,
                    asset_index as u16,
                    &BoneBodyDesc {
                        position,
                        rotation,
                        shape: desc.shape.to_shape_desc(),
                        shape_position: Vec3::from(desc.offset),
                        shape_rotation,
                        mass: asset.total_mass * desc.mass_share / total_share.max(1e-6),
                        kinematic: true,
                        ..Default::default()
                    },
                )
                .ok_or_else(|| format!("bone `{}` has a shape physics can't use", desc.bone))?;
            let parent = asset
                .parent_bone(skeleton, joint)
                .and_then(|parent_asset| Some((ids[parent_asset]?, parent_asset)));
            let joint_id = parent.and_then(|(parent_id, parent_index)| {
                // The joint sits at the child's origin. Its X axis runs along the bone
                // (toward the shape's center), in the rest pose's relation between the two
                // bones, so every limit is measured from the rest pose.
                let parent_joint = bones[parent_index].as_ref()?.joint;
                let along = Vec3::from(desc.offset).try_normalize().unwrap_or(Vec3::Y);
                let frame = Quat::from_rotation_arc(Vec3::X, along);
                let (_, relative_rotation, relative_position) =
                    (rest_globals[parent_joint].inverse() * rest_globals[joint])
                        .to_scale_rotation_translation();
                let limits = desc.joint.unwrap_or(RagdollJointDesc {
                    swing1: 0.0,
                    swing2: 0.0,
                    twist: [0.0, 0.0],
                });
                physics.add_bone_joint(
                    entity,
                    &BoneJointDesc {
                        parent: parent_id,
                        child: id,
                        parent_frame_position: relative_position,
                        parent_frame_rotation: (relative_rotation.normalize() * frame).normalize(),
                        child_frame_position: Vec3::ZERO,
                        child_frame_rotation: frame,
                        swing1: Some(limits.swing1.to_radians()),
                        swing2: Some(limits.swing2.to_radians()),
                        twist: Some([limits.twist[0].to_radians(), limits.twist[1].to_radians()]),
                    },
                )
            });
            ids[asset_index] = Some(id);
            bones[asset_index] = Some(Bone {
                joint,
                parent: parent.map(|(_, index)| index),
                id,
                joint_id,
                drive: desc.drive,
                position,
                rotation,
                kinematic: true,
            });
        }
        self.bones = bones
            .into_iter()
            .map(|bone| bone.expect("every asset bone was built"))
            .collect();
        self.active = vec![true; self.bones.len()];
        self.built = true;
        Ok(())
    }

    fn update_active(&mut self, skeleton: &Skeleton) {
        let root = match &self.mode {
            RagdollMode::Partial { root_bone } => skeleton.joint_index(root_bone),
            _ => None,
        };
        self.active = self
            .bones
            .iter()
            .map(|bone| root.is_none_or(|root| skeleton.is_below(bone.joint, root)))
            .collect();
    }
}

/// The entity's world matrix, with its scale.
fn entity_matrix(transform: &Transform) -> Mat4 {
    Mat4::from_scale_rotation_translation(
        transform.scale,
        transform.rotation,
        transform.translation,
    )
}

/// The world pose of a joint from the entity's matrix and the joint's model-space transform.
fn world_pose(entity_world: Mat4, global: Mat4) -> (Vec3, Quat) {
    let (_, rotation, position) = (entity_world * global).to_scale_rotation_translation();
    (position, rotation.normalize())
}

/// The rotation taking `from` to `to`, as an axis times an angle in `[0, π]`.
fn rotation_vector(from: Quat, to: Quat) -> Vec3 {
    let delta = (to * from.inverse()).normalize();
    let delta = if delta.w < 0.0 { -delta } else { delta };
    let (axis, angle) = delta.to_axis_angle();
    if angle.abs() < 1e-6 || !axis.is_finite() {
        Vec3::ZERO
    } else {
        axis * angle
    }
}

/// Builds new ragdolls, then moves or motors every ragdoll's bodies from its animator's
/// current pose. Run once per fixed step, after animation sampling and before physics.
pub fn drive_ragdolls(world: &mut World) {
    if world.resource::<Physics>().is_none() {
        return;
    }
    world.resource_scope::<Physics, _>(|world, physics| {
        // Bones whose ragdoll is gone.
        for entity in physics.bone_entities() {
            if !world.is_alive(entity) || !world.has::<Ragdoll>(entity) {
                physics.remove_bones(entity);
            }
        }
        let transforms: Vec<(Entity, Transform)> = world
            .query_ref::<(Entity, &Ragdoll)>()
            .filter_map(|(entity, _)| Some((entity, world_transform(world, entity)?)))
            .collect();
        for (entity, ragdoll, animator) in world.query::<(Entity, &mut Ragdoll, &mut Animator)>() {
            let Some((_, transform)) = transforms.iter().find(|(e, _)| *e == entity) else {
                continue;
            };
            drive_one(physics, entity, transform, ragdoll, animator);
        }
    });
}

fn drive_one(
    physics: &mut Physics,
    entity: Entity,
    transform: &Transform,
    ragdoll: &mut Ragdoll,
    animator: &mut Animator,
) {
    animator.fixed_step = true;
    let skeleton = animator.skeleton().clone();
    let entity_world = entity_matrix(transform);
    // The animation's pose (before overrides) is what kinematic bones follow and motors
    // track; while getting up, kinematic bones follow the visible (blended) pose instead.
    let animated = skeleton.global_poses(animator.pose());
    if !ragdoll.built
        && let Err(error) = ragdoll.build(physics, entity, &skeleton, &animated, entity_world)
    {
        tracing::warn!(?entity, "ragdoll not built: {error}");
        // Don't try again every step.
        ragdoll.built = true;
        return;
    }
    ragdoll.update_active(&skeleton);
    let visible = ragdoll
        .get_up
        .is_some()
        .then(|| skeleton.global_poses(&animator.final_pose()));

    // Body types by mode, keeping velocity across a switch.
    for i in 0..ragdoll.bones.len() {
        let dynamic = ragdoll.is_dynamic(i);
        let bone = &mut ragdoll.bones[i];
        if bone.kinematic == dynamic {
            physics.set_bone_kinematic(bone.id, !dynamic);
            bone.kinematic = !dynamic;
        }
    }

    // Kinematic bones follow the pose. Every bone's animated world pose feeds the motors.
    let mut targets: Vec<(Vec3, Quat)> = Vec::with_capacity(ragdoll.bones.len());
    for bone in &ragdoll.bones {
        let globals = visible.as_deref().unwrap_or(&animated);
        let target = world_pose(entity_world, globals[bone.joint]);
        if bone.kinematic {
            physics.set_bone_kinematic_target(bone.id, target.0, target.1);
        }
        targets.push(target);
    }

    // Motors: a PD torque on each simulated bone toward its animated rotation relative to its
    // parent bone, and a balance spring on the root. The torque acts on the bone alone (the
    // parent feels only the joint), like a puppet string: the reaction torque of a real
    // motor makes a branching chain of explicit torques unstable.
    if ragdoll.is_powered() && ragdoll.strength > 0.0 {
        for i in 0..ragdoll.bones.len() {
            let bone = &ragdoll.bones[i];
            if bone.kinematic {
                continue;
            }
            let Some((_, rotation)) = physics.bone_pose(bone.id) else {
                continue;
            };
            let (_, angular) = physics.bone_velocity(bone.id).unwrap_or_default();
            let inertia = physics
                .bone_inertia(bone.id)
                .unwrap_or(Vec3::splat(0.01))
                .max(Vec3::splat(1e-5));
            // The world rotation of the bone's principal inertia frame.
            let principal = (rotation
                * physics
                    .bone_inertia_frame(bone.id)
                    .unwrap_or(Quat::IDENTITY))
            .normalize();
            let (target_rotation, parent_angular, gain) = match bone.parent {
                Some(p) => {
                    let parent = &ragdoll.bones[p];
                    let parent_rotation = physics
                        .bone_pose(parent.id)
                        .map_or(targets[p].1, |(_, r)| r);
                    // The animated relative rotation, applied to the parent's real rotation.
                    let relative = targets[p].1.inverse() * targets[i].1;
                    let angular = physics
                        .bone_velocity(parent.id)
                        .map_or(Vec3::ZERO, |(_, w)| w);
                    (
                        (parent_rotation * relative).normalize(),
                        angular,
                        bone.drive,
                    )
                }
                None => {
                    if ragdoll.balance <= 0.0 {
                        continue;
                    }
                    (targets[i].1, Vec3::ZERO, ragdoll.balance)
                }
            };
            // A PD law per principal axis, so a long bone twists as readily as it swings.
            let error = principal.inverse() * rotation_vector(rotation, target_rotation);
            let relative_angular = principal.inverse() * (angular - parent_angular);
            let torque = principal
                * (inertia
                    * ragdoll.strength
                    * gain
                    * (MOTOR_STIFFNESS * error - MOTOR_DAMPING * relative_angular));
            if !torque.is_finite() {
                continue;
            }
            physics.add_bone_torque(bone.id, torque);
        }
    }

    for (bone, impulse, point) in std::mem::take(&mut ragdoll.pending_impulses) {
        if let Some(bone) = ragdoll.bones.get(bone) {
            physics.apply_bone_impulse(bone.id, impulse, point);
        }
    }
}

/// Reads every ragdoll's bodies back into its animator as pose overrides, and advances blends
/// and get-ups. Run once per fixed step of `step` seconds, after physics.
pub fn read_back_ragdolls(world: &mut World, step: f32) {
    if world.resource::<Physics>().is_none() {
        return;
    }
    let transforms: Vec<(Entity, Transform)> = world
        .query_ref::<(Entity, &Ragdoll)>()
        .filter_map(|(entity, _)| Some((entity, world_transform(world, entity)?)))
        .collect();
    let moved = world.resource_scope::<Physics, _>(|world, physics| {
        let mut moved = Vec::new();
        for (entity, ragdoll, animator) in world.query::<(Entity, &mut Ragdoll, &mut Animator)>() {
            let Some((_, transform)) = transforms.iter().find(|(e, _)| *e == entity) else {
                continue;
            };
            if let Some(target) = read_back_one(physics, transform, ragdoll, animator, step) {
                moved.push((entity, target));
            }
        }
        moved
    });
    for (entity, target) in moved {
        set_world_transform(world, entity, target);
    }
}

/// Returns a new world transform for the entity when a get-up moves it.
fn read_back_one(
    physics: &mut Physics,
    transform: &Transform,
    ragdoll: &mut Ragdoll,
    animator: &mut Animator,
    step: f32,
) -> Option<Transform> {
    if !ragdoll.built || ragdoll.bones.is_empty() {
        return None;
    }
    for bone in &mut ragdoll.bones {
        if let Some((position, rotation)) = physics.bone_pose(bone.id) {
            bone.position = position;
            bone.rotation = rotation;
        }
    }
    let skeleton = animator.skeleton().clone();
    let mut transform = *transform;
    let mut moved = None;

    // A get-up that hasn't started: turn and move the entity under the root bone and start
    // the clip. From here the blend runs down to the animation.
    if let Some(get_up) = &mut ragdoll.get_up
        && !get_up.started
    {
        get_up.started = true;
        let root = &ragdoll.bones[0];
        let rest_globals = skeleton.global_poses(&skeleton.rest_pose());
        let (_, rest_rotation, _) = rest_globals[root.joint].to_scale_rotation_translation();
        // The character's front (-Z) and up (+Y) as the root bone carries them now.
        let front = root.rotation * (rest_rotation.inverse() * Vec3::NEG_Z);
        let head = root.rotation * (rest_rotation.inverse() * Vec3::Y);
        let face_up = front.y > 0.0;
        let facing = Vec3::new(head.x, 0.0, head.z)
            .try_normalize()
            .unwrap_or(transform.rotation * Vec3::NEG_Z);
        // The lowest point of any bone's shape is the ground. The entity's origin goes as
        // far above it as it stands above the rest pose's lowest point, so models with their
        // origin at the feet stand on the ground and models centered on their hips stand
        // over it.
        let lowest = |position: Vec3, rotation: Quat, desc: &RagdollBoneDesc| {
            let shape_rotation = rotation
                * Quat::from_euler(
                    EulerRot::XYZ,
                    desc.rotation[0].to_radians(),
                    desc.rotation[1].to_radians(),
                    desc.rotation[2].to_radians(),
                );
            desc.shape.bottom(
                position + rotation * Vec3::from(desc.offset),
                shape_rotation,
            )
        };
        let ground = ragdoll
            .bones
            .iter()
            .zip(&ragdoll.asset.bones)
            .map(|(bone, desc)| lowest(bone.position, bone.rotation, desc))
            .fold(f32::INFINITY, f32::min);
        let rest_lowest = ragdoll
            .asset
            .bones
            .iter()
            .filter_map(|desc| {
                let (_, rotation, position) =
                    rest_globals[skeleton.joint_index(&desc.bone)?].to_scale_rotation_translation();
                Some(lowest(position, rotation, desc) * transform.scale.y)
            })
            .fold(f32::INFINITY, f32::min);
        transform.translation = Vec3::new(
            root.position.x,
            if ground.is_finite() && rest_lowest.is_finite() {
                ground - rest_lowest
            } else {
                transform.translation.y
            },
            root.position.z,
        );
        transform.rotation = Quat::from_rotation_arc(Vec3::NEG_Z, facing);
        moved = Some(transform);
        ragdoll.last_get_up_face_up = Some(face_up);
        let clip = if face_up {
            ragdoll.get_up_face_up_clip.clone()
        } else {
            ragdoll.get_up_face_down_clip.clone()
        };
        if !animator.play(&clip, 0.0, false) {
            tracing::warn!(%clip, "no get-up clip; the ragdoll blends to the current clip");
        }
        animator.sample();
    }

    ragdoll.advance_blend(step);
    if let Some(get_up) = &mut ragdoll.get_up {
        get_up.remaining = (get_up.remaining - step).max(0.0);
        if get_up.remaining <= 0.0 {
            ragdoll.get_up = None;
            ragdoll.blend = 0.0;
        }
    }

    // Overrides: each bone's pose relative to its skeleton parent's final pose, top down.
    let inverse_entity = entity_matrix(&transform).inverse();
    let pose: Vec<JointPose> = animator.pose().to_vec();
    let mut globals: Vec<Mat4> = vec![Mat4::IDENTITY; skeleton.joints.len()];
    let bone_of_joint: Vec<Option<usize>> = (0..skeleton.joints.len())
        .map(|joint| ragdoll.bones.iter().position(|b| b.joint == joint))
        .collect();
    let blend = ragdoll.blend;
    for joint in skeleton.depth_order() {
        let parent_global = skeleton.joints[joint]
            .parent
            .map_or(skeleton.root, |p| globals[p]);
        let animated_local = pose.get(joint).copied().unwrap_or_default();
        let mask = ragdoll.bone_mask.as_ref().map_or(1.0, |m| m.weight(joint));
        let weight = blend * mask;
        let local = match bone_of_joint[joint] {
            Some(b) if weight > 0.0 => {
                let bone = &ragdoll.bones[b];
                let model =
                    inverse_entity * Mat4::from_rotation_translation(bone.rotation, bone.position);
                let (_, rotation, translation) =
                    (parent_global.inverse() * model).to_scale_rotation_translation();
                let physical = JointPose {
                    translation,
                    rotation: rotation.normalize(),
                    scale: animated_local.scale,
                };
                animator.override_joint(joint, physical, weight);
                animated_local.lerp(&physical, weight)
            }
            Some(_) => {
                animator.clear_override(joint);
                animated_local
            }
            None => animated_local,
        };
        globals[joint] = parent_global * local.matrix();
    }
    moved
}
