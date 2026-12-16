//! Bone bodies: rigid bodies that belong to an entity without being entities themselves,
//! for ragdolls. Each bone has a body, one primitive collider and, below the root, a joint
//! to its parent bone. Hits and contacts name the owning entity and the bone.
//!
//! Bone colliders don't collide with the owning entity's other colliders (its other bones or
//! its character controller): a contact filter drops pairs whose two colliders belong to
//! one entity.

use rapier3d::pipeline::{ActiveHooks, PairFilterContext, PhysicsHooks};

use super::*;

/// One bone body of an entity's ragdoll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoneId(pub(crate) RigidBodyHandle);

/// A joint between two bone bodies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoneJointId(pub(crate) ImpulseJointHandle);

/// A bone body to add with [`Physics::add_bone`].
#[derive(Debug, Clone, PartialEq)]
pub struct BoneBodyDesc {
    /// World-space pose of the bone frame (where the skeleton joint is).
    pub position: Vec3,
    pub rotation: Quat,
    /// A primitive shape (mesh shapes and height fields aren't allowed).
    pub shape: ShapeDesc,
    /// The shape's pose in the bone frame.
    pub shape_position: Vec3,
    pub shape_rotation: Quat,
    /// Kilograms.
    pub mass: f32,
    /// Position-based kinematic (driven from animation) rather than dynamic.
    pub kinematic: bool,
    /// Collision layer name; unknown names fall back to `default`.
    pub layer: String,
    pub friction: f32,
    pub linear_damping: f32,
    pub angular_damping: f32,
}

impl Default for BoneBodyDesc {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            shape: ShapeDesc::Ball { radius: 0.1 },
            shape_position: Vec3::ZERO,
            shape_rotation: Quat::IDENTITY,
            mass: 1.0,
            kinematic: true,
            layer: DEFAULT_LAYER.to_owned(),
            friction: 0.6,
            linear_damping: 0.05,
            angular_damping: 0.5,
        }
    }
}

/// A joint between a parent bone and a child bone, added with [`Physics::add_bone_joint`]: a
/// ball joint at the child's origin with swing limits about the joint frame's Y and Z axes and
/// twist limits about X (radians). The frames are given in each bone's local space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoneJointDesc {
    pub parent: BoneId,
    pub child: BoneId,
    /// The joint frame in the parent bone's space.
    pub parent_frame_position: Vec3,
    pub parent_frame_rotation: Quat,
    /// The joint frame in the child bone's space.
    pub child_frame_position: Vec3,
    pub child_frame_rotation: Quat,
    /// Swing about the frame's Y axis (`[-swing1, swing1]`), or free.
    pub swing1: Option<f32>,
    /// Swing about the frame's Z axis, or free.
    pub swing2: Option<f32>,
    /// Twist about the frame's X axis (`[min, max]`), or free.
    pub twist: Option<[f32; 2]>,
}

#[derive(Debug, Clone)]
pub(crate) struct BoneRecord {
    pub(crate) bone: u16,
    pub(crate) body: RigidBodyHandle,
    pub(crate) collider: ColliderHandle,
}

/// Drops contacts between colliders that belong to the same entity (only colliders with
/// [`ActiveHooks::FILTER_CONTACT_PAIRS`], the bone colliders, ask).
pub(crate) struct SameEntityFilter;

impl PhysicsHooks for SameEntityFilter {
    fn filter_contact_pair(&self, context: &PairFilterContext) -> Option<SolverFlags> {
        let entity = |handle| {
            context
                .colliders
                .get(handle)
                .map(|c| c.user_data & u128::from(u64::MAX))
        };
        if entity(context.collider1) == entity(context.collider2) {
            None
        } else {
            Some(SolverFlags::COMPUTE_IMPULSES)
        }
    }
}

/// Collider user data for a bone: the entity in the low 64 bits, the bone plus one above.
fn bone_user_data(entity: Entity, bone: u16) -> u128 {
    u128::from(entity.to_bits()) | (u128::from(bone) + 1) << 64
}

impl Physics {
    /// Adds a bone body for `entity`'s bone `bone`. `None` for a non-primitive shape.
    pub fn add_bone(&mut self, entity: Entity, bone: u16, desc: &BoneBodyDesc) -> Option<BoneId> {
        let shape = queries::query_shape(&desc.shape)?;
        let builder = if desc.kinematic {
            RigidBodyBuilder::kinematic_position_based()
        } else {
            RigidBodyBuilder::dynamic()
        };
        let body = self.world.insert_body(
            builder
                .pose(Pose::from_parts(desc.position, desc.rotation))
                .linear_damping(desc.linear_damping)
                .angular_damping(desc.angular_damping)
                .can_sleep(false)
                .user_data(bone_user_data(entity, bone)),
        );
        let groups = self.layers.groups(self.layer_index(entity, &desc.layer));
        let collider = self.world.insert_collider(
            ColliderBuilder::new(shape)
                .position(Pose::from_parts(desc.shape_position, desc.shape_rotation))
                .mass(desc.mass.max(1e-3))
                .friction(desc.friction)
                .collision_groups(groups)
                .active_events(ActiveEvents::COLLISION_EVENTS)
                .active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS)
                .user_data(bone_user_data(entity, bone)),
            Some(body),
        );
        self.entity_by_collider.insert(collider, entity);
        self.bone_by_collider.insert(collider, bone);
        self.bones.entry(entity).or_default().push(BoneRecord {
            bone,
            body,
            collider,
        });
        Some(BoneId(body))
    }

    /// Joins two of `entity`'s bones. The bones don't collide with each other anyway.
    pub fn add_bone_joint(&mut self, entity: Entity, desc: &BoneJointDesc) -> Option<BoneJointId> {
        let bones = self.bones.get(&entity)?;
        if !bones.iter().any(|b| b.body == desc.parent.0)
            || !bones.iter().any(|b| b.body == desc.child.0)
        {
            return None;
        }
        let mut builder = GenericJointBuilder::new(JointAxesMask::LOCKED_SPHERICAL_AXES)
            .local_frame1(Pose::from_parts(
                desc.parent_frame_position,
                desc.parent_frame_rotation,
            ))
            .local_frame2(Pose::from_parts(
                desc.child_frame_position,
                desc.child_frame_rotation,
            ))
            .contacts_enabled(false);
        if let Some(swing) = desc.swing1 {
            builder = builder.limits(JointAxis::AngY, [-swing, swing]);
        }
        if let Some(swing) = desc.swing2 {
            builder = builder.limits(JointAxis::AngZ, [-swing, swing]);
        }
        if let Some(twist) = desc.twist {
            builder = builder.limits(JointAxis::AngX, twist);
        }
        let handle =
            self.world
                .impulse_joints
                .insert(desc.parent.0, desc.child.0, builder.build(), true);
        self.bone_joints.entry(entity).or_default().push(handle);
        Some(BoneJointId(handle))
    }

    /// Removes every bone body and bone joint of an entity.
    pub fn remove_bones(&mut self, entity: Entity) {
        for handle in self.bone_joints.remove(&entity).unwrap_or_default() {
            self.world.impulse_joints.remove(handle, true);
        }
        for record in self.bones.remove(&entity).unwrap_or_default() {
            self.entity_by_collider.remove(&record.collider);
            self.bone_by_collider.remove(&record.collider);
            self.world.remove_body(record.body);
        }
    }

    /// Entities that have bone bodies.
    pub fn bone_entities(&self) -> Vec<Entity> {
        let mut entities: Vec<Entity> = self.bones.keys().copied().collect();
        entities.sort_by_key(|e| e.to_bits());
        entities
    }

    /// An entity's bones, in the order they were added.
    pub fn bones(&self, entity: Entity) -> Vec<(u16, BoneId)> {
        self.bones
            .get(&entity)
            .map(|bones| bones.iter().map(|b| (b.bone, BoneId(b.body))).collect())
            .unwrap_or_default()
    }

    fn bone_body(&self, id: BoneId) -> Option<&rapier3d::dynamics::RigidBody> {
        self.world.bodies.get(id.0)
    }

    fn bone_body_mut(&mut self, id: BoneId) -> Option<&mut rapier3d::dynamics::RigidBody> {
        self.world.bodies.get_mut(id.0)
    }

    /// The bone frame's world pose.
    pub fn bone_pose(&self, id: BoneId) -> Option<(Vec3, Quat)> {
        let pose = self.bone_body(id)?.position();
        Some((pose.translation, pose.rotation))
    }

    /// Linear and angular velocity.
    pub fn bone_velocity(&self, id: BoneId) -> Option<(Vec3, Vec3)> {
        let body = self.bone_body(id)?;
        Some((body.linvel(), body.angvel()))
    }

    pub fn bone_mass(&self, id: BoneId) -> Option<f32> {
        self.bone_body(id).map(|b| b.mass())
    }

    /// The principal moments of inertia about the bone's center of mass (kg·m²), in its local
    /// principal frame.
    pub fn bone_inertia(&self, id: BoneId) -> Option<Vec3> {
        self.bone_body(id)
            .map(|b| b.mass_properties().local_mprops.principal_inertia())
    }

    /// The rotation from the bone's frame to its principal inertia frame (in which the
    /// inertia tensor is [`Physics::bone_inertia`] on the diagonal).
    pub fn bone_inertia_frame(&self, id: BoneId) -> Option<Quat> {
        self.bone_body(id).map(|b| {
            b.mass_properties()
                .local_mprops
                .principal_inertia_local_frame
        })
    }

    pub fn bone_is_kinematic(&self, id: BoneId) -> Option<bool> {
        self.bone_body(id).map(|b| b.is_kinematic())
    }

    /// Makes a bone kinematic (moved to targets) or dynamic (simulated), keeping its velocity.
    pub fn set_bone_kinematic(&mut self, id: BoneId, kinematic: bool) -> bool {
        let Some(body) = self.bone_body_mut(id) else {
            return false;
        };
        let (linvel, angvel) = (body.linvel(), body.angvel());
        let kind = if kinematic {
            RigidBodyType::KinematicPositionBased
        } else {
            RigidBodyType::Dynamic
        };
        if body.body_type() != kind {
            body.set_body_type(kind, true);
            body.set_linvel(linvel, true);
            body.set_angvel(angvel, true);
        }
        true
    }

    /// Where a kinematic bone will be after the next step (rapier gives it the velocity that
    /// takes it there).
    pub fn set_bone_kinematic_target(
        &mut self,
        id: BoneId,
        position: Vec3,
        rotation: Quat,
    ) -> bool {
        self.bone_body_mut(id)
            .map(|b| b.set_next_kinematic_position(Pose::from_parts(position, rotation)))
            .is_some()
    }

    /// Teleports a bone.
    pub fn set_bone_pose(&mut self, id: BoneId, position: Vec3, rotation: Quat) -> bool {
        self.bone_body_mut(id)
            .map(|b| b.set_position(Pose::from_parts(position, rotation), true))
            .is_some()
    }

    pub fn set_bone_velocity(&mut self, id: BoneId, linear: Vec3, angular: Vec3) -> bool {
        self.bone_body_mut(id)
            .map(|b| {
                b.set_linvel(linear, true);
                b.set_angvel(angular, true);
            })
            .is_some()
    }

    /// An impulse (N·s) at a world-space point.
    pub fn apply_bone_impulse(&mut self, id: BoneId, impulse: Vec3, point: Vec3) -> bool {
        self.bone_body_mut(id)
            .map(|b| b.apply_impulse_at_point(impulse, point, true))
            .is_some()
    }

    /// A torque (N·m) during the next step.
    pub fn add_bone_torque(&mut self, id: BoneId, torque: Vec3) -> bool {
        self.pushed.push(id.0);
        self.bone_body_mut(id)
            .map(|b| b.add_torque(torque, true))
            .is_some()
    }

    /// A force (N) through the center of mass during the next step.
    pub fn add_bone_force(&mut self, id: BoneId, force: Vec3) -> bool {
        self.pushed.push(id.0);
        self.bone_body_mut(id)
            .map(|b| b.add_force(force, true))
            .is_some()
    }

    /// How far apart a bone joint's two anchors are (meters): the solver's error.
    pub fn bone_joint_error(&self, id: BoneJointId) -> Option<f32> {
        let joint = self.world.impulse_joints.get(id.0)?;
        let pose1 = self.world.bodies.get(joint.body1())?.position();
        let pose2 = self.world.bodies.get(joint.body2())?.position();
        let anchor1 = (*pose1 * joint.data.local_frame1).translation;
        let anchor2 = (*pose2 * joint.data.local_frame2).translation;
        Some(anchor1.distance(anchor2))
    }

    /// The bone a collider belongs to, for a hit or contact that named the entity.
    pub(crate) fn bone_of_collider(&self, collider: ColliderHandle) -> Option<u16> {
        self.bone_by_collider.get(&collider).copied()
    }
}
