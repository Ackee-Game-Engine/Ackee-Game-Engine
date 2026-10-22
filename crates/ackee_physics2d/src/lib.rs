//! 2D physics (Phase 58b): rapier2d behind the same component model as 3D, chosen per scene
//! (`environment.physics_2d`) so 3D games are untouched.
//!
//! Bodies, colliders, joints and characters are components ([`RigidBody2d`],
//! [`Collider2d`], [`Joint2d`], [`Character2d`]) on entities whose transforms are in the
//! world's XY plane; [`Physics2d`] creates their rapier objects as they appear, steps them,
//! and writes x, y and the angle about z back. A tilemap's outline is a set of fixed chains
//! ([`Physics2d::set_static_chains`]).
//!
//! Everything is in entity order, so the same scene and the same input step to the same bits
//! ([`Physics2d::world_hash`]), in C++ and Rust alike since physics runs in the host; the
//! `deterministic` feature makes it the same across machines as 3D's does.

use std::collections::HashMap;

pub use ackee_2d::physics::{
    Body2dDesc, Body2dKind, Character2dDesc, Collider2dDesc, Joint2dDesc, Joint2dKind,
    Physics2dSettings, Shape2dDesc,
};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_scene::Transform;
use ackee_scene::hierarchy::{set_world_transform, world_transform};
use rapier2d::control::{CharacterAutostep, CharacterLength, KinematicCharacterController};
use rapier2d::prelude::*;

/// Whether this build uses cross-platform deterministic floating point.
pub const DETERMINISTIC: bool = cfg!(feature = "deterministic");

/// The most collision layers, as in 3D.
pub const MAX_LAYERS: usize = 32;

/// A 2D rigid body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RigidBody2d(pub Body2dDesc);
impl Component for RigidBody2d {}

/// A 2D collider. Without a [`RigidBody2d`] on the same entity it is fixed where the entity
/// is.
#[derive(Debug, Clone, PartialEq)]
pub struct Collider2d(pub Collider2dDesc);
impl Component for Collider2d {}

/// A joint from this entity's body to `other`'s, or to the world.
#[derive(Debug, Clone, PartialEq)]
pub struct Joint2d {
    pub desc: Joint2dDesc,
    pub other: Option<Entity>,
}
impl Component for Joint2d {}

/// A character gameplay moves with [`Physics2d::move_character`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Character2d {
    pub desc: Character2dDesc,
    pub grounded: bool,
}
impl Component for Character2d {}

/// The pose a transform puts a body at: x, y and the angle about z.
fn pose_of(transform: &Transform) -> (f32, f32, f32) {
    let (axis, angle) = transform.rotation.to_axis_angle();
    let angle = if axis.z < 0.0 { -angle } else { angle };
    (transform.translation.x, transform.translation.y, angle)
}

fn rapier_pose((x, y, angle): (f32, f32, f32)) -> Pose {
    Pose::new(Vector::new(x, y), angle)
}

fn layer_groups(layers: &Layers2d, layer: &str) -> InteractionGroups {
    let index = layers.index(layer).unwrap_or(0);
    InteractionGroups::new(
        Group::from_bits_retain(1 << index),
        Group::from_bits_retain(layers.collides[index]),
        InteractionTestMode::And,
    )
}

/// The project's collision layers, as 3D's `CollisionLayers`: `default` first, and the pairs
/// that don't collide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layers2d {
    names: Vec<String>,
    collides: [u32; MAX_LAYERS],
}

impl Default for Layers2d {
    fn default() -> Self {
        Self {
            names: vec!["default".into()],
            collides: [u32::MAX; MAX_LAYERS],
        }
    }
}

impl Layers2d {
    pub fn new(names: &[String], ignore: &[[String; 2]]) -> Result<Self, String> {
        let mut layers = Self::default();
        for name in names {
            if name != "default" && !layers.names.contains(name) {
                layers.names.push(name.clone());
            }
        }
        if layers.names.len() > MAX_LAYERS {
            return Err(format!(
                "{} collision layers, but at most {MAX_LAYERS} fit",
                layers.names.len()
            ));
        }
        for [a, b] in ignore {
            let a = layers
                .index(a)
                .ok_or_else(|| format!("`{a}` isn't a collision layer"))?;
            let b = layers
                .index(b)
                .ok_or_else(|| format!("`{b}` isn't a collision layer"))?;
            layers.collides[a] &= !(1 << b);
            layers.collides[b] &= !(1 << a);
        }
        Ok(layers)
    }

    pub fn index(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name)
    }
}

#[derive(Debug, Clone)]
struct Record {
    body: RigidBodyHandle,
    collider: Option<ColliderHandle>,
    body_desc: Option<Body2dDesc>,
    collider_desc: Option<Collider2dDesc>,
    /// The pose last written to or read from the transform.
    synced: (f32, f32, f32),
}

#[derive(Debug, Clone)]
struct JointRecord {
    handle: ImpulseJointHandle,
    desc: Joint2dDesc,
    other: Option<Entity>,
}

/// A ray's first hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit2d {
    /// The entity hit: for a static chain, the entity that owns it (a tilemap).
    pub entity: Option<Entity>,
    pub point: [f32; 2],
    pub normal: [f32; 2],
    pub distance: f32,
}

/// What a character's move did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Move2d {
    pub translation: [f32; 2],
    pub grounded: bool,
}

/// The 2D simulation of a scene.
pub struct Physics2d {
    world: PhysicsWorld,
    records: HashMap<Entity, Record>,
    joints: HashMap<Entity, JointRecord>,
    by_collider: HashMap<ColliderHandle, Entity>,
    statics: HashMap<Entity, (RigidBodyHandle, Vec<ColliderHandle>)>,
    world_anchor: RigidBodyHandle,
    layers: Layers2d,
}

impl std::fmt::Debug for Physics2d {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Physics2d")
            .field("bodies", &self.records.len())
            .finish_non_exhaustive()
    }
}

impl Default for Physics2d {
    fn default() -> Self {
        Self::new(Physics2dSettings::default())
    }
}

/// A copy of the simulation, for rollback and replays.
#[derive(Clone)]
pub struct Physics2dSnapshot {
    integration_parameters: IntegrationParameters,
    islands: IslandManager,
    broad_phase: BroadPhaseBvh,
    narrow_phase: NarrowPhase,
    bodies: RigidBodySet,
    colliders: ColliderSet,
    impulse_joints: ImpulseJointSet,
    multibody_joints: MultibodyJointSet,
    records: HashMap<Entity, Record>,
    joints: HashMap<Entity, JointRecord>,
    by_collider: HashMap<ColliderHandle, Entity>,
    statics: HashMap<Entity, (RigidBodyHandle, Vec<ColliderHandle>)>,
    transforms: Vec<(Entity, Transform)>,
}

impl std::fmt::Debug for Physics2dSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Physics2dSnapshot")
            .field("bodies", &self.records.len())
            .finish_non_exhaustive()
    }
}

impl Physics2d {
    pub fn new(settings: Physics2dSettings) -> Self {
        let mut world = PhysicsWorld::new();
        world.gravity = Vector::new(settings.gravity[0], settings.gravity[1]);
        let world_anchor = world.insert_body(RigidBodyBuilder::fixed());
        Self {
            world,
            records: HashMap::new(),
            joints: HashMap::new(),
            by_collider: HashMap::new(),
            statics: HashMap::new(),
            world_anchor,
            layers: Layers2d::default(),
        }
    }

    pub fn set_layers(&mut self, layers: Layers2d) {
        self.layers = layers;
        let groups: Vec<(ColliderHandle, InteractionGroups)> = self
            .records
            .values()
            .filter_map(|r| {
                Some((
                    r.collider?,
                    layer_groups(&self.layers, &r.collider_desc.as_ref()?.layer),
                ))
            })
            .collect();
        for (handle, groups) in groups {
            if let Some(collider) = self.world.colliders.get_mut(handle) {
                collider.set_collision_groups(groups);
            }
        }
    }

    pub fn gravity(&self) -> [f32; 2] {
        [self.world.gravity.x, self.world.gravity.y]
    }

    pub fn set_gravity(&mut self, gravity: [f32; 2]) {
        self.world.gravity = Vector::new(gravity[0], gravity[1]);
    }

    /// How many bodies are simulated (static chains aside).
    pub fn body_count(&self) -> usize {
        self.records.len()
    }

    fn sorted_entities(&self) -> Vec<Entity> {
        let mut entities: Vec<Entity> = self.records.keys().copied().collect();
        entities.sort_by_key(|e| e.to_bits());
        entities
    }

    fn build_body(desc: Option<&Body2dDesc>, pose: Pose) -> RigidBody {
        let Some(desc) = desc else {
            return RigidBodyBuilder::fixed().pose(pose).build();
        };
        let builder = match desc.kind {
            Body2dKind::Dynamic => RigidBodyBuilder::dynamic(),
            Body2dKind::Fixed => RigidBodyBuilder::fixed(),
            Body2dKind::Kinematic => RigidBodyBuilder::kinematic_position_based(),
        };
        let mut builder = builder
            .pose(pose)
            .linvel(Vector::new(
                desc.linear_velocity[0],
                desc.linear_velocity[1],
            ))
            .angvel(desc.angular_velocity)
            .linear_damping(desc.linear_damping)
            .angular_damping(desc.angular_damping)
            .gravity_scale(desc.gravity_scale)
            .ccd_enabled(desc.ccd);
        if desc.lock_rotation {
            builder = builder.lock_rotations();
        }
        builder.build()
    }

    fn build_collider(&self, desc: &Collider2dDesc, mass: Option<f32>) -> Option<Collider> {
        let builder = match &desc.shape {
            Shape2dDesc::Box { half_extents } => {
                ColliderBuilder::cuboid(half_extents[0].max(1e-4), half_extents[1].max(1e-4))
            }
            Shape2dDesc::Circle { radius } => ColliderBuilder::ball(radius.max(1e-4)),
            Shape2dDesc::Capsule {
                half_height,
                radius,
            } => ColliderBuilder::capsule_y(half_height.max(0.0), radius.max(1e-4)),
            Shape2dDesc::Polygon { points } => {
                let points: Vec<Vector> = points.iter().map(|p| Vector::new(p[0], p[1])).collect();
                ColliderBuilder::convex_hull(&points)?
            }
            Shape2dDesc::Chain { points, closed } => chain_collider(points, *closed)?,
        };
        let builder = builder
            .friction(desc.friction)
            .restitution(desc.restitution)
            .sensor(desc.sensor)
            .collision_groups(layer_groups(&self.layers, &desc.layer))
            .active_events(ActiveEvents::COLLISION_EVENTS);
        Some(match mass {
            Some(mass) => builder.mass(mass).build(),
            None => builder.density(desc.density).build(),
        })
    }

    fn remove_record(&mut self, entity: Entity) {
        if let Some(record) = self.records.remove(&entity) {
            if let Some(collider) = record.collider {
                self.by_collider.remove(&collider);
            }
            self.world.remove_body(record.body);
        }
    }

    /// Creates, rebuilds and removes rapier objects to match the components, and moves bodies
    /// whose transforms gameplay changed.
    pub fn sync(&mut self, world: &mut World) {
        let mut present: Vec<(Entity, Option<Body2dDesc>, Option<Collider2dDesc>)> = world
            .query_ref::<(Entity, Option<&RigidBody2d>, Option<&Collider2d>)>()
            .filter(|(_, body, collider)| body.is_some() || collider.is_some())
            .map(|(entity, body, collider)| {
                (entity, body.map(|b| b.0), collider.map(|c| c.0.clone()))
            })
            .collect();
        present.sort_by_key(|(e, ..)| e.to_bits());
        let gone: Vec<Entity> = self
            .sorted_entities()
            .into_iter()
            .filter(|e| {
                present
                    .binary_search_by_key(&e.to_bits(), |(p, ..)| p.to_bits())
                    .is_err()
            })
            .collect();
        for entity in gone {
            self.remove_record(entity);
        }
        for (entity, body_desc, collider_desc) in present {
            let Some(transform) = world_transform(world, entity) else {
                continue;
            };
            let pose = pose_of(&transform);
            let rebuild = self
                .records
                .get(&entity)
                .is_none_or(|r| r.body_desc != body_desc || r.collider_desc != collider_desc);
            if rebuild {
                // A rebuilt body keeps the velocity it had.
                let velocity = self
                    .records
                    .get(&entity)
                    .and_then(|r| self.world.bodies.get(r.body))
                    .map(|b| (b.linvel(), b.angvel()));
                self.remove_record(entity);
                let mut body = Self::build_body(body_desc.as_ref(), rapier_pose(pose));
                if let Some((linvel, angvel)) = velocity {
                    body.set_linvel(linvel, false);
                    body.set_angvel(angvel, false);
                }
                let handle = self.world.insert_body(body);
                let collider = collider_desc.as_ref().and_then(|desc| {
                    let collider = self.build_collider(desc, body_desc.and_then(|b| b.mass))?;
                    Some(self.world.insert_collider(collider, Some(handle)))
                });
                if let Some(collider) = collider {
                    self.by_collider.insert(collider, entity);
                }
                self.records.insert(
                    entity,
                    Record {
                        body: handle,
                        collider,
                        body_desc,
                        collider_desc,
                        synced: pose,
                    },
                );
                continue;
            }
            let record = self.records.get_mut(&entity).expect("checked above");
            let Some(body) = self.world.bodies.get_mut(record.body) else {
                continue;
            };
            match record.body_desc.map(|d| d.kind) {
                Some(Body2dKind::Kinematic) => body.set_next_kinematic_position(rapier_pose(pose)),
                _ if pose != record.synced => body.set_position(rapier_pose(pose), true),
                _ => {}
            }
            record.synced = pose;
        }
        self.sync_joints(world);
    }

    fn sync_joints(&mut self, world: &World) {
        let mut present: Vec<(Entity, Joint2d)> = world
            .query_ref::<(Entity, &Joint2d)>()
            .map(|(e, j)| (e, j.clone()))
            .collect();
        present.sort_by_key(|(e, _)| e.to_bits());
        let stale: Vec<Entity> = self
            .joints
            .iter()
            .filter(|(e, record)| {
                !present
                    .iter()
                    .any(|(p, j)| p == *e && j.desc == record.desc && j.other == record.other)
            })
            .map(|(e, _)| *e)
            .collect();
        for entity in stale {
            if let Some(record) = self.joints.remove(&entity) {
                self.world.remove_impulse_joint(record.handle);
            }
        }
        for (entity, joint) in present {
            if self.joints.contains_key(&entity) {
                continue;
            }
            let Some(body1) = self.records.get(&entity).map(|r| r.body) else {
                continue;
            };
            let body2 = match joint.other {
                Some(other) => match self.records.get(&other) {
                    Some(r) => r.body,
                    None => continue,
                },
                None => self.world_anchor,
            };
            let (Some(b1), Some(b2)) = (self.world.bodies.get(body1), self.world.bodies.get(body2))
            else {
                continue;
            };
            let anchor1 = Vector::new(joint.desc.anchor[0], joint.desc.anchor[1]);
            let anchor2 = match joint.desc.other_anchor {
                Some(a) => Vector::new(a[0], a[1]),
                None => b2
                    .position()
                    .inverse_transform_point(b1.position().transform_point(anchor1)),
            };
            let generic: GenericJoint = match joint.desc.kind {
                Joint2dKind::Fixed => FixedJointBuilder::new()
                    .local_anchor1(anchor1)
                    .local_anchor2(anchor2)
                    .into(),
                Joint2dKind::Revolute => {
                    let mut builder = RevoluteJointBuilder::new()
                        .local_anchor1(anchor1)
                        .local_anchor2(anchor2);
                    if let Some(limits) = joint.desc.limits {
                        builder = builder.limits(limits);
                    }
                    builder.into()
                }
                Joint2dKind::Prismatic => {
                    let axis =
                        Vector::new(joint.desc.axis[0], joint.desc.axis[1]).normalize_or(Vector::X);
                    let mut builder = PrismaticJointBuilder::new(axis)
                        .local_anchor1(anchor1)
                        .local_anchor2(anchor2);
                    if let Some(limits) = joint.desc.limits {
                        builder = builder.limits(limits);
                    }
                    builder.into()
                }
            };
            let handle = self.world.insert_impulse_joint(body1, body2, generic);
            self.joints.insert(
                entity,
                JointRecord {
                    handle,
                    desc: joint.desc,
                    other: joint.other,
                },
            );
        }
    }

    /// One step of `dt` seconds: sync, simulate, and write the moved bodies back.
    pub fn step(&mut self, world: &mut World, dt: f32) {
        ackee_core::profile_scope!("physics2d::step");
        self.sync(world);
        self.world.integration_parameters.dt = dt;
        self.world.step();
        for entity in self.sorted_entities() {
            let record = &self.records[&entity];
            if record.body_desc.map(|d| d.kind) != Some(Body2dKind::Dynamic) {
                continue;
            }
            let Some(body) = self.world.bodies.get(record.body) else {
                continue;
            };
            let pose = (
                body.translation().x,
                body.translation().y,
                body.rotation().angle(),
            );
            if let Some(mut transform) = world_transform(world, entity) {
                transform.translation = Vec3::new(pose.0, pose.1, transform.translation.z);
                transform.rotation = Quat::from_rotation_z(pose.2);
                set_world_transform(world, entity, transform);
                // What the transform now holds, so the next sync sees no teleport.
                let synced = pose_of(&transform);
                if let Some(record) = self.records.get_mut(&entity) {
                    record.synced = synced;
                }
            }
        }
    }

    /// Replaces the fixed chains owned by `owner` (a tilemap's outline, in world units).
    pub fn set_static_chains(&mut self, owner: Entity, chains: &[Vec<[f32; 2]>]) {
        if let Some((body, colliders)) = self.statics.remove(&owner) {
            for collider in colliders {
                self.by_collider.remove(&collider);
            }
            self.world.remove_body(body);
        }
        if chains.is_empty() {
            return;
        }
        let body = self.world.insert_body(RigidBodyBuilder::fixed());
        let groups = layer_groups(&self.layers, "default");
        let colliders: Vec<ColliderHandle> = chains
            .iter()
            .filter_map(|chain| chain_collider(chain, true))
            .map(|builder| {
                self.world
                    .insert_collider(builder.collision_groups(groups).build(), Some(body))
            })
            .collect();
        // A ray or an overlap that meets the outline answers with its owner.
        for &collider in &colliders {
            self.by_collider.insert(collider, owner);
        }
        self.statics.insert(owner, (body, colliders));
    }

    /// A body's velocity, linear and angular.
    pub fn velocity(&self, entity: Entity) -> Option<([f32; 2], f32)> {
        let body = self.world.bodies.get(self.records.get(&entity)?.body)?;
        Some(([body.linvel().x, body.linvel().y], body.angvel()))
    }

    pub fn set_velocity(&mut self, entity: Entity, linear: [f32; 2], angular: f32) {
        if let Some(body) = self
            .records
            .get(&entity)
            .and_then(|r| self.world.bodies.get_mut(r.body))
        {
            body.set_linvel(Vector::new(linear[0], linear[1]), true);
            body.set_angvel(angular, true);
        }
    }

    pub fn apply_impulse(&mut self, entity: Entity, impulse: [f32; 2]) {
        if let Some(body) = self
            .records
            .get(&entity)
            .and_then(|r| self.world.bodies.get_mut(r.body))
        {
            body.apply_impulse(Vector::new(impulse[0], impulse[1]), true);
        }
    }

    /// The first thing a ray hits within `max` metres, skipping `exclude`'s body.
    pub fn raycast(
        &self,
        origin: [f32; 2],
        direction: [f32; 2],
        max: f32,
        exclude: Option<Entity>,
    ) -> Option<RayHit2d> {
        let direction = Vector::new(direction[0], direction[1]).normalize_or_zero();
        if direction == Vector::ZERO {
            return None;
        }
        let ray = Ray::new(Vector::new(origin[0], origin[1]), direction);
        let mut filter = QueryFilter::default().exclude_sensors();
        if let Some(body) = exclude.and_then(|e| self.records.get(&e)).map(|r| r.body) {
            filter = filter.exclude_rigid_body(body);
        }
        let (collider, hit) = self
            .world
            .cast_ray_and_get_normal(&ray, max, true, filter)?;
        let point = ray.point_at(hit.time_of_impact);
        Some(RayHit2d {
            entity: self.by_collider.get(&collider).copied(),
            point: [point.x, point.y],
            normal: [hit.normal.x, hit.normal.y],
            distance: hit.time_of_impact,
        })
    }

    /// The entities whose colliders touch or overlap `entity`'s, in entity order.
    pub fn overlaps(&self, entity: Entity) -> Vec<Entity> {
        let Some(collider) = self.records.get(&entity).and_then(|r| r.collider) else {
            return Vec::new();
        };
        let mut out: Vec<Entity> = self
            .world
            .intersection_pairs_with(collider)
            .filter(|(.., intersecting)| *intersecting)
            .map(|(a, _, b, _, _)| if a == collider { b } else { a })
            .chain(
                self.world
                    .contact_pairs_with(collider)
                    .filter(|pair| pair.has_any_active_contact())
                    .map(|pair| {
                        if pair.collider1 == collider {
                            pair.collider2
                        } else {
                            pair.collider1
                        }
                    }),
            )
            .filter_map(|c| self.by_collider.get(&c).copied())
            .collect();
        out.sort_by_key(|e| e.to_bits());
        out.dedup();
        out
    }

    /// Moves a [`Character2d`] by `desired` metres against the world, sliding along what it
    /// meets, and records whether it stands on something.
    pub fn move_character(
        &mut self,
        world: &mut World,
        entity: Entity,
        desired: [f32; 2],
        dt: f32,
    ) -> Option<Move2d> {
        self.sync(world);
        let record = self.records.get(&entity)?;
        let collider = record.collider?;
        let body = record.body;
        let desc = world.get::<Character2d>(entity)?.desc;
        let mut transform = world_transform(world, entity)?;
        let shape = self.world.colliders.get(collider)?.shared_shape().clone();
        let groups = self.world.colliders.get(collider)?.collision_groups();
        let controller = KinematicCharacterController {
            max_slope_climb_angle: desc.max_slope_degrees.to_radians(),
            min_slope_slide_angle: desc.max_slope_degrees.to_radians(),
            autostep: (desc.step_height > 0.0).then_some(CharacterAutostep {
                max_height: CharacterLength::Absolute(desc.step_height),
                min_width: CharacterLength::Absolute(0.1),
                include_dynamic_bodies: false,
            }),
            snap_to_ground: (desc.snap_to_ground > 0.0)
                .then_some(CharacterLength::Absolute(desc.snap_to_ground)),
            ..Default::default()
        };
        let filter = QueryFilter::default()
            .exclude_rigid_body(body)
            .exclude_sensors()
            .groups(groups);
        let pose = rapier_pose(pose_of(&transform));
        let movement = {
            let queries = self.world.query_pipeline_with_filter(filter);
            controller.move_shape(
                dt,
                &queries,
                &*shape,
                &pose,
                Vector::new(desired[0], desired[1]),
                |_| {},
            )
        };
        transform.translation.x += movement.translation.x;
        transform.translation.y += movement.translation.y;
        set_world_transform(world, entity, transform);
        if let Some(character) = world.get_mut::<Character2d>(entity) {
            character.grounded = movement.grounded;
        }
        let pose = pose_of(&transform);
        if let Some(record) = self.records.get_mut(&entity)
            && let Some(rapier_body) = self.world.bodies.get_mut(record.body)
        {
            match record.body_desc.map(|d| d.kind) {
                Some(Body2dKind::Kinematic) => {
                    rapier_body.set_next_kinematic_position(rapier_pose(pose))
                }
                _ => rapier_body.set_position(rapier_pose(pose), true),
            }
            record.synced = pose;
        }
        Some(Move2d {
            translation: [movement.translation.x, movement.translation.y],
            grounded: movement.grounded,
        })
    }

    /// A hash of every body's position, rotation and velocities, in entity order: the same
    /// bits mean the same simulation.
    pub fn world_hash(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |bytes: &[u8]| {
            for &b in bytes {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        for entity in self.sorted_entities() {
            let Some(body) = self.world.bodies.get(self.records[&entity].body) else {
                continue;
            };
            eat(&entity.to_bits().to_le_bytes());
            let rotation = body.rotation();
            for v in [
                body.translation().x,
                body.translation().y,
                rotation.cos(),
                rotation.sin(),
                body.linvel().x,
                body.linvel().y,
                body.angvel(),
            ] {
                eat(&v.to_bits().to_le_bytes());
            }
        }
        hash
    }

    /// Copies the simulation and the simulated entities' transforms.
    pub fn snapshot(&self, world: &World) -> Physics2dSnapshot {
        let mut transforms: Vec<(Entity, Transform)> = self
            .records
            .keys()
            .filter_map(|&e| Some((e, *world.get::<Transform>(e)?)))
            .collect();
        transforms.sort_by_key(|(e, _)| e.to_bits());
        let w = &self.world;
        Physics2dSnapshot {
            integration_parameters: w.integration_parameters,
            islands: w.islands.clone(),
            broad_phase: w.broad_phase.clone(),
            narrow_phase: w.narrow_phase.clone(),
            bodies: w.bodies.clone(),
            colliders: w.colliders.clone(),
            impulse_joints: w.impulse_joints.clone(),
            multibody_joints: w.multibody_joints.clone(),
            records: self.records.clone(),
            joints: self.joints.clone(),
            by_collider: self.by_collider.clone(),
            statics: self.statics.clone(),
            transforms,
        }
    }

    /// Rewinds to a snapshot and puts the transforms back.
    pub fn restore(&mut self, world: &mut World, snapshot: &Physics2dSnapshot) {
        let s = snapshot.clone();
        self.world.integration_parameters = s.integration_parameters;
        self.world.islands = s.islands;
        self.world.broad_phase = s.broad_phase;
        self.world.narrow_phase = s.narrow_phase;
        self.world.bodies = s.bodies;
        self.world.colliders = s.colliders;
        self.world.impulse_joints = s.impulse_joints;
        self.world.multibody_joints = s.multibody_joints;
        self.records = s.records;
        self.joints = s.joints;
        self.by_collider = s.by_collider;
        self.statics = s.statics;
        for (entity, transform) in s.transforms {
            if let Some(t) = world.get_mut::<Transform>(entity) {
                *t = transform;
            }
        }
    }
}

/// A polyline collider through `points`, closed back to the first when asked.
fn chain_collider(points: &[[f32; 2]], closed: bool) -> Option<ColliderBuilder> {
    if points.len() < 2 {
        return None;
    }
    let vertices: Vec<Vector> = points.iter().map(|p| Vector::new(p[0], p[1])).collect();
    let n = vertices.len() as u32;
    let segments = if closed { n } else { n - 1 };
    let indices: Vec<[u32; 2]> = (0..segments).map(|i| [i, (i + 1) % n]).collect();
    Some(ColliderBuilder::polyline(vertices, Some(indices)))
}
