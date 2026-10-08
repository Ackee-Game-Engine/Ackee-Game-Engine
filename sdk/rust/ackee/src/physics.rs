//! ABI 1.5: forces and torques, angular velocity, collision-layer masks, shape casts and
//! joints.

use std::ops::{BitOr, BitOrAssign};

use ackee_script_api::*;
use glam::{Quat, Vec3};

use crate::context::{RayHit, raw_vec3};
use crate::{Context, Entity};

fn raw_quat(q: Quat) -> AckeeQuat {
    AckeeQuat {
        x: q.x,
        y: q.y,
        z: q.z,
        w: q.w,
    }
}

/// A set of collision layers for queries: bit `i` is the project's layer `i` (from
/// `ackee.toml`). Build one with [`Context::layer_mask`] or combine masks with `|`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayerMask(pub u32);

impl LayerMask {
    /// Every layer.
    pub const ALL: Self = Self(ACKEE_LAYERS_ALL);
    pub const NONE: Self = Self(0);

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl Default for LayerMask {
    fn default() -> Self {
        Self::ALL
    }
}

impl BitOr for LayerMask {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for LayerMask {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// A primitive shape for [`Context::shape_cast`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Ball {
        radius: f32,
    },
    Cuboid {
        half_extents: Vec3,
    },
    /// Along Y.
    Capsule {
        half_height: f32,
        radius: f32,
    },
    /// Along Y.
    Cylinder {
        half_height: f32,
        radius: f32,
    },
    /// Along Y, with its base at `-half_height`.
    Cone {
        half_height: f32,
        radius: f32,
    },
    /// A cuboid with `border_radius` added around its edges.
    RoundCuboid {
        half_extents: Vec3,
        border_radius: f32,
    },
}

impl Shape {
    fn to_raw(self) -> AckeeShape {
        let (type_, radius, half_height, half_extents) = match self {
            Self::Ball { radius } => (ACKEE_SHAPE_BALL, radius, 0.0, Vec3::ZERO),
            Self::Cuboid { half_extents } => (ACKEE_SHAPE_CUBOID, 0.0, 0.0, half_extents),
            Self::Capsule {
                half_height,
                radius,
            } => (ACKEE_SHAPE_CAPSULE, radius, half_height, Vec3::ZERO),
            Self::Cylinder {
                half_height,
                radius,
            } => (ACKEE_SHAPE_CYLINDER, radius, half_height, Vec3::ZERO),
            Self::Cone {
                half_height,
                radius,
            } => (ACKEE_SHAPE_CONE, radius, half_height, Vec3::ZERO),
            Self::RoundCuboid {
                half_extents,
                border_radius,
            } => (ACKEE_SHAPE_ROUND_CUBOID, border_radius, 0.0, half_extents),
        };
        AckeeShape {
            type_,
            radius,
            half_height,
            half_extents: raw_vec3(half_extents),
        }
    }
}

/// Result of [`Context::shape_cast`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapeHit {
    pub entity: Entity,
    /// How far the shape travelled before touching.
    pub distance: f32,
    /// Where they touch, on the hit collider.
    pub point: Vec3,
    /// The hit collider's surface normal there.
    pub normal: Vec3,
    /// The shape already overlapped the collider where it started (`point` and `normal` are
    /// then approximate).
    pub started_inside: bool,
}

/// An axis of a joint's frame. X is along the joint's `axis`: prismatic joints slide on
/// `LinearX` and revolute joints turn about `AngularX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum JointAxis {
    LinearX = ACKEE_JOINT_AXIS_LINEAR_X,
    LinearY = ACKEE_JOINT_AXIS_LINEAR_Y,
    LinearZ = ACKEE_JOINT_AXIS_LINEAR_Z,
    AngularX = ACKEE_JOINT_AXIS_ANGULAR_X,
    AngularY = ACKEE_JOINT_AXIS_ANGULAR_Y,
    AngularZ = ACKEE_JOINT_AXIS_ANGULAR_Z,
}

fn from_raw_vec3(v: AckeeVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

impl Context<'_> {
    /// A force (N) through the entity's center of mass during the next fixed step. Call it
    /// every fixed tick for a steady push.
    pub fn add_force(&mut self, entity: Entity, force: Vec3) -> bool {
        let raw = raw_vec3(force);
        // SAFETY: `raw` is readable.
        unsafe { (self.api().physics_add_force)(self.raw.host, entity.0, &raw) == ACKEE_OK }
    }

    /// A force (N) at a world-space point during the next fixed step.
    pub fn add_force_at_point(&mut self, entity: Entity, force: Vec3, point: Vec3) -> bool {
        let (force, point) = (raw_vec3(force), raw_vec3(point));
        // SAFETY: inputs are readable.
        unsafe {
            (self.api().physics_add_force_at_point)(self.raw.host, entity.0, &force, &point)
                == ACKEE_OK
        }
    }

    /// A torque (N·m) during the next fixed step.
    pub fn add_torque(&mut self, entity: Entity, torque: Vec3) -> bool {
        let raw = raw_vec3(torque);
        // SAFETY: `raw` is readable.
        unsafe { (self.api().physics_add_torque)(self.raw.host, entity.0, &raw) == ACKEE_OK }
    }

    /// An impulse (N·s) at a world-space point, changing linear and angular velocity at once.
    pub fn apply_impulse_at_point(&mut self, entity: Entity, impulse: Vec3, point: Vec3) -> bool {
        let (impulse, point) = (raw_vec3(impulse), raw_vec3(point));
        // SAFETY: inputs are readable.
        unsafe {
            (self.api().physics_apply_impulse_at_point)(self.raw.host, entity.0, &impulse, &point)
                == ACKEE_OK
        }
    }

    /// An angular impulse (N·m·s) about the center of mass.
    pub fn apply_torque_impulse(&mut self, entity: Entity, impulse: Vec3) -> bool {
        let raw = raw_vec3(impulse);
        // SAFETY: `raw` is readable.
        unsafe {
            (self.api().physics_apply_torque_impulse)(self.raw.host, entity.0, &raw) == ACKEE_OK
        }
    }

    /// Radians per second about each world axis.
    pub fn angular_velocity(&self, entity: Entity) -> Option<Vec3> {
        let mut out = AckeeVec3::default();
        // SAFETY: `out` is writable.
        let status =
            unsafe { (self.api().angular_velocity_get)(self.raw.host, entity.0, &mut out) };
        (status == ACKEE_OK).then(|| from_raw_vec3(out))
    }

    pub fn set_angular_velocity(&mut self, entity: Entity, velocity: Vec3) -> bool {
        let raw = raw_vec3(velocity);
        // SAFETY: `raw` is readable.
        unsafe { (self.api().angular_velocity_set)(self.raw.host, entity.0, &raw) == ACKEE_OK }
    }

    /// The mask of the named collision layers (from `ackee.toml`); unknown names add nothing.
    pub fn layer_mask(&self, names: &[&str]) -> LayerMask {
        LayerMask(names.iter().fold(0, |mask, name| {
            // SAFETY: `name` is valid for its length.
            mask | unsafe {
                (self.api().physics_layer_mask)(self.raw.host, name.as_ptr().cast(), name.len())
            }
        }))
    }

    /// [`Context::raycast`] hitting only colliders on the layers in `mask`.
    pub fn raycast_layers(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        exclude: Option<Entity>,
        mask: LayerMask,
    ) -> Option<RayHit> {
        let (origin, direction) = (raw_vec3(origin), raw_vec3(direction));
        let mut out = AckeeRayHit::default();
        let exclude = exclude.map_or(AckeeEntity::default(), |e| e.0);
        // SAFETY: inputs are readable and `out` writable.
        let hit = unsafe {
            (self.api().raycast_layers)(
                self.raw.host,
                &origin,
                &direction,
                max_distance,
                exclude,
                mask.0,
                &mut out,
            )
        };
        hit.then(|| RayHit {
            entity: Entity(out.entity),
            distance: out.distance,
            point: from_raw_vec3(out.point),
            normal: from_raw_vec3(out.normal),
        })
    }

    /// Entities on the layers in `mask` overlapping this entity's sensor collider.
    pub fn overlaps_layers(&self, mask: LayerMask) -> Vec<Entity> {
        self.overlaps_of(self.entity(), mask)
    }

    /// Entities on the layers in `mask` overlapping another entity's sensor collider.
    pub fn overlaps_of(&self, entity: Entity, mask: LayerMask) -> Vec<Entity> {
        self.collect_entities(|out, capacity| {
            // SAFETY: `out` holds `capacity` entities.
            unsafe { (self.api().overlaps_layers)(self.raw.host, entity.0, mask.0, out, capacity) }
        })
    }

    /// The entities with solid colliders on the layers in `mask` that a sphere overlaps, now:
    /// no sensor, no step. Each once, in the order a sensor of the shape reports. Empty on a
    /// host before ABI 1.26.
    pub fn overlap_sphere(&self, center: Vec3, radius: f32, mask: LayerMask) -> Vec<Entity> {
        if self.api().abi_minor < ACKEE_SHIPSHAPE_MINOR {
            return Vec::new();
        }
        let center = raw_vec3(center);
        self.collect_entities(|out, capacity| {
            // SAFETY: `center` is readable and `out` holds `capacity` entities.
            unsafe {
                (self.api().overlap_sphere)(self.raw.host, &center, radius, mask.0, out, capacity)
            }
        })
    }

    /// [`Context::overlap_sphere`] for a box of `half_extents` turned by `rotation`.
    pub fn overlap_box(
        &self,
        center: Vec3,
        half_extents: Vec3,
        rotation: Quat,
        mask: LayerMask,
    ) -> Vec<Entity> {
        if self.api().abi_minor < ACKEE_SHIPSHAPE_MINOR {
            return Vec::new();
        }
        let (center, half) = (raw_vec3(center), raw_vec3(half_extents));
        let rotation = raw_quat(rotation);
        self.collect_entities(|out, capacity| {
            // SAFETY: inputs are readable and `out` holds `capacity` entities.
            unsafe {
                (self.api().overlap_box)(
                    self.raw.host,
                    &center,
                    &half,
                    &rotation,
                    mask.0,
                    out,
                    capacity,
                )
            }
        })
    }

    /// [`Context::overlap_sphere`] for a capsule along its local Y (`half_height` from its
    /// centre to each end's centre) turned by `rotation`.
    pub fn overlap_capsule(
        &self,
        center: Vec3,
        half_height: f32,
        radius: f32,
        rotation: Quat,
        mask: LayerMask,
    ) -> Vec<Entity> {
        if self.api().abi_minor < ACKEE_SHIPSHAPE_MINOR {
            return Vec::new();
        }
        let center = raw_vec3(center);
        let rotation = raw_quat(rotation);
        self.collect_entities(|out, capacity| {
            // SAFETY: inputs are readable and `out` holds `capacity` entities.
            unsafe {
                (self.api().overlap_capsule)(
                    self.raw.host,
                    &center,
                    half_height,
                    radius,
                    &rotation,
                    mask.0,
                    out,
                    capacity,
                )
            }
        })
    }

    /// Makes this entity's character capsule `half_height` tall, keeping its feet in place: a
    /// crouch, and standing up. `false`, changing nothing, when standing up would put it into
    /// something solid (or on a host before ABI 1.26).
    pub fn resize_character(&mut self, half_height: f32) -> bool {
        if self.api().abi_minor < ACKEE_SHIPSHAPE_MINOR {
            return false;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().character_resize)(self.raw.host, self.entity().0, half_height) }
    }

    /// Sweeps `shape` from `position` (rotated by `rotation`) along `direction` for up to
    /// `max_distance` and returns the first solid collider it touches on the layers in
    /// `mask`, ignoring `exclude`.
    #[allow(clippy::too_many_arguments)]
    pub fn shape_cast(
        &self,
        shape: Shape,
        position: Vec3,
        rotation: Quat,
        direction: Vec3,
        max_distance: f32,
        exclude: Option<Entity>,
        mask: LayerMask,
    ) -> Option<ShapeHit> {
        let shape = shape.to_raw();
        let (position, direction) = (raw_vec3(position), raw_vec3(direction));
        let rotation = AckeeQuat {
            x: rotation.x,
            y: rotation.y,
            z: rotation.z,
            w: rotation.w,
        };
        let exclude = exclude.map_or(AckeeEntity::default(), |e| e.0);
        let mut out = AckeeShapeHit::default();
        // SAFETY: inputs are readable and `out` writable.
        let hit = unsafe {
            (self.api().shape_cast)(
                self.raw.host,
                &shape,
                &position,
                &rotation,
                &direction,
                max_distance,
                exclude,
                mask.0,
                &mut out,
            )
        };
        hit.then(|| ShapeHit {
            entity: Entity(out.entity),
            distance: out.distance,
            point: from_raw_vec3(out.point),
            normal: from_raw_vec3(out.normal),
            started_inside: out.started_inside,
        })
    }

    /// How far the entity's joint has moved along or about `axis` (meters or radians) from
    /// where it started, if the entity has a joint.
    pub fn joint_position(&self, entity: Entity, axis: JointAxis) -> Option<f32> {
        let mut out = 0.0f32;
        // SAFETY: `out` is writable.
        let status = unsafe {
            (self.api().joint_get_position)(self.raw.host, entity.0, axis as u32, &mut out)
        };
        (status == ACKEE_OK).then_some(out)
    }

    /// Retargets the motor on `axis` of the entity's joint (meters or radians, and per
    /// second), keeping its stiffness and damping. `false` without a motor on that axis.
    pub fn set_joint_motor_target(
        &mut self,
        entity: Entity,
        axis: JointAxis,
        target_position: f32,
        target_velocity: f32,
    ) -> bool {
        // SAFETY: calling an engine function with the engine-provided host pointer.
        unsafe {
            (self.api().joint_set_motor_target)(
                self.raw.host,
                entity.0,
                axis as u32,
                target_position,
                target_velocity,
            ) == ACKEE_OK
        }
    }
}
