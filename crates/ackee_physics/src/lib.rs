//! Physics (rapier3d): rigid bodies, colliders, a kinematic character controller,
//! raycasts and sensor overlaps, synchronized with the ECS.
//!
//! Add [`RigidBody`], [`Collider`] and optionally [`CharacterController`] components
//! to entities with a `Transform`; [`Physics::step`] creates the matching rapier
//! objects, simulates in fixed steps and writes dynamic bodies back to `Transform`.
//! Collider sizes are absolute (not scaled by the transform).
//!
//! Bodies simulate in world space. An entity with a parent is placed from its world
//! transform and written back as the local transform that puts it at the simulated pose.

use std::collections::HashMap;
use std::time::Duration;

use ackee_core::FixedTimestep;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_scene::Transform;
pub use ackee_scene::format::{
    BodyKind, CharacterControllerDesc, ColliderDesc, RigidBodyDesc, ShapeDesc,
};
use ackee_scene::hierarchy::{Parent, set_world_transform, world_transform};
use rapier3d::control::{CharacterAutostep, CharacterLength, KinematicCharacterController};
use rapier3d::prelude::*;

/// A rigid body. `kind` decides whether it is simulated, static or moved by code.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RigidBody(pub RigidBodyDesc);

impl Component for RigidBody {}

/// A collision shape. Without a `RigidBody`, the entity becomes a fixed body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Collider(pub ColliderDesc);

impl Component for Collider {}

/// Makes the entity a kinematic character moved with [`Physics::move_character`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterController {
    pub desc: CharacterControllerDesc,
    /// Whether the last move ended on the ground.
    pub grounded: bool,
}

impl Component for CharacterController {}

/// Result of a character move.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterMove {
    /// The translation actually applied.
    pub translation: Vec3,
    pub grounded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit {
    pub entity: Entity,
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
}

/// A contact or sensor overlap that started or stopped during the last step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContactEvent {
    pub a: Entity,
    pub b: Entity,
    pub started: bool,
    pub sensor: bool,
}

struct BodyRecord {
    body: RigidBodyHandle,
    collider: Option<ColliderHandle>,
    /// Transform as of the last sync, to detect teleports made by gameplay code.
    synced: Transform,
}

/// The physics simulation. Store it as a world resource.
pub struct Physics {
    world: PhysicsWorld,
    records: HashMap<Entity, BodyRecord>,
    entity_by_collider: HashMap<ColliderHandle, Entity>,
    fixed: FixedTimestep,
    events: Vec<ContactEvent>,
}

impl std::fmt::Debug for Physics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Physics")
            .field("bodies", &self.records.len())
            .field("gravity", &self.world.gravity)
            .finish_non_exhaustive()
    }
}

impl Default for Physics {
    fn default() -> Self {
        Self::new(
            Vec3::new(0.0, -9.81, 0.0),
            Duration::from_secs_f64(1.0 / 60.0),
        )
    }
}

impl Physics {
    pub fn new(gravity: Vec3, fixed_step: Duration) -> Self {
        let mut world = PhysicsWorld::new();
        world.gravity = gravity;
        world.integration_parameters.dt = fixed_step.as_secs_f32();
        Self {
            world,
            records: HashMap::new(),
            entity_by_collider: HashMap::new(),
            fixed: FixedTimestep::new(fixed_step),
            events: Vec::new(),
        }
    }

    pub fn gravity(&self) -> Vec3 {
        self.world.gravity
    }

    pub fn set_gravity(&mut self, gravity: Vec3) {
        self.world.gravity = gravity;
    }

    pub fn body_count(&self) -> usize {
        self.records.len()
    }

    /// Contact and sensor events from the steps run since [`Physics::begin_frame`] (or by
    /// the last [`Physics::step`]).
    pub fn events(&self) -> &[ContactEvent] {
        &self.events
    }

    /// Length of one simulation step.
    pub fn fixed_step(&self) -> Duration {
        self.fixed.step()
    }

    /// Advances the simulation by `delta` (in fixed steps), after syncing ECS changes.
    /// Returns the number of fixed steps taken.
    ///
    /// For code that drives physics itself. A schedule with a fixed-update stage calls
    /// [`Physics::begin_frame`] once per frame and [`Physics::step_fixed`] once per fixed
    /// step instead.
    pub fn step(&mut self, world: &mut World, delta: Duration) -> u32 {
        self.sync(world);
        self.events.clear();
        let steps = self.fixed.advance(delta);
        for _ in 0..steps {
            self.simulate();
        }
        self.write_back(world);
        steps
    }

    /// Starts a frame: forgets the previous frame's contact events.
    pub fn begin_frame(&mut self) {
        self.events.clear();
    }

    /// Runs exactly one simulation step: syncs ECS changes, steps, and writes poses back.
    /// Contact events accumulate until the next [`Physics::begin_frame`].
    pub fn step_fixed(&mut self, world: &mut World) {
        self.sync(world);
        self.simulate();
        self.write_back(world);
    }

    fn simulate(&mut self) {
        let (collision_send, collision_recv) = std::sync::mpsc::channel();
        let (force_send, _force_recv) = std::sync::mpsc::channel();
        let collector = ChannelEventCollector::new(collision_send, force_send);
        self.world.step_with_events(&(), &collector);
        while let Ok(event) = collision_recv.try_recv() {
            let (h1, h2, started, sensor) = match event {
                CollisionEvent::Started(a, b, flags) => {
                    (a, b, true, flags.contains(CollisionEventFlags::SENSOR))
                }
                CollisionEvent::Stopped(a, b, flags) => {
                    (a, b, false, flags.contains(CollisionEventFlags::SENSOR))
                }
            };
            if let (Some(&a), Some(&b)) = (
                self.entity_by_collider.get(&h1),
                self.entity_by_collider.get(&h2),
            ) {
                self.events.push(ContactEvent {
                    a,
                    b,
                    started,
                    sensor,
                });
            }
        }
    }

    /// Creates rapier objects for new physics entities, removes those of despawned
    /// entities, and applies transforms changed by gameplay code.
    pub fn sync(&mut self, world: &mut World) {
        let dead: Vec<Entity> = self
            .records
            .keys()
            .copied()
            .filter(|e| !world.is_alive(*e))
            .collect();
        for entity in dead {
            self.remove(entity);
        }

        type Candidate = (
            Entity,
            Transform,
            Option<RigidBody>,
            Collider,
            Option<CharacterController>,
        );
        let candidates: Vec<Candidate> = world
            .query_ref::<(
                Entity,
                &Transform,
                &Collider,
                Option<&RigidBody>,
                Option<&CharacterController>,
            )>()
            .filter(|(e, ..)| !self.records.contains_key(e))
            .map(|(e, t, c, rb, cc)| {
                let t = if world.has::<Parent>(e) {
                    world_transform(world, e).unwrap_or(*t)
                } else {
                    *t
                };
                (e, t, rb.copied(), *c, cc.copied())
            })
            .collect();
        for (entity, transform, body, collider, character) in candidates {
            self.insert(entity, &transform, body, collider, character.is_some());
        }

        // Teleports: a world transform that differs from what physics last wrote.
        for (entity, record) in &mut self.records {
            let Some(transform) = world_transform(world, *entity) else {
                continue;
            };
            if record.synced.translation == transform.translation
                && record.synced.rotation == transform.rotation
            {
                continue;
            }
            record.synced = transform;
            if let Some(body) = self.world.bodies.get_mut(record.body) {
                let pose = Pose::from_parts(transform.translation, transform.rotation);
                if body.is_kinematic() {
                    body.set_next_kinematic_position(pose);
                } else {
                    body.set_position(pose, true);
                }
            }
        }
    }

    fn insert(
        &mut self,
        entity: Entity,
        transform: &Transform,
        body: Option<RigidBody>,
        collider: Collider,
        character: bool,
    ) {
        let desc = body.map(|b| b.0).unwrap_or(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        });
        let builder = match (character, desc.kind) {
            (true, _) | (false, BodyKind::Kinematic) => {
                RigidBodyBuilder::kinematic_position_based()
            }
            (false, BodyKind::Dynamic) => RigidBodyBuilder::dynamic(),
            (false, BodyKind::Fixed) => RigidBodyBuilder::fixed(),
        };
        let mut builder = builder
            .pose(Pose::from_parts(transform.translation, transform.rotation))
            .linear_damping(desc.linear_damping)
            .angular_damping(desc.angular_damping)
            .linvel(Vec3::from(desc.linear_velocity))
            .angvel(Vec3::from(desc.angular_velocity))
            .user_data(u128::from(entity.to_bits()));
        if desc.lock_rotations || character {
            builder = builder.lock_rotations();
        }
        let body_handle = self.world.insert_body(builder);

        let c = collider.0;
        let shape = match c.shape {
            ShapeDesc::Cuboid {
                half_extents: [x, y, z],
            } => ColliderBuilder::cuboid(x, y, z),
            ShapeDesc::Ball { radius } => ColliderBuilder::ball(radius),
            ShapeDesc::Capsule {
                half_height,
                radius,
            } => ColliderBuilder::capsule_y(half_height, radius),
        };
        let mut collider_builder = shape
            .friction(c.friction)
            .restitution(c.restitution)
            .density(c.density)
            .sensor(c.sensor)
            .active_events(ActiveEvents::COLLISION_EVENTS)
            .user_data(u128::from(entity.to_bits()));
        if c.sensor || character {
            // Detect overlaps with kinematic characters and fixed geometry too.
            collider_builder = collider_builder.active_collision_types(ActiveCollisionTypes::all());
        }
        if let Some(mass) = desc.mass {
            collider_builder = collider_builder.mass(mass);
        }
        let collider_handle = self
            .world
            .insert_collider(collider_builder, Some(body_handle));
        self.entity_by_collider.insert(collider_handle, entity);
        self.records.insert(
            entity,
            BodyRecord {
                body: body_handle,
                collider: Some(collider_handle),
                synced: *transform,
            },
        );
    }

    fn remove(&mut self, entity: Entity) {
        if let Some(record) = self.records.remove(&entity) {
            if let Some(collider) = record.collider {
                self.entity_by_collider.remove(&collider);
            }
            self.world.remove_body(record.body);
        }
    }

    /// Removes every body (e.g. before loading another scene).
    pub fn clear(&mut self) {
        let entities: Vec<Entity> = self.records.keys().copied().collect();
        for entity in entities {
            self.remove(entity);
        }
        self.events.clear();
    }

    fn write_back(&mut self, world: &mut World) {
        for (entity, record) in &mut self.records {
            let Some(body) = self.world.bodies.get(record.body) else {
                continue;
            };
            if body.is_fixed() {
                continue;
            }
            let pose = body.position();
            if world.has::<Parent>(*entity) {
                let Some(mut target) = world_transform(world, *entity) else {
                    continue;
                };
                target.translation = pose.translation;
                target.rotation = pose.rotation;
                set_world_transform(world, *entity, target);
                record.synced = world_transform(world, *entity).unwrap_or(target);
            } else if let Some(transform) = world.get_mut::<Transform>(*entity) {
                transform.translation = pose.translation;
                transform.rotation = pose.rotation;
                record.synced = *transform;
            }
        }
    }

    // ----- Gameplay queries and commands ---------------------------------------------------

    pub fn linear_velocity(&self, entity: Entity) -> Option<Vec3> {
        self.body(entity).map(|b| b.linvel())
    }

    pub fn set_linear_velocity(&mut self, entity: Entity, velocity: Vec3) -> bool {
        self.body_mut(entity)
            .map(|b| b.set_linvel(velocity, true))
            .is_some()
    }

    pub fn apply_impulse(&mut self, entity: Entity, impulse: Vec3) -> bool {
        self.body_mut(entity)
            .map(|b| b.apply_impulse(impulse, true))
            .is_some()
    }

    fn body(&self, entity: Entity) -> Option<&rapier3d::dynamics::RigidBody> {
        self.world.bodies.get(self.records.get(&entity)?.body)
    }

    fn body_mut(&mut self, entity: Entity) -> Option<&mut rapier3d::dynamics::RigidBody> {
        self.world.bodies.get_mut(self.records.get(&entity)?.body)
    }

    /// Moves a character by `desired` (world units, not per second), sliding along walls,
    /// climbing small steps and pushing dynamic bodies. Updates its `Transform` immediately.
    pub fn move_character(
        &mut self,
        world: &mut World,
        entity: Entity,
        desired: Vec3,
        dt: f32,
    ) -> Option<CharacterMove> {
        self.sync(world);
        let record = self.records.get(&entity)?;
        let collider_handle = record.collider?;
        let body_handle = record.body;
        let controller_desc = world.get::<CharacterController>(entity)?.desc;
        let transform = world_transform(world, entity)?;
        let shape = self
            .world
            .colliders
            .get(collider_handle)?
            .shared_shape()
            .clone();

        let controller = KinematicCharacterController {
            max_slope_climb_angle: controller_desc.max_slope_degrees.to_radians(),
            min_slope_slide_angle: controller_desc.max_slope_degrees.to_radians(),
            autostep: (controller_desc.step_height > 0.0).then_some(CharacterAutostep {
                max_height: CharacterLength::Absolute(controller_desc.step_height),
                min_width: CharacterLength::Absolute(0.2),
                include_dynamic_bodies: false,
            }),
            snap_to_ground: (controller_desc.snap_to_ground > 0.0)
                .then_some(CharacterLength::Absolute(controller_desc.snap_to_ground)),
            ..Default::default()
        };
        let pose = Pose::from_parts(transform.translation, transform.rotation);
        let filter = QueryFilter::default()
            .exclude_rigid_body(body_handle)
            .exclude_sensors();
        let mut collisions = Vec::new();
        let movement = {
            let queries = self.world.query_pipeline_with_filter(filter);
            controller.move_shape(dt, &queries, &*shape, &pose, desired, |c| {
                collisions.push(c)
            })
        };

        if controller_desc.push_strength > 0.0 && !collisions.is_empty() {
            let mut queries = self.world.broad_phase.as_query_pipeline_mut(
                self.world.narrow_phase.query_dispatcher(),
                &mut self.world.bodies,
                &mut self.world.colliders,
                filter,
            );
            controller.solve_character_collision_impulses(
                dt,
                &mut queries,
                &*shape,
                controller_desc.push_strength * 70.0,
                &collisions,
            );
        }

        let new_translation = transform.translation + movement.translation;
        if let Some(body) = self.world.bodies.get_mut(body_handle) {
            body.set_next_kinematic_translation(new_translation);
        }
        let mut moved = transform;
        moved.translation = new_translation;
        if world.has::<Parent>(entity) {
            set_world_transform(world, entity, moved);
            if let Some(record) = self.records.get_mut(&entity) {
                record.synced = moved;
            }
        } else if let Some(t) = world.get_mut::<Transform>(entity) {
            t.translation = new_translation;
            let synced = *t;
            if let Some(record) = self.records.get_mut(&entity) {
                record.synced = synced;
            }
        }
        if let Some(cc) = world.get_mut::<CharacterController>(entity) {
            cc.grounded = movement.grounded;
        }
        Some(CharacterMove {
            translation: movement.translation,
            grounded: movement.grounded,
        })
    }

    /// Casts a ray and returns the closest hit (sensors are ignored).
    ///
    /// Bodies added since the last [`Physics::step`] are not hit until the next step.
    pub fn raycast(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        exclude: Option<Entity>,
    ) -> Option<RayHit> {
        let direction = direction.try_normalize()?;
        let ray = Ray::new(origin, direction);
        let mut filter = QueryFilter::default().exclude_sensors();
        if let Some(body) = exclude.and_then(|e| self.records.get(&e)).map(|r| r.body) {
            filter = filter.exclude_rigid_body(body);
        }
        let (handle, hit) = self
            .world
            .cast_ray_and_get_normal(&ray, max_distance, true, filter)?;
        Some(RayHit {
            entity: *self.entity_by_collider.get(&handle)?,
            distance: hit.time_of_impact,
            point: ray.point_at(hit.time_of_impact),
            normal: hit.normal,
        })
    }

    /// Entities whose colliders currently overlap this entity's sensor (or that this
    /// entity's collider overlaps as a sensor).
    pub fn overlapping(&self, entity: Entity) -> Vec<Entity> {
        let Some(collider) = self.records.get(&entity).and_then(|r| r.collider) else {
            return Vec::new();
        };
        self.world
            .intersection_pairs_with(collider)
            .filter(|(.., intersecting)| *intersecting)
            .filter_map(|(h1, _, h2, _, _)| {
                let other = if h1 == collider { h2 } else { h1 };
                self.entity_by_collider.get(&other).copied()
            })
            .collect()
    }
}

/// Rotation helper for tests and gameplay: yaw (radians) around +Y.
pub fn yaw(radians: f32) -> Quat {
    Quat::from_rotation_y(radians)
}
