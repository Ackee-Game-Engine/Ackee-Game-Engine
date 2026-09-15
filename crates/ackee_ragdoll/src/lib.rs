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
//!
//! In a networked game a ragdoll is [`RagdollNetwork::Cosmetic`] (clients repeat the server's
//! [`RagdollCommand`]s and pull their root bone toward the server's) or
//! [`RagdollNetwork::Replicated`] (clients show the server's [`NetworkPose`] as a kinematic
//! puppet). The engine's networking sends both; this crate records, captures and applies
//! them.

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

/// How a ragdoll plays in a networked game. See the book's ragdoll chapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RagdollNetwork {
    /// Clients simulate their own ragdoll from the server's commands (mode changes, impulses,
    /// get-ups), and its root bone is pulled toward the server's. Cheap; limbs may differ.
    #[default]
    Cosmetic,
    /// Clients show the server's pose, captured [`NETWORK_POSE_RATE`] times a second and
    /// interpolated, with kinematic bodies: for ragdolls gameplay depends on.
    Replicated,
}

/// Something done to a ragdoll that a cosmetic copy on a client repeats.
#[derive(Debug, Clone, PartialEq)]
pub enum RagdollCommand {
    SetMode {
        mode: RagdollMode,
        blend_seconds: f32,
    },
    Impulse {
        bone: usize,
        impulse: Vec3,
        point: Vec3,
    },
    GetUp {
        seconds: f32,
    },
}

/// A ragdoll's pose on the wire: its root bone's world position and every bone's world
/// rotation, in bone order. Clients rebuild the other positions from the rest pose's bone
/// lengths, which the joints hold.
#[derive(Debug, Clone, PartialEq)]
pub struct NetworkPose {
    pub root: Vec3,
    pub rotations: Vec<Quat>,
}

/// Captures a second of a replicated ragdoll's pose.
pub const NETWORK_POSE_RATE: u32 = 10;
/// Commands kept until the engine takes them (older ones are dropped).
const MAX_COMMANDS: usize = 32;
/// How fast a cosmetic root bone is pulled toward the server's (per second of error), the
/// fastest it is pulled, and the share of the missing velocity added each step.
const ROOT_FOLLOW_RATE: f32 = 2.0;
const ROOT_FOLLOW_MAX_SPEED: f32 = 4.0;
const ROOT_FOLLOW_GAIN: f32 = 0.2;
/// Errors below this are left alone.
const ROOT_FOLLOW_DEAD_ZONE: f32 = 0.05;

#[derive(Debug, Clone)]
struct Puppet {
    from: NetworkPose,
    to: NetworkPose,
    /// From 0 (showing `from`) to 1 (showing `to`), over one capture interval.
    progress: f32,
}

impl Puppet {
    fn current(&self) -> NetworkPose {
        let t = self.progress.clamp(0.0, 1.0);
        NetworkPose {
            root: self.from.root.lerp(self.to.root, t),
            rotations: self
                .from
                .rotations
                .iter()
                .zip(&self.to.rotations)
                .map(|(a, b)| a.slerp(*b, t).normalize())
                .collect(),
        }
    }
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
    /// The bone's origin in its parent bone's frame in the rest pose (zero for the root).
    rest_offset: Vec3,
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
    /// How the ragdoll plays in a networked game.
    pub network: RagdollNetwork,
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
    /// What was done to the ragdoll since the engine last took the commands.
    commands: Vec<RagdollCommand>,
    /// The pose last captured for the network.
    captured: Option<NetworkPose>,
    /// A cosmetic copy's pull toward the server's root bone.
    root_target: Option<Vec3>,
    /// A replicated copy's pose from the server.
    puppet: Option<Puppet>,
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
            network: RagdollNetwork::Cosmetic,
            commands: Vec::new(),
            captured: None,
            root_target: None,
            puppet: None,
        }
    }

    fn record(&mut self, command: RagdollCommand) {
        if self.commands.len() >= MAX_COMMANDS {
            self.commands.remove(0);
        }
        self.commands.push(command);
    }

    /// Everything done to the ragdoll (mode changes, impulses, get-ups) since the last call.
    pub fn take_commands(&mut self) -> Vec<RagdollCommand> {
        std::mem::take(&mut self.commands)
    }

    /// Repeats a command the server recorded.
    pub fn apply_command(&mut self, command: RagdollCommand) {
        match command {
            RagdollCommand::SetMode {
                mode,
                blend_seconds,
            } => self.set_mode(mode, blend_seconds),
            RagdollCommand::Impulse {
                bone,
                impulse,
                point,
            } => self.apply_impulse(bone, impulse, point),
            RagdollCommand::GetUp { seconds } => self.get_up(seconds),
        }
    }

    /// The bodies' pose right now: the root bone's position and every bone's rotation, once
    /// the bodies exist.
    pub fn network_pose(&self) -> Option<NetworkPose> {
        let root = self.bones.first()?;
        Some(NetworkPose {
            root: root.position,
            rotations: self.bones.iter().map(|b| b.rotation).collect(),
        })
    }

    /// Captures the pose for the network, or clears it while the ragdoll is kinematic (the
    /// animation says where it is then).
    pub fn capture_network_pose(&mut self) {
        self.captured = if self.mode == RagdollMode::Kinematic && self.get_up.is_none() {
            None
        } else {
            self.network_pose()
        };
    }

    /// The pose last captured by [`Ragdoll::capture_network_pose`].
    pub fn captured_network_pose(&self) -> Option<&NetworkPose> {
        self.captured.as_ref()
    }

    /// A cosmetic copy: the server's root bone position (or none), which the root bone is
    /// gently pulled toward while simulated.
    pub fn set_root_target(&mut self, target: Option<Vec3>) {
        self.root_target = target;
    }

    pub fn root_target(&self) -> Option<Vec3> {
        self.root_target
    }

    /// A replicated copy: shows `pose` from now on, blending from what it showed over one
    /// capture interval, with every body kinematic. `None` hands the ragdoll back to its
    /// mode. A pose for another number of bones is ignored.
    pub fn set_network_pose(&mut self, pose: Option<NetworkPose>) {
        let Some(pose) = pose else {
            if self.puppet.take().is_some() {
                self.blend_target = if self.mode == RagdollMode::Kinematic {
                    0.0
                } else {
                    1.0
                };
                self.blend_rate = 1.0 / 0.25;
            }
            return;
        };
        if self.built && pose.rotations.len() != self.bones.len() {
            return;
        }
        let from = match &self.puppet {
            Some(puppet) => puppet.current(),
            None => self.network_pose().unwrap_or_else(|| pose.clone()),
        };
        let from = if from.rotations.len() == pose.rotations.len() {
            from
        } else {
            pose.clone()
        };
        self.puppet = Some(Puppet {
            from,
            to: pose,
            progress: 0.0,
        });
        self.blend = 1.0;
        self.blend_target = 1.0;
    }

    /// A replicated copy: moves the root of the pose it is heading to (the root and the
    /// rotations arrive as separate values).
    pub fn set_network_root(&mut self, root: Vec3) {
        if let Some(puppet) = &mut self.puppet {
            puppet.to.root = root;
        }
    }

    /// The pose a replicated copy is heading to.
    pub fn network_target(&self) -> Option<&NetworkPose> {
        self.puppet.as_ref().map(|p| &p.to)
    }

    /// Whether the ragdoll shows a pose from the server.
    pub fn is_puppet(&self) -> bool {
        self.puppet.is_some()
    }

    /// The puppet's bone poses in world space: the root where the server put it, and each
    /// child at its rest offset from its parent, turned by the parent's rotation.
    fn puppet_targets(&self, scale: Vec3) -> Option<Vec<(Vec3, Quat)>> {
        let pose = self.puppet.as_ref()?.current();
        if pose.rotations.len() != self.bones.len() {
            return None;
        }
        let mut targets: Vec<(Vec3, Quat)> = Vec::with_capacity(self.bones.len());
        // Bones are built parents first, but kept in asset order: resolve by depth.
        let mut resolved = vec![None; self.bones.len()];
        let mut remaining = self.bones.len();
        while remaining > 0 {
            let before = remaining;
            for (i, bone) in self.bones.iter().enumerate() {
                if resolved[i].is_some() {
                    continue;
                }
                let position = match bone.parent {
                    None => pose.root,
                    Some(p) => match resolved[p] {
                        Some((parent_position, parent_rotation)) => {
                            let parent_rotation: Quat = parent_rotation;
                            parent_position + parent_rotation * (bone.rest_offset * scale)
                        }
                        None => continue,
                    },
                };
                resolved[i] = Some((position, pose.rotations[i]));
                remaining -= 1;
            }
            if remaining == before {
                return None;
            }
        }
        targets.extend(resolved.into_iter().map(|r| r.expect("resolved")));
        Some(targets)
    }

    pub fn mode(&self) -> &RagdollMode {
        &self.mode
    }

    /// Switches mode, blending the visible pose over `blend_seconds` (0 switches at once).
    pub fn set_mode(&mut self, mode: RagdollMode, blend_seconds: f32) {
        self.record(RagdollCommand::SetMode {
            mode: mode.clone(),
            blend_seconds,
        });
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
        self.record(RagdollCommand::GetUp { seconds });
        self.root_target = None;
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
        self.record(RagdollCommand::Impulse {
            bone,
            impulse,
            point,
        });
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
        let mut rest_offsets = vec![Vec3::ZERO; asset.bones.len()];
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
                rest_offsets[asset_index] = relative_position;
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
                rest_offset: rest_offsets[asset_index],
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
    // A replicated copy follows the server's pose with every body kinematic.
    let puppet = ragdoll.puppet_targets(transform.scale);

    // Body types by mode, keeping velocity across a switch.
    for i in 0..ragdoll.bones.len() {
        let dynamic = puppet.is_none() && ragdoll.is_dynamic(i);
        let bone = &mut ragdoll.bones[i];
        if bone.kinematic == dynamic {
            physics.set_bone_kinematic(bone.id, !dynamic);
            bone.kinematic = !dynamic;
        }
    }

    // Kinematic bones follow the pose. Every bone's animated world pose feeds the motors.
    let mut targets: Vec<(Vec3, Quat)> = Vec::with_capacity(ragdoll.bones.len());
    for (i, bone) in ragdoll.bones.iter().enumerate() {
        let globals = visible.as_deref().unwrap_or(&animated);
        let target = match &puppet {
            Some(puppet) => puppet[i],
            None => world_pose(entity_world, globals[bone.joint]),
        };
        if bone.kinematic {
            physics.set_bone_kinematic_target(bone.id, target.0, target.1);
        }
        targets.push(target);
    }

    // Motors: a PD torque on each simulated bone toward its animated rotation relative to its
    // parent bone, and a balance spring on the root. The torque acts on the bone alone (the
    // parent feels only the joint), like a puppet string: the reaction torque of a real
    // motor makes a branching chain of explicit torques unstable.
    // A cosmetic copy's root bone drifts toward the server's: a velocity change toward it,
    // a share of the way each step, which the joints pass on to the rest of the body.
    if puppet.is_none()
        && let (Some(target), Some(root)) = (ragdoll.root_target, ragdoll.bones.first())
        && !root.kinematic
        && let Some((position, _)) = physics.bone_pose(root.id)
    {
        let error = target - position;
        if error.length() > ROOT_FOLLOW_DEAD_ZONE {
            let (velocity, _) = physics.bone_velocity(root.id).unwrap_or_default();
            let desired = (error * ROOT_FOLLOW_RATE).clamp_length_max(ROOT_FOLLOW_MAX_SPEED);
            let total_share: f32 = ragdoll.asset.bones.iter().map(|b| b.mass_share).sum();
            let mass = ragdoll.asset.total_mass * ragdoll.asset.bones[0].mass_share
                / total_share.max(1e-6);
            let impulse = (desired - velocity) * mass * ROOT_FOLLOW_GAIN;
            if impulse.is_finite() {
                physics.apply_bone_impulse(root.id, impulse, position);
            }
        }
    }

    if puppet.is_none() && ragdoll.is_powered() && ragdoll.strength > 0.0 {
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
    if let Some(puppet) = &mut ragdoll.puppet {
        puppet.progress = (puppet.progress + step * NETWORK_POSE_RATE as f32).min(1.0);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_recorded_bounded_and_replayed() {
        let mut ragdoll = Ragdoll::new(Arc::new(RagdollAsset::default()));
        ragdoll.set_mode(RagdollMode::Dynamic, 0.25);
        ragdoll.apply_impulse(2, Vec3::X, Vec3::Y);
        ragdoll.get_up(1.0);
        let commands = ragdoll.take_commands();
        assert_eq!(
            commands,
            [
                RagdollCommand::SetMode {
                    mode: RagdollMode::Dynamic,
                    blend_seconds: 0.25
                },
                RagdollCommand::Impulse {
                    bone: 2,
                    impulse: Vec3::X,
                    point: Vec3::Y
                },
                RagdollCommand::GetUp { seconds: 1.0 },
            ]
        );
        assert!(ragdoll.take_commands().is_empty(), "taken once");

        let mut copy = Ragdoll::new(Arc::new(RagdollAsset::default()));
        for command in commands {
            copy.apply_command(command);
        }
        assert_eq!(copy.mode(), &RagdollMode::Kinematic);
        assert!(copy.is_getting_up());
        assert_eq!(
            copy.take_commands().len(),
            3,
            "a copy records what it repeats"
        );

        for _ in 0..100 {
            ragdoll.apply_impulse(0, Vec3::Y, Vec3::ZERO);
        }
        assert_eq!(ragdoll.take_commands().len(), MAX_COMMANDS);

        // Without bodies there is no pose to capture or show.
        ragdoll.set_mode(RagdollMode::Dynamic, 0.0);
        ragdoll.capture_network_pose();
        assert!(ragdoll.captured_network_pose().is_none());
        ragdoll.set_network_pose(Some(NetworkPose {
            root: Vec3::ONE,
            rotations: Vec::new(),
        }));
        assert!(ragdoll.is_puppet());
        ragdoll.set_network_root(Vec3::Y);
        assert_eq!(ragdoll.network_target().unwrap().root, Vec3::Y);
        ragdoll.set_network_pose(None);
        assert!(!ragdoll.is_puppet());
    }
}
