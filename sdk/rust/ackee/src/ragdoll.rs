//! ABI 1.6: ragdoll control.

use ackee_script_api::*;
use glam::Vec3;

use crate::context::{RayHit, raw_vec3};
use crate::physics::LayerMask;
use crate::{Context, Entity, Transform};

/// How a ragdoll relates to its animation. See the book's ragdoll chapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RagdollMode {
    /// The bodies follow the animation.
    Kinematic,
    /// The bodies fall freely and the animation follows them.
    Dynamic,
    /// Motors track the animation.
    Powered,
    /// Powered (or loose with strength 0) from `root_bone` down, kinematic above.
    Partial { root_bone: String },
}

impl RagdollMode {
    fn raw(&self) -> (u32, &str) {
        match self {
            Self::Kinematic => (ACKEE_RAGDOLL_KINEMATIC, ""),
            Self::Dynamic => (ACKEE_RAGDOLL_DYNAMIC, ""),
            Self::Powered => (ACKEE_RAGDOLL_POWERED, ""),
            Self::Partial { root_bone } => (ACKEE_RAGDOLL_PARTIAL, root_bone),
        }
    }
}

/// The kind of a ragdoll's mode, without the partial root bone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RagdollModeKind {
    Kinematic,
    Dynamic,
    Powered,
    Partial,
}

/// Result of [`Context::ragdoll_state`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RagdollState {
    pub mode: RagdollModeKind,
    /// Bones are numbered as in the ragdoll asset, from 0 to `bone_count - 1`.
    pub bone_count: u32,
    /// How much of the visible pose comes from the bodies: 0 animation, 1 ragdoll.
    pub blend: f32,
    pub getting_up: bool,
}

/// Result of [`Context::raycast_bone`]: a hit and the ragdoll bone it landed on, if any.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoneHit {
    pub hit: RayHit,
    pub bone: Option<u32>,
}

impl Context<'_> {
    /// Switches an entity's ragdoll to `mode`, blending the visible pose over
    /// `blend_seconds` (0 switches at once). `false` without a ragdoll or for an unknown
    /// partial root bone.
    pub fn ragdoll_set_mode(
        &mut self,
        entity: Entity,
        mode: RagdollMode,
        blend_seconds: f32,
    ) -> bool {
        let (mode, root) = mode.raw();
        // SAFETY: `root` is valid for its length.
        unsafe {
            (self.api().ragdoll_set_mode)(
                self.raw.host,
                entity.0,
                mode,
                root.as_ptr().cast(),
                root.len(),
                blend_seconds,
            ) == ACKEE_OK
        }
    }

    /// The ragdoll's mode, blend and bone count, if the entity has one.
    pub fn ragdoll_state(&self, entity: Entity) -> Option<RagdollState> {
        let mut out = AckeeRagdollState::default();
        // SAFETY: `out` is writable.
        let status = unsafe { (self.api().ragdoll_get_state)(self.raw.host, entity.0, &mut out) };
        (status == ACKEE_OK).then_some(RagdollState {
            mode: match out.mode {
                ACKEE_RAGDOLL_DYNAMIC => RagdollModeKind::Dynamic,
                ACKEE_RAGDOLL_POWERED => RagdollModeKind::Powered,
                ACKEE_RAGDOLL_PARTIAL => RagdollModeKind::Partial,
                _ => RagdollModeKind::Kinematic,
            },
            bone_count: out.bone_count,
            blend: out.blend,
            getting_up: out.getting_up,
        })
    }

    /// An impulse (N·s) on a ragdoll bone at a world-space point, at the next fixed step (a
    /// shot, a punch). Pairs with [`Context::raycast_bone`].
    pub fn ragdoll_apply_impulse(
        &mut self,
        entity: Entity,
        bone: u32,
        impulse: Vec3,
        point: Vec3,
    ) -> bool {
        let (impulse, point) = (raw_vec3(impulse), raw_vec3(point));
        // SAFETY: inputs are readable.
        unsafe {
            (self.api().ragdoll_apply_impulse)(self.raw.host, entity.0, bone, &impulse, &point)
                == ACKEE_OK
        }
    }

    /// Motor strength (0 to 1) for powered and partial modes, and the balance spring on the
    /// root bone (0 to 1).
    pub fn ragdoll_set_strength(&mut self, entity: Entity, strength: f32, balance: f32) -> bool {
        // SAFETY: calling an engine function with the engine-provided host pointer.
        unsafe {
            (self.api().ragdoll_set_strength)(self.raw.host, entity.0, strength, balance)
                == ACKEE_OK
        }
    }

    /// A bone body's world pose after the last physics step (unit scale), once the bodies
    /// exist (the first fixed step after the entity spawned).
    pub fn ragdoll_bone_transform(&self, entity: Entity, bone: u32) -> Option<Transform> {
        let mut out = Transform::default().to_raw();
        // SAFETY: `out` is writable.
        let status = unsafe {
            (self.api().ragdoll_get_bone_transform)(self.raw.host, entity.0, bone, &mut out)
        };
        (status == ACKEE_OK).then(|| Transform::from_raw(&out))
    }

    /// The number of a ragdoll bone by its joint name.
    pub fn ragdoll_bone_index(&self, entity: Entity, name: &str) -> Option<u32> {
        // SAFETY: `name` is valid for its length.
        let index = unsafe {
            (self.api().ragdoll_bone_index)(
                self.raw.host,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
            )
        };
        u32::try_from(index).ok()
    }

    /// Brings a fallen ragdoll back to its animation over `seconds`: plays the get-up clip
    /// for how it lies, moves the entity under its root bone and blends the pose.
    pub fn ragdoll_get_up(&mut self, entity: Entity, seconds: f32) -> bool {
        // SAFETY: calling an engine function with the engine-provided host pointer.
        unsafe { (self.api().ragdoll_get_up)(self.raw.host, entity.0, seconds) == ACKEE_OK }
    }

    /// [`Context::raycast_layers`] that also says which ragdoll bone was hit.
    pub fn raycast_bone(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        exclude: Option<Entity>,
        mask: LayerMask,
    ) -> Option<BoneHit> {
        let (origin, direction) = (raw_vec3(origin), raw_vec3(direction));
        let mut out = AckeeRayHit::default();
        let mut bone = -1i32;
        let exclude = exclude.map_or(AckeeEntity::default(), |e| e.0);
        // SAFETY: inputs are readable and the outputs writable.
        let hit = unsafe {
            (self.api().raycast_bone)(
                self.raw.host,
                &origin,
                &direction,
                max_distance,
                exclude,
                mask.0,
                &mut out,
                &mut bone,
            )
        };
        hit.then(|| BoneHit {
            hit: RayHit {
                entity: Entity(out.entity),
                distance: out.distance,
                point: Vec3::new(out.point.x, out.point.y, out.point.z),
                normal: Vec3::new(out.normal.x, out.normal.y, out.normal.z),
            },
            bone: u32::try_from(bone).ok(),
        })
    }
}
