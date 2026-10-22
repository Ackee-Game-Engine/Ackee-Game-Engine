//! Joints between bodies: fixed, revolute, prismatic, distance, rope, spherical and generic, with
//! limits, motors and breaking.
//!
//! A [`Joint`] goes on the entity whose body it moves (body 2); its `other` body (body 1) is
//! another entity's or the world. The joint's frame is fixed on each body when the joint is
//! created, from the current poses, so every axis starts at position 0 (unless `other_anchor`
//! moves the other side's anchor). Physics positions are meters and radians; the scene
//! description uses degrees.

use ackee_scene::format::{
    AxisMode, JointAxisDesc, JointDesc, JointKind, JointSolver, MotorModelDesc,
};

use super::*;

/// A joint from this entity's body to `other`'s (or the world's).
#[derive(Debug, Clone, PartialEq)]
pub struct Joint {
    pub desc: JointDesc,
    /// The other body's entity. When unset, `desc.other` is looked up by scene id, and with
    /// neither the joint holds the body to the world.
    pub other: Option<Entity>,
}

impl Component for Joint {}

impl Joint {
    pub fn new(desc: JointDesc) -> Self {
        Self { desc, other: None }
    }

    pub fn to(other: Entity, desc: JointDesc) -> Self {
        Self {
            desc,
            other: Some(other),
        }
    }
}

/// A joint that broke during the last step (its force went over `break_force`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JointBroken {
    pub entity: Entity,
    /// `None` for a joint to the world.
    pub other: Option<Entity>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum JointHandle {
    Impulse(ImpulseJointHandle),
    Multibody(MultibodyJointHandle),
    /// Broke; stays broken while the component exists.
    Broken,
}

#[derive(Debug, Clone)]
pub(crate) struct JointRecord {
    handle: JointHandle,
    body1: RigidBodyHandle,
    body2: RigidBodyHandle,
    other: Option<Entity>,
    frame1: Pose,
    frame2: Pose,
    kind: JointKind,
    break_force: Option<f32>,
}

pub(crate) fn rapier_axis(axis: JointAxisDesc) -> JointAxis {
    match axis {
        JointAxisDesc::LinearX => JointAxis::LinX,
        JointAxisDesc::LinearY => JointAxis::LinY,
        JointAxisDesc::LinearZ => JointAxis::LinZ,
        JointAxisDesc::AngularX => JointAxis::AngX,
        JointAxisDesc::AngularY => JointAxis::AngY,
        JointAxisDesc::AngularZ => JointAxis::AngZ,
    }
}

/// A value in the scene's units (meters or degrees) in physics units (meters or radians).
fn to_physics(axis: JointAxisDesc, value: f32) -> f32 {
    if axis.is_angular() {
        value.to_radians()
    } else {
        value
    }
}

fn radians(limits: [f32; 2]) -> [f32; 2] {
    limits.map(f32::to_radians)
}

/// The rapier joint for a description, between the given frames.
fn generic_joint(desc: &JointDesc, frame1: Pose, frame2: Pose) -> GenericJoint {
    let mut builder = match desc.kind {
        JointKind::Fixed => GenericJointBuilder::new(JointAxesMask::LOCKED_FIXED_AXES),
        JointKind::Revolute { limits } => {
            let builder = GenericJointBuilder::new(JointAxesMask::LOCKED_REVOLUTE_AXES);
            match limits {
                Some(limits) => builder.limits(JointAxis::AngX, radians(limits)),
                None => builder,
            }
        }
        JointKind::Prismatic { limits } => {
            let builder = GenericJointBuilder::new(JointAxesMask::LOCKED_PRISMATIC_AXES);
            match limits {
                Some(limits) => builder.limits(JointAxis::LinX, limits),
                None => builder,
            }
        }
        JointKind::Distance { min, max } => GenericJointBuilder::new(JointAxesMask::empty())
            .coupled_axes(JointAxesMask::LIN_AXES)
            .limits(JointAxis::LinX, [min, max]),
        JointKind::Rope { max } => GenericJointBuilder::new(JointAxesMask::empty())
            .coupled_axes(JointAxesMask::LIN_AXES)
            .limits(JointAxis::LinX, [0.0, max]),
        JointKind::Spherical {
            swing1,
            swing2,
            twist,
        } => {
            let mut builder = GenericJointBuilder::new(JointAxesMask::LOCKED_SPHERICAL_AXES);
            if let Some(swing) = swing1 {
                builder = builder.limits(JointAxis::AngY, radians([-swing, swing]));
            }
            if let Some(swing) = swing2 {
                builder = builder.limits(JointAxis::AngZ, radians([-swing, swing]));
            }
            if let Some(twist) = twist {
                builder = builder.limits(JointAxis::AngX, radians(twist));
            }
            builder
        }
        JointKind::Generic { axes } => {
            let locked = JointAxisDesc::ALL
                .iter()
                .zip(axes)
                .filter(|(_, mode)| *mode == AxisMode::Locked)
                .fold(JointAxesMask::empty(), |mask, (axis, _)| {
                    mask | rapier_axis(*axis).into()
                });
            let mut builder = GenericJointBuilder::new(locked);
            for (axis, mode) in JointAxisDesc::ALL.iter().zip(axes) {
                if let AxisMode::Limited([min, max]) = mode {
                    builder = builder.limits(
                        rapier_axis(*axis),
                        [to_physics(*axis, min), to_physics(*axis, max)],
                    );
                }
            }
            builder
        }
    };
    builder = builder
        .local_frame1(frame1)
        .local_frame2(frame2)
        .contacts_enabled(desc.collide_connected);
    for motor in &desc.motors {
        let axis = rapier_axis(motor.axis);
        builder = builder
            .set_motor(
                axis,
                to_physics(motor.axis, motor.target_position),
                to_physics(motor.axis, motor.target_velocity),
                motor.stiffness,
                motor.damping,
            )
            .motor_model(
                axis,
                match motor.model {
                    MotorModelDesc::Acceleration => MotorModel::AccelerationBased,
                    MotorModelDesc::Force => MotorModel::ForceBased,
                },
            );
        if let Some(max_force) = motor.max_force {
            builder = builder.motor_max_force(axis, max_force);
        }
    }
    builder.build()
}

/// The angle of `rotation` about `axis` (its twist), in `(-π, π]`.
fn twist_angle(rotation: Quat, axis: Vec3) -> f32 {
    let projection = Vec3::new(rotation.x, rotation.y, rotation.z).dot(axis);
    let angle = 2.0 * projection.atan2(rotation.w);
    if angle > std::f32::consts::PI {
        angle - std::f32::consts::TAU
    } else if angle <= -std::f32::consts::PI {
        angle + std::f32::consts::TAU
    } else {
        angle
    }
}

impl Physics {
    /// A fixed body at the world origin for joints to the world.
    fn world_anchor(&mut self) -> RigidBodyHandle {
        if let Some(anchor) = self.world_anchor {
            return anchor;
        }
        let anchor = self.world.insert_body(RigidBodyBuilder::fixed());
        self.world_anchor = Some(anchor);
        anchor
    }

    /// Creates joints for new `Joint` components whose bodies exist, and removes those whose
    /// component or entities are gone.
    pub(crate) fn sync_joints(&mut self, world: &World) {
        let mut gone: Vec<Entity> = self
            .joints
            .iter()
            .filter(|(entity, record)| {
                !world.has::<Joint>(**entity)
                    || !world.is_alive(**entity)
                    || record.other.is_some_and(|other| !world.is_alive(other))
                    || self.body_handle(**entity) != Some(record.body2)
            })
            .map(|(entity, _)| *entity)
            .collect();
        // In entity order, not the map's: the order joints leave rapier's arena decides the
        // handles the next ones get.
        gone.sort_by_key(|e| e.to_bits());
        for entity in gone {
            self.remove_joint(entity);
        }

        self.invalid_joints
            .retain(|entity| world.has::<Joint>(*entity));
        let new: Vec<(Entity, Joint)> = world
            .query_ref::<(Entity, &Joint)>()
            .filter(|(entity, _)| {
                !self.joints.contains_key(entity) && !self.invalid_joints.contains(entity)
            })
            .map(|(entity, joint)| (entity, joint.clone()))
            .collect();
        for (entity, joint) in new {
            self.create_joint(world, entity, &joint);
        }
    }

    fn create_joint(&mut self, world: &World, entity: Entity, joint: &Joint) {
        let other = match (joint.other, joint.desc.other) {
            (Some(other), _) => Some(other),
            (None, Some(id)) => match ackee_scene::ids::entity_for_id(world, id) {
                Some(other) => Some(other),
                // The other entity may not be spawned yet.
                None => return,
            },
            (None, None) => None,
        };
        if other == Some(entity) {
            if self.invalid_joints.insert(entity) {
                tracing::warn!(?entity, "a joint can't join an entity to itself");
            }
            return;
        }
        let Some(body2) = self.body_handle(entity) else {
            return;
        };
        let body1 = match other {
            Some(other) => match self.body_handle(other) {
                Some(body) => body,
                None => return,
            },
            None => self.world_anchor(),
        };
        if body1 == body2 {
            if self.invalid_joints.insert(entity) {
                tracing::warn!(?entity, "a joint's two entities share one body");
            }
            return;
        }
        let Some(transform) = world_transform(world, entity) else {
            return;
        };
        let desc = &joint.desc;
        let axis = Vec3::from(desc.axis).try_normalize().unwrap_or(Vec3::X);
        let joint_world = Pose::from_parts(
            transform.translation + transform.rotation * Vec3::from(desc.anchor),
            transform.rotation * Quat::from_rotation_arc(Vec3::X, axis),
        );
        let mut other_world = joint_world;
        if let Some(anchor) = desc.other_anchor {
            let anchor = Vec3::from(anchor);
            other_world.translation = match other.and_then(|o| world_transform(world, o)) {
                Some(t) => t.translation + t.rotation * anchor,
                None => anchor,
            };
        }
        let (Some(pose1), Some(pose2)) = (
            self.world.bodies.get(body1).map(|b| *b.position()),
            self.world.bodies.get(body2).map(|b| *b.position()),
        ) else {
            return;
        };
        let frame1 = pose1.inverse() * other_world;
        let frame2 = pose2.inverse() * joint_world;
        let data = generic_joint(desc, frame1, frame2);
        let handle = match desc.solver {
            JointSolver::Impulse => {
                JointHandle::Impulse(self.world.impulse_joints.insert(body1, body2, data, true))
            }
            JointSolver::Multibody => {
                match self.world.multibody_joints.insert(body1, body2, data, true) {
                    Some(handle) => JointHandle::Multibody(handle),
                    None => {
                        if self.invalid_joints.insert(entity) {
                            tracing::warn!(
                                ?entity,
                                "multibody joints must form a tree; this one would close a loop or give a body a second parent"
                            );
                        }
                        return;
                    }
                }
            }
        };
        if desc.break_force.is_some() && desc.solver == JointSolver::Multibody {
            tracing::warn!(
                ?entity,
                "multibody joints can't break; break_force is ignored"
            );
        }
        self.joints.insert(
            entity,
            JointRecord {
                handle,
                body1,
                body2,
                other,
                frame1,
                frame2,
                kind: desc.kind,
                break_force: desc
                    .break_force
                    .filter(|_| desc.solver == JointSolver::Impulse),
            },
        );
    }

    pub(crate) fn remove_joint(&mut self, entity: Entity) {
        let Some(record) = self.joints.remove(&entity) else {
            return;
        };
        match record.handle {
            JointHandle::Impulse(handle) => {
                self.world.impulse_joints.remove(handle, true);
            }
            JointHandle::Multibody(handle) => {
                if self.world.multibody_joints.get(handle).is_some() {
                    self.world.multibody_joints.remove(handle, true);
                }
            }
            JointHandle::Broken => {}
        }
    }

    /// Breaks the impulse joints whose force went over their `break_force` in the last step.
    pub(crate) fn break_joints(&mut self) {
        let parameters = &self.world.integration_parameters;
        let substep =
            (parameters.dt / parameters.num_solver_iterations.max(1) as f32).max(f32::EPSILON);
        let mut broken = Vec::new();
        for (entity, record) in &self.joints {
            let (JointHandle::Impulse(handle), Some(limit)) = (record.handle, record.break_force)
            else {
                continue;
            };
            let Some(joint) = self.world.impulse_joints.get(handle) else {
                continue;
            };
            // The solver stores the impulse of its last substep.
            let [x, y, z, ..] = joint.impulses;
            if Vec3::new(x, y, z).length() / substep > limit {
                broken.push((*entity, handle));
            }
        }
        // In entity order, not the map's, for the handles the arena hands out next and for
        // the order gameplay hears of the breaks.
        broken.sort_by_key(|(entity, _): &(Entity, _)| entity.to_bits());
        for (entity, handle) in broken {
            self.world.impulse_joints.remove(handle, true);
            if let Some(record) = self.joints.get_mut(&entity) {
                record.handle = JointHandle::Broken;
                self.broken_joints.push(JointBroken {
                    entity,
                    other: record.other,
                });
            }
        }
    }

    /// Joints that broke since [`Physics::begin_frame`] (or during the last [`Physics::step`]).
    pub fn broken_joints(&self) -> &[JointBroken] {
        &self.broken_joints
    }

    /// Whether the entity has a working joint (created, and not broken).
    pub fn has_joint(&self, entity: Entity) -> bool {
        self.joints
            .get(&entity)
            .is_some_and(|r| r.handle != JointHandle::Broken)
    }

    /// The two joint frames in world space: on the other body, and on this entity's body.
    fn joint_frames(&self, entity: Entity) -> Option<(Pose, Pose)> {
        let record = self.joints.get(&entity)?;
        if record.handle == JointHandle::Broken {
            return None;
        }
        let pose1 = *self.world.bodies.get(record.body1)?.position();
        let pose2 = *self.world.bodies.get(record.body2)?.position();
        Some((pose1 * record.frame1, pose2 * record.frame2))
    }

    /// The joint's position on one axis of the other body's joint frame: meters along a linear
    /// axis, radians about an angular one (the twist about that axis). For distance and rope
    /// joints, [`Physics::joint_anchor_distance`] is usually what you want.
    pub fn joint_position(&self, entity: Entity, axis: JointAxisDesc) -> Option<f32> {
        let (frame1, frame2) = self.joint_frames(entity)?;
        let relative = frame1.inverse() * frame2;
        let t = relative.translation;
        let r = relative.rotation;
        Some(match axis {
            JointAxisDesc::LinearX => t.x,
            JointAxisDesc::LinearY => t.y,
            JointAxisDesc::LinearZ => t.z,
            JointAxisDesc::AngularX => twist_angle(r, Vec3::X),
            JointAxisDesc::AngularY => twist_angle(r, Vec3::Y),
            JointAxisDesc::AngularZ => twist_angle(r, Vec3::Z),
        })
    }

    /// How far apart the joint's two anchors are, in meters.
    pub fn joint_anchor_distance(&self, entity: Entity) -> Option<f32> {
        let (frame1, frame2) = self.joint_frames(entity)?;
        Some(frame1.translation.distance(frame2.translation))
    }

    /// The angle between the two joint frames' X axes, in radians: how far a spherical joint
    /// has swung.
    pub fn joint_swing(&self, entity: Entity) -> Option<f32> {
        let (frame1, frame2) = self.joint_frames(entity)?;
        let a = frame1.rotation * Vec3::X;
        let b = frame2.rotation * Vec3::X;
        Some(a.dot(b).clamp(-1.0, 1.0).acos())
    }

    /// The kind of the entity's joint.
    pub fn joint_kind(&self, entity: Entity) -> Option<JointKind> {
        self.joints.get(&entity).map(|r| r.kind)
    }

    /// Changes the target of the motor on `axis` (meters or radians, and per second), keeping
    /// its stiffness, damping and force limit. Returns false without a joint or a motor on that
    /// axis.
    pub fn set_joint_motor_target(
        &mut self,
        entity: Entity,
        axis: JointAxisDesc,
        target_position: f32,
        target_velocity: f32,
    ) -> bool {
        let Some(record) = self.joints.get(&entity) else {
            return false;
        };
        let axis = rapier_axis(axis);
        let data = match record.handle {
            JointHandle::Impulse(handle) => self
                .world
                .impulse_joints
                .get_mut(handle, true)
                .map(|joint| &mut joint.data),
            JointHandle::Multibody(handle) => self
                .world
                .multibody_joints
                .get_mut(handle)
                .and_then(|(multibody, link)| multibody.link_mut(link))
                .map(|link| &mut link.joint.data),
            JointHandle::Broken => None,
        };
        let Some(data) = data else {
            return false;
        };
        let Some(motor) = data.motor(axis).copied() else {
            return false;
        };
        data.set_motor(
            axis,
            target_position,
            target_velocity,
            motor.stiffness,
            motor.damping,
        );
        let (body1, body2) = (record.body1, record.body2);
        for body in [body1, body2] {
            if let Some(body) = self.world.bodies.get_mut(body) {
                body.wake_up(true);
            }
        }
        true
    }
}
