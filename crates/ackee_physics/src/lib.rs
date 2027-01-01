//! Physics (rapier3d): rigid bodies, colliders, a kinematic character controller,
//! raycasts and sensor overlaps, synchronized with the ECS.
//!
//! Add [`RigidBody`], [`Collider`] and optionally [`CharacterController`] components
//! to entities with a `Transform`; [`Physics::step`] creates the matching rapier
//! objects, simulates in fixed steps and writes dynamic bodies back to `Transform`.
//! Primitive collider sizes are absolute (not scaled by the transform); mesh shapes
//! ([`ShapeDesc::ConvexHull`], [`ShapeDesc::TriMesh`]) take their triangles from a
//! [`ColliderMesh`] on the same entity, scaled by its world scale.
//!
//! Bodies simulate in world space. An entity with a parent is placed from its world
//! transform and written back as the local transform that puts it at the simulated pose.
//!
//! **Collision layers:** every collider is on a named layer ([`ColliderDesc::layer`]).
//! [`CollisionLayers`] lists up to 32 layers and which pairs don't collide; queries take a
//! [`LayerMask`] of the layers they hit.
//!
//! **Compound bodies:** an entity with a `Collider` but no `RigidBody`, below an entity with a
//! `RigidBody`, adds its shape to the nearest such ancestor's body at its offset from it. The
//! body's mass is the sum of its colliders' (unless it sets `mass`, which then applies to its
//! own collider), contacts and ray hits report the collider's entity, and the child moves with
//! its parent. A body entity needs no collider of its own.
//!
//! **Terrain:** [`Physics::insert_terrain_tile`] adds a terrain tile as a fixed height field
//! owned by the terrain entity, with the cells under its holes removed, and
//! [`Physics::remove_terrain_tile`] takes it out again (the engine keeps tiles near streaming
//! sources). Tiles go with their entity when it is despawned.
//!
//! [`Physics::snapshot`] and [`Physics::restore`] rewind the simulation, and
//! [`Physics::world_hash`] fingerprints it. Re-simulating from a snapshot gives bit-identical
//! results on the same build. With the `deterministic` feature (rapier's
//! `enhanced-determinism`), results are meant to match across platforms too.

mod bones;
mod debug_draw;
pub mod decomposition;
pub mod floating;
mod joints;
mod queries;
mod terrain;
pub mod vehicle;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ackee_core::FixedTimestep;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_scene::Transform;
pub use ackee_scene::format::{
    AxisLocks, AxisMode, BodyKind, CharacterControllerDesc, ColliderDesc, CombineRule,
    DEFAULT_LAYER, JointAxisDesc, JointDesc, JointKind, JointMotorDesc, JointSolver,
    MotorModelDesc, PhysicsMaterialDesc, RigidBodyDesc, ShapeDesc,
};
use ackee_scene::hierarchy::{Parent, set_world_transform, world_transform};
pub use bones::{BoneBodyDesc, BoneId, BoneJointDesc, BoneJointId};
pub use debug_draw::{PhysicsDebugLine, PhysicsDebugMode};
pub use decomposition::{DecompositionSettings, convex_decomposition};
pub use floating::{Floating, Swimmer, WaterBodyComponent, WaterQuery};
pub use joints::{Joint, JointBroken};
pub use queries::{Contact, ContactForceEvent, ContactPoint, PendingColliders, PointHit, ShapeHit};
use rapier3d::control::{CharacterAutostep, CharacterLength, KinematicCharacterController};
use rapier3d::prelude::*;

/// The turn a step takes in the engine's pool: held from before the step enters the pool
/// until it has left (see `Physics::simulate`).
static STEP_TURN: Mutex<()> = Mutex::new(());

thread_local! {
    /// Whether this thread is running a step. A worker that waits inside rapier can be given
    /// another world's step to run, and that step must not wait for a turn its own thread
    /// is holding below it.
    static IN_STEP: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread as running a step until dropped.
struct InStep(bool);

impl InStep {
    fn enter() -> Self {
        Self(IN_STEP.replace(true))
    }
}

impl Drop for InStep {
    fn drop(&mut self) {
        IN_STEP.set(self.0);
    }
}
pub use terrain::{TerrainSurface, TerrainTileShape, TreeCapsule};
pub use vehicle::{
    Condition, Surface, SurfaceMaterial, TyreDesc, Vehicle, VehicleDesc, VehicleEdit, VehicleHarm,
    VehicleImpact, VehicleInput, VehicleParts, VehicleState, WheelOver, WheelState,
};

/// Whether this build uses cross-platform deterministic floating point (the `deterministic`
/// cargo feature).
pub const DETERMINISTIC: bool = cfg!(feature = "deterministic");

/// A rigid body. `kind` decides whether it is simulated, static or moved by code.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RigidBody(pub RigidBodyDesc);

impl Component for RigidBody {}

/// What a body weighs with what is built on it, and where that is, in the entity's space (ABI 1.67):
/// in place of what its own collider would weigh. Colliders on its children weigh theirs besides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyMass {
    /// Kilograms, over 0.
    pub mass: f32,
    pub centre: Vec3,
}

impl Component for BodyMass {}

/// A collision shape. Without a `RigidBody` (on the entity or an ancestor), the entity becomes
/// a fixed body.
#[derive(Debug, Clone, PartialEq)]
pub struct Collider(pub ColliderDesc);

impl Component for Collider {}

/// The most collision layers a project can have.
pub const MAX_LAYERS: usize = 32;

/// A set of collision layers, one bit per layer (bit `i` is layer `i` of [`CollisionLayers`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayerMask(pub u32);

impl LayerMask {
    pub const ALL: Self = Self(u32::MAX);
    pub const NONE: Self = Self(0);

    pub fn contains(self, layer: usize) -> bool {
        layer < MAX_LAYERS && self.0 & (1 << layer) != 0
    }
}

/// A project's collision layers: their names, and for each layer the layers it collides with
/// (always symmetric). The first layer is `default`, where colliders go when they name no
/// layer or an unknown one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollisionLayers {
    names: Vec<String>,
    collides: [u32; MAX_LAYERS],
}

impl Default for CollisionLayers {
    /// Just `default`, colliding with everything.
    fn default() -> Self {
        Self {
            names: vec![DEFAULT_LAYER.to_owned()],
            collides: [u32::MAX; MAX_LAYERS],
        }
    }
}

impl CollisionLayers {
    /// Layers from their names and the pairs of layers that don't collide (a layer paired with
    /// itself ignores its own kind). `default` comes first even if `names` doesn't list it.
    pub fn new(names: &[String], ignore: &[[String; 2]]) -> Result<Self, String> {
        let mut layers = Self::default();
        for name in names {
            if name.trim().is_empty() {
                return Err("collision layer names can't be empty".into());
            }
            if name == DEFAULT_LAYER {
                continue;
            }
            if layers.names.contains(name) {
                return Err(format!("collision layer `{name}` is listed twice"));
            }
            layers.names.push(name.clone());
        }
        if layers.names.len() > MAX_LAYERS {
            return Err(format!(
                "{} collision layers, but at most {MAX_LAYERS} fit",
                layers.names.len()
            ));
        }
        for [a, b] in ignore {
            let index = |name: &str| {
                layers.index(name).ok_or_else(|| {
                    format!("`ignore` names `{name}`, which isn't a collision layer")
                })
            };
            let (a, b) = (index(a)?, index(b)?);
            layers.set_collides(a, b, false);
        }
        Ok(layers)
    }

    /// Layer names, in bit order.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn index(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name)
    }

    /// Whether colliders on the two layers collide.
    pub fn collides(&self, a: usize, b: usize) -> bool {
        a < MAX_LAYERS && b < MAX_LAYERS && self.collides[a] & (1 << b) != 0
    }

    pub fn set_collides(&mut self, a: usize, b: usize, collide: bool) {
        if a >= MAX_LAYERS || b >= MAX_LAYERS {
            return;
        }
        for (row, column) in [(a, b), (b, a)] {
            if collide {
                self.collides[row] |= 1 << column;
            } else {
                self.collides[row] &= !(1 << column);
            }
        }
    }

    /// The pairs of named layers that don't collide, each once (`[a, b]` with `a <= b`).
    pub fn ignored_pairs(&self) -> Vec<[String; 2]> {
        let mut pairs = Vec::new();
        for a in 0..self.names.len() {
            for b in a..self.names.len() {
                if !self.collides(a, b) {
                    pairs.push([self.names[a].clone(), self.names[b].clone()]);
                }
            }
        }
        pairs
    }

    /// The layers named, skipping unknown names.
    pub fn mask(&self, names: &[&str]) -> LayerMask {
        LayerMask(
            names
                .iter()
                .filter_map(|n| self.index(n))
                .fold(0, |mask, i| mask | (1 << i)),
        )
    }

    /// The named layers a layer collides with.
    pub fn collision_mask(&self, layer: usize) -> LayerMask {
        let named = if self.names.len() >= MAX_LAYERS {
            u32::MAX
        } else {
            (1 << self.names.len()) - 1
        };
        LayerMask(self.collides.get(layer).copied().unwrap_or(0) & named)
    }

    fn groups(&self, layer: usize) -> InteractionGroups {
        InteractionGroups::new(
            Group::from_bits_retain(1 << layer),
            Group::from_bits_retain(self.collides[layer]),
            InteractionTestMode::And,
        )
    }
}

/// The geometry of a mesh collider shape, in the mesh's own units. The game loads it from the
/// shape's glTF file; physics waits for it before creating the collider.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MeshGeometry {
    pub vertices: Vec<Vec3>,
    /// Triangles, for [`ShapeDesc::TriMesh`]. Convex hulls only need the points.
    pub indices: Vec<[u32; 3]>,
}

/// The geometry for the entity's [`ShapeDesc::ConvexHull`] or [`ShapeDesc::TriMesh`] collider.
#[derive(Debug, Clone, PartialEq)]
pub struct ColliderMesh(pub Arc<MeshGeometry>);

impl Component for ColliderMesh {}

/// The corners of the convex hull of `points` (empty when they are all on a plane or fewer
/// than four), as the cooker stores it for [`ShapeDesc::ConvexHull`] colliders.
pub fn convex_hull(points: &[Vec3]) -> Vec<Vec3> {
    if points.len() < 4 {
        return Vec::new();
    }
    let (vertices, _) = rapier3d::parry::transformation::convex_hull(points);
    if has_volume(&vertices) {
        vertices
    } else {
        Vec::new()
    }
}

/// The convex hull of `points` as triangles (vertices and indices), for tools that need its
/// faces rather than its corners -- navigation bakes one for every [`ShapeDesc::ConvexHull`]
/// collider. Empty when the points span no volume.
pub fn convex_hull_triangles(points: &[Vec3]) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    if points.len() < 4 {
        return (Vec::new(), Vec::new());
    }
    let (vertices, indices) = rapier3d::parry::transformation::convex_hull(points);
    if has_volume(&vertices) {
        (vertices, indices)
    } else {
        (Vec::new(), Vec::new())
    }
}

/// Whether some four of the points span a volume (they aren't all on one plane).
fn has_volume(points: &[Vec3]) -> bool {
    let Some(&origin) = points.first() else {
        return false;
    };
    let extent = points
        .iter()
        .map(|p| (*p - origin).length())
        .fold(0.0, f32::max);
    let epsilon = 1e-4 * extent.max(f32::MIN_POSITIVE);
    let Some(&a) = points.iter().find(|p| (**p - origin).length() > epsilon) else {
        return false;
    };
    let edge = a - origin;
    let Some(normal) = points
        .iter()
        .map(|p| edge.cross(*p - origin))
        .find(|n| n.length() > epsilon * extent)
    else {
        return false;
    };
    let normal = normal.normalize();
    points
        .iter()
        .any(|p| normal.dot(*p - origin).abs() > epsilon)
}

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
    /// The ragdoll bone that was hit, when the collider is a bone body's.
    pub bone: Option<u16>,
}

/// A contact or sensor overlap that started or stopped during the last step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContactEvent {
    pub a: Entity,
    pub b: Entity,
    pub started: bool,
    pub sensor: bool,
}

#[derive(Debug, Clone)]
struct BodyRecord {
    body: RigidBodyHandle,
    collider: Option<ColliderHandle>,
    /// Transform as of the last sync, to detect teleports made by gameplay code.
    synced: Transform,
    /// The [`BodyMass`] its collider was given.
    mass: Option<BodyMass>,
}

/// A collider on a child entity, part of an ancestor's body.
#[derive(Debug, Clone)]
struct AttachedRecord {
    owner: Entity,
    collider: ColliderHandle,
    /// The child's local transform as of the last sync; a change moves the collider.
    synced: Transform,
}

/// The physics simulation. Store it as a world resource.
pub struct Physics {
    world: PhysicsWorld,
    records: HashMap<Entity, BodyRecord>,
    attached: HashMap<Entity, AttachedRecord>,
    entity_by_collider: HashMap<ColliderHandle, Entity>,
    /// Entities whose collider can't be built (a bad mesh or height field); warned once.
    invalid: HashSet<Entity>,
    fixed: FixedTimestep,
    events: Vec<ContactEvent>,
    layers: CollisionLayers,
    force_events: Vec<ContactForceEvent>,
    /// The force-event threshold colliders that ask for none get (Phase 40f's impact sounds);
    /// `None` leaves them without force events.
    impact_threshold: Option<f32>,
    /// The thresholds colliders asked for themselves, by entity: what decides which force
    /// events gameplay hears.
    own_thresholds: HashMap<Entity, f32>,
    /// The pairs above one of their own thresholds last step, for gameplay's `started`.
    above: HashSet<(Entity, Entity)>,
    joints: HashMap<Entity, joints::JointRecord>,
    /// A fixed body for joints to the world, made when the first one is.
    world_anchor: Option<RigidBodyHandle>,
    broken_joints: Vec<JointBroken>,
    /// Entities whose joint can't be made (warned once).
    invalid_joints: HashSet<Entity>,
    /// Made on the first [`Physics::debug_lines`] call.
    debug_pipeline: Option<rapier3d::pipeline::DebugRenderPipeline>,
    /// Ragdoll bone bodies by their entity.
    bones: HashMap<Entity, Vec<bones::BoneRecord>>,
    bone_joints: HashMap<Entity, Vec<ImpulseJointHandle>>,
    bone_by_collider: HashMap<ColliderHandle, u16>,
    /// Poses ray casts use for these entities' bodies instead of the live ones, while set.
    rewound: Vec<(Entity, Vec3, Quat)>,
    /// Terrain tile colliders by terrain entity and tile.
    terrain_tiles: HashMap<(Entity, (u32, u32)), terrain::TerrainTileRecord>,
    /// The world's change tick at the last [`Physics::sync`]: only bodies under a transform
    /// changed since then can have been teleported. `None` checks every body.
    synced_tick: Option<u64>,
    /// Characters standing on a kinematic body after their last move, with where that body
    /// was then (Phase 39d): the next move carries them as far as it has moved since.
    platforms: HashMap<Entity, (Entity, Transform)>,
    /// Vehicles by chassis entity (Phase 46a): their input as of the last sync and their
    /// state, which a snapshot keeps.
    vehicles: HashMap<Entity, vehicle::VehicleRecord>,
    /// What colliders are like to drive on, as of the last sync (ABI 1.66).
    surfaces: HashMap<Entity, vehicle::SurfaceMaterial>,
    parts: vehicle::VehicleParts,
    impacts: Vec<vehicle::VehicleImpact>,
    /// The water bodies floating bodies float on (Phase 52f), and its clock.
    water: floating::WaterState,
    /// Whether a step has run since the physics was made or last cleared: see
    /// [`Physics::has_stepped`].
    stepped: bool,
    /// Colliders made since the last step, which are in rapier's sets but not yet in the
    /// broad phase queries search (Phase 45): see [`Physics::pending_colliders`].
    fresh: Vec<ColliderHandle>,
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

/// A copy of the simulation state, for rewinding with [`Physics::restore`].
///
/// It holds the rapier sets (bodies, colliders, joints, broad and narrow phase, islands),
/// the entity mapping, the fixed-step accumulator and the transforms of simulated
/// entities. Snapshots are full copies: fine for rewinding small worlds, not meant for the
/// network.
#[derive(Clone)]
pub struct PhysicsSnapshot {
    gravity: Vector,
    integration_parameters: IntegrationParameters,
    islands: IslandManager,
    broad_phase: BroadPhaseBvh,
    narrow_phase: NarrowPhase,
    bodies: RigidBodySet,
    colliders: ColliderSet,
    impulse_joints: ImpulseJointSet,
    multibody_joints: MultibodyJointSet,
    records: HashMap<Entity, BodyRecord>,
    attached: HashMap<Entity, AttachedRecord>,
    entity_by_collider: HashMap<ColliderHandle, Entity>,
    joints: HashMap<Entity, joints::JointRecord>,
    world_anchor: Option<RigidBodyHandle>,
    fixed: FixedTimestep,
    transforms: Vec<(Entity, Transform)>,
    bones: HashMap<Entity, Vec<bones::BoneRecord>>,
    bone_joints: HashMap<Entity, Vec<ImpulseJointHandle>>,
    bone_by_collider: HashMap<ColliderHandle, u16>,
    terrain_tiles: HashMap<(Entity, (u32, u32)), terrain::TerrainTileRecord>,
    vehicles: HashMap<Entity, vehicle::VehicleRecord>,
    /// The characters riding a kinematic body, and where that body was (Phase 39d): a
    /// rewind on a lift must carry the character from where the lift was then.
    platforms: HashMap<Entity, (Entity, Transform)>,
    water_time: f64,
}

impl std::fmt::Debug for PhysicsSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhysicsSnapshot")
            .field("bodies", &self.records.len())
            .finish_non_exhaustive()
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
            attached: HashMap::new(),
            entity_by_collider: HashMap::new(),
            invalid: HashSet::new(),
            fixed: FixedTimestep::new(fixed_step),
            events: Vec::new(),
            layers: CollisionLayers::default(),
            force_events: Vec::new(),
            impact_threshold: None,
            own_thresholds: HashMap::new(),
            above: HashSet::new(),
            joints: HashMap::new(),
            world_anchor: None,
            broken_joints: Vec::new(),
            invalid_joints: HashSet::new(),
            debug_pipeline: None,
            bones: HashMap::new(),
            bone_joints: HashMap::new(),
            bone_by_collider: HashMap::new(),
            rewound: Vec::new(),
            terrain_tiles: HashMap::new(),
            synced_tick: None,
            platforms: HashMap::new(),
            vehicles: HashMap::new(),
            surfaces: HashMap::new(),
            parts: vehicle::VehicleParts::default(),
            impacts: Vec::new(),
            water: floating::WaterState::default(),
            stepped: false,
            fresh: Vec::new(),
        }
    }

    /// Makes ray casts ([`Physics::raycast`], [`Physics::raycast_layers`] and the script
    /// raycasts built on them) find each listed entity's body at the given position and
    /// rotation instead of where it is, until [`Physics::clear_rewound_poses`]. Lag
    /// compensation uses it to judge a client's shot against the world that client saw.
    /// Other queries and the simulation are unaffected.
    pub fn set_rewound_poses(&mut self, poses: Vec<(Entity, Vec3, Quat)>) {
        self.rewound = poses;
    }

    pub fn clear_rewound_poses(&mut self) {
        self.rewound.clear();
    }

    /// The poses set by [`Physics::set_rewound_poses`].
    pub fn rewound_poses(&self) -> &[(Entity, Vec3, Quat)] {
        &self.rewound
    }

    pub fn collision_layers(&self) -> &CollisionLayers {
        &self.layers
    }

    /// Changes the collision layers, regrouping existing colliders by their layer names.
    pub fn set_collision_layers(&mut self, world: &World, layers: CollisionLayers) {
        self.layers = layers;
        let colliders: Vec<(ColliderHandle, Entity)> = self
            .entity_by_collider
            .iter()
            .map(|(handle, entity)| (*handle, *entity))
            .collect();
        for (handle, entity) in colliders {
            let Some(collider) = world.get::<Collider>(entity) else {
                continue;
            };
            let groups = self
                .layers
                .groups(self.layer_index(entity, &collider.0.layer));
            if let Some(collider) = self.world.colliders.get_mut(handle) {
                collider.set_collision_groups(groups);
            }
        }
        self.regroup_terrain_tiles();
    }

    /// A collider's layer index; unknown names go on `default` with a warning.
    fn layer_index(&self, entity: Entity, name: &str) -> usize {
        self.layers.index(name).unwrap_or_else(|| {
            tracing::warn!(
                ?entity,
                layer = name,
                "unknown collision layer; using `default`"
            );
            0
        })
    }

    /// Solver iterations per step (rapier's default is 4). More iterations make stiff joint
    /// chains and stacks hold together more tightly, at a proportional cost.
    pub fn solver_iterations(&self) -> usize {
        self.world.integration_parameters.num_solver_iterations
    }

    pub fn set_solver_iterations(&mut self, iterations: usize) {
        self.world.integration_parameters.num_solver_iterations = iterations.max(1);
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

    /// Gives every collider that asks for no force events of its own a threshold of
    /// `threshold` newtons (Phase 40f: impact sounds hear every collision that hard), now and
    /// as colliders are made; `None` takes it away again. The events this adds are marked
    /// [`ContactForceEvent::asked`] false, so gameplay hears exactly what it did before.
    pub fn set_impact_threshold(&mut self, threshold: Option<f32>) {
        let threshold = threshold.filter(|t| t.is_finite() && *t >= 0.0);
        if self.impact_threshold == threshold {
            return;
        }
        self.impact_threshold = threshold;
        let handles: Vec<(ColliderHandle, Entity)> = self
            .entity_by_collider
            .iter()
            .map(|(h, e)| (*h, *e))
            .collect();
        for (handle, entity) in handles {
            if self.own_thresholds.contains_key(&entity) {
                continue;
            }
            if let Some(collider) = self.world.colliders.get_mut(handle) {
                match threshold {
                    Some(t) => {
                        collider.set_active_events(
                            ActiveEvents::COLLISION_EVENTS | ActiveEvents::CONTACT_FORCE_EVENTS,
                        );
                        collider.set_contact_force_event_threshold(t);
                    }
                    None => {
                        collider.set_active_events(ActiveEvents::COLLISION_EVENTS);
                        collider.set_contact_force_event_threshold(f32::MAX);
                    }
                }
            }
        }
    }

    /// The impact threshold, if one is set.
    pub fn impact_threshold(&self) -> Option<f32> {
        self.impact_threshold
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
        self.force_events.clear();
        self.broken_joints.clear();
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
        self.force_events.clear();
        self.broken_joints.clear();
    }

    /// Runs exactly one simulation step: syncs ECS changes, steps, and writes poses back.
    /// Contact events accumulate until the next [`Physics::begin_frame`].
    pub fn step_fixed(&mut self, world: &mut World) {
        self.sync(world);
        self.simulate();
        self.write_back(world);
    }

    /// Whether a step has run since the physics was made or last cleared. Until one has, the
    /// queries search an empty world: a scene's colliders are taken in by the first step's
    /// sync, and rays and shape casts made before it pass through them.
    pub fn has_stepped(&self) -> bool {
        self.stepped
    }

    fn simulate(&mut self) {
        self.stepped = true;
        // The step puts every collider made since the last one into the broad phase.
        self.fresh.clear();
        // Wheels push the chassis before the solver runs (Phase 46a), and the water pushes
        // what floats (Phase 52f).
        self.update_vehicles(self.world.integration_parameters.dt);
        self.update_floats(self.world.integration_parameters.dt);
        let (collision_send, collision_recv) = std::sync::mpsc::channel();
        let (force_send, force_recv) = std::sync::mpsc::channel();
        let collector = ChannelEventCollector::new(collision_send, force_send);
        // rapier's parallel solver is rayon-based, so the step runs inside the engine's pool:
        // its islands are solved on the engine's workers, and `ACKEE_THREADS=1` means one
        // worker rather than rayon's global pool quietly using every core.
        //
        // One step is in the pool at a time. rapier hands a broad-phase pass to a spare
        // worker and blocks its own until the pass comes back, so worlds stepped at once each
        // hold a worker while they wait, and with as many steps as workers nothing is left to
        // run the passes: no step returns. A game steps one world from one thread, and never
        // waits here.
        let _turn =
            (!IN_STEP.get()).then(|| STEP_TURN.lock().unwrap_or_else(PoisonError::into_inner));
        ackee_core::tasks::install(|| {
            let _in_step = InStep::enter();
            self.world
                .step_with_events(&bones::SameEntityFilter, &collector);
        });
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
        let mut above = HashSet::new();
        while let Ok(event) = force_recv.try_recv() {
            if let (Some(&a), Some(&b)) = (
                self.entity_by_collider.get(&event.collider1),
                self.entity_by_collider.get(&event.collider2),
            ) {
                // Gameplay hears a force over one of the pair's own thresholds, as it did before
                // impact thresholds existed, and `started` the first step it is over it.
                let own = [a, b]
                    .iter()
                    .filter_map(|e| self.own_thresholds.get(e).copied())
                    .reduce(f32::min);
                let asked = own.is_some_and(|t| event.total_force_magnitude > t);
                let pair = if a.to_bits() <= b.to_bits() {
                    (a, b)
                } else {
                    (b, a)
                };
                let started = if self.impact_threshold.is_some() && own.is_some() {
                    asked && !self.above.contains(&pair)
                } else {
                    event.started
                };
                if asked {
                    above.insert(pair);
                }
                self.force_events.push(ContactForceEvent {
                    a,
                    b,
                    total_force: event.total_force,
                    total_force_magnitude: event.total_force_magnitude,
                    max_force_magnitude: event.max_force_magnitude,
                    max_force_direction: event.max_force_direction,
                    started,
                    asked,
                    impact_started: event.started,
                });
            }
        }
        self.above = above;
        self.break_joints();
        // Forces and torques added by gameplay act for one step.
        for (_, body) in self.world.bodies.iter_mut() {
            if body.user_force() != Vec3::ZERO {
                body.reset_forces(false);
            }
            if body.user_torque() != Vec3::ZERO {
                body.reset_torques(false);
            }
        }
    }

    /// Creates rapier objects for new physics entities, removes those of despawned
    /// entities, and applies transforms changed by gameplay code.
    /// Moves the whole simulation by `-delta` (Phase 55c): a floating origin's rebase. Every
    /// body (dynamic, fixed, kinematic, ragdoll bones, the world-joint anchor) and every free
    /// collider (terrain tiles) is placed `delta` nearer the origin, velocities untouched, and
    /// what each record last synced moves with it, so the entity transforms the engine shifts
    /// in the same step read as unmoved rather than as teleports. Kinematic bodies are placed,
    /// not driven there: a rebase is no velocity.
    pub fn shift_origin(&mut self, delta: Vec3) {
        if delta == Vec3::ZERO {
            return;
        }
        for (_, body) in self.world.bodies.iter_mut() {
            let mut pose = *body.position();
            pose.translation -= delta;
            body.set_position(pose, false);
            if body.is_kinematic() {
                body.set_next_kinematic_position(pose);
            }
        }
        for (_, collider) in self.world.colliders.iter_mut() {
            if collider.parent().is_none() {
                collider.set_translation(collider.translation() - delta);
            }
        }
        for record in self.records.values_mut() {
            record.synced.translation -= delta;
        }
        for (_, then) in self.platforms.values_mut() {
            then.translation -= delta;
        }
        for (_, at, _) in &mut self.rewound {
            *at -= delta;
        }
        self.water.shift_origin(delta);
    }

    pub fn sync(&mut self, world: &mut World) {
        let mut dead: Vec<Entity> = self
            .records
            .keys()
            .chain(self.attached.keys())
            .copied()
            .filter(|e| !world.is_alive(*e))
            .collect();
        // In entity order, not the maps': the order bodies and colliders leave rapier's arenas
        // decides the handles the next ones get, and so the solver's order (Phase 62b).
        dead.sort_by_key(|e| e.to_bits());
        for entity in dead {
            self.remove(entity);
        }
        for terrain in self.terrain_entities() {
            if !world.is_alive(terrain) {
                self.remove_terrain(terrain);
            }
        }
        self.invalid.retain(|e| world.is_alive(*e));

        // New colliders: on their own body, or attached to the nearest ancestor with a
        // `RigidBody`.
        let mut own: Vec<Entity> = Vec::new();
        let mut children: Vec<(Entity, Entity)> = Vec::new();
        for (entity, _, body) in world.query_ref::<(Entity, &Collider, Option<&RigidBody>)>() {
            if self.records.contains_key(&entity)
                || self.attached.contains_key(&entity)
                || self.invalid.contains(&entity)
            {
                continue;
            }
            match body
                .is_none()
                .then(|| body_ancestor(world, entity))
                .flatten()
            {
                Some(owner) => children.push((entity, owner)),
                None => own.push(entity),
            }
        }
        // Bodies that only have child colliders.
        let mut owners: Vec<Entity> = Vec::new();
        for &(_, owner) in &children {
            if !self.records.contains_key(&owner)
                && !own.contains(&owner)
                && !owners.contains(&owner)
            {
                owners.push(owner);
            }
        }
        for entity in own.into_iter().chain(owners) {
            self.insert(world, entity);
        }
        for (entity, owner) in children {
            self.attach(world, entity, owner);
        }

        self.sync_masses(world);
        self.sync_joints(world);

        // Teleports: a world transform that differs from what physics last wrote. Only a body
        // whose own transform or an ancestor's changed since the last sync can have moved, so
        // the rest -- in a level, nearly every body is a fixed collider nothing moves -- are
        // not walked up their hierarchies again.
        // (A tick ahead of the world's is another world's: every body is checked then.)
        let now = world.change_tick();
        let since = self.synced_tick.replace(now).filter(|&since| since <= now);
        let moved = since.map(|since| moved_since(world, since));
        for (entity, record) in &mut self.records {
            if moved.as_ref().is_some_and(|moved| !moved.contains(entity)) {
                continue;
            }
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
        // Attached colliders whose entity moved relative to its parent.
        for (entity, record) in &mut self.attached {
            let Some(&local) = world.get::<Transform>(*entity) else {
                continue;
            };
            if record.synced.translation == local.translation
                && record.synced.rotation == local.rotation
            {
                continue;
            }
            record.synced = local;
            if let (Some(offset), Some(collider)) = (
                offset_from(world, record.owner, *entity),
                self.world.colliders.get_mut(record.collider),
            ) {
                collider.set_position_wrt_parent(offset);
            }
        }
        self.sync_vehicles(world);
        self.sync_floats(world);
    }

    /// Gives the bodies whose [`BodyMass`] is another than it was theirs, or the mass their
    /// description says where it has gone.
    fn sync_masses(&mut self, world: &World) {
        let mut wanted: Vec<(Entity, Option<BodyMass>)> = (world
            .query_ref::<(Entity, &BodyMass)>())
        .map(|(entity, mass)| (entity, Some(*mass)))
        .collect();
        wanted.extend(
            (self.records.iter())
                .filter(|(entity, r)| r.mass.is_some() && !world.has::<BodyMass>(**entity))
                .map(|(entity, _)| (*entity, None)),
        );
        wanted.sort_unstable_by_key(|(entity, _)| entity.to_bits());
        for (entity, mass) in wanted {
            let Some(record) = self.records.get_mut(&entity) else {
                continue;
            };
            if record.mass == mass {
                continue;
            }
            record.mass = mass;
            let own = world.get::<RigidBody>(entity).and_then(|body| body.0.mass);
            let density = world.get::<Collider>(entity).map_or(1.0, |c| c.0.density);
            let Some(collider) = (record.collider).and_then(|c| self.world.colliders.get_mut(c))
            else {
                continue;
            };
            match (mass, own) {
                (Some(BodyMass { mass, centre }), _) if mass > 0.0 => {
                    // As hard to turn as its shape is, were it that heavy.
                    let mut all = collider.shape().mass_properties(1.0);
                    all.set_mass(mass, true);
                    all.local_com = centre;
                    collider.set_mass_properties(all);
                }
                (_, Some(own)) => collider.set_mass(own),
                _ => collider.set_density(density),
            }
            if let Some(body) = self.world.bodies.get_mut(record.body) {
                body.wake_up(true);
            }
        }
    }

    /// A body for `entity`, with its own collider if it has one.
    fn insert(&mut self, world: &World, entity: Entity) {
        let Some(transform) = world_transform(world, entity) else {
            return;
        };
        let character = world.has::<CharacterController>(entity);
        let desc = world
            .get::<RigidBody>(entity)
            .map(|b| b.0)
            .unwrap_or(RigidBodyDesc {
                kind: BodyKind::Fixed,
                ..Default::default()
            });
        let collider = match world.get::<Collider>(entity) {
            Some(collider) => match self.collider_builder(world, entity, &collider.0) {
                Some(builder) => Some(builder),
                // Waiting for its mesh, or invalid.
                None => return,
            },
            None => None,
        };
        let builder = match (character, desc.kind) {
            (true, _) | (false, BodyKind::Kinematic) => {
                RigidBodyBuilder::kinematic_position_based()
            }
            (false, BodyKind::Dynamic) => RigidBodyBuilder::dynamic(),
            (false, BodyKind::Fixed) => RigidBodyBuilder::fixed(),
        };
        // rapier keeps velocity along locked axes (and integrates it), so drop it here.
        let all_rotations = AxisLocks {
            x: true,
            y: true,
            z: true,
        };
        let rotation_locks = if desc.lock_rotations || character {
            all_rotations
        } else {
            desc.lock_rotation
        };
        let mut builder = builder
            .pose(Pose::from_parts(transform.translation, transform.rotation))
            .linear_damping(desc.linear_damping)
            .angular_damping(desc.angular_damping)
            .linvel(unlocked(
                Vec3::from(desc.linear_velocity),
                desc.lock_translation,
            ))
            .angvel(unlocked(Vec3::from(desc.angular_velocity), rotation_locks))
            .user_data(u128::from(entity.to_bits()));
        let rotation = desc.lock_rotation;
        if desc.lock_rotations || character {
            builder = builder.lock_rotations();
        } else if rotation.any() {
            builder = builder.enabled_rotations(!rotation.x, !rotation.y, !rotation.z);
        }
        let translation = desc.lock_translation;
        if translation.any() {
            builder = builder.enabled_translations(!translation.x, !translation.y, !translation.z);
        }
        builder = builder
            .gravity_scale(desc.gravity_scale)
            .ccd_enabled(desc.ccd)
            .soft_ccd_prediction(desc.soft_ccd.max(0.0))
            .dominance_group(desc.dominance.clamp(-127, 127) as i8)
            .can_sleep(desc.can_sleep)
            .sleeping(desc.start_asleep);
        let body_handle = self.world.insert_body(builder);

        let collider_handle = collider.map(|mut collider_builder| {
            if character {
                // Detect overlaps with kinematic characters and fixed geometry too.
                collider_builder =
                    collider_builder.active_collision_types(ActiveCollisionTypes::all());
            }
            if let Some(mass) = desc.mass {
                collider_builder = collider_builder.mass(mass);
            }
            let handle = self
                .world
                .insert_collider(collider_builder, Some(body_handle));
            self.entity_by_collider.insert(handle, entity);
            self.fresh.push(handle);
            handle
        });
        self.records.insert(
            entity,
            BodyRecord {
                body: body_handle,
                collider: collider_handle,
                synced: transform,
                mass: None,
            },
        );
    }

    /// Adds a child entity's collider to its owner's body.
    fn attach(&mut self, world: &World, entity: Entity, owner: Entity) {
        let Some(body) = self.records.get(&owner).map(|r| r.body) else {
            return;
        };
        let (Some(collider), Some(offset), Some(&local)) = (
            world.get::<Collider>(entity),
            offset_from(world, owner, entity),
            world.get::<Transform>(entity),
        ) else {
            return;
        };
        let Some(builder) = self.collider_builder(world, entity, &collider.0) else {
            return;
        };
        let handle = self
            .world
            .insert_collider(builder.position(offset), Some(body));
        self.entity_by_collider.insert(handle, entity);
        self.fresh.push(handle);
        self.attached.insert(
            entity,
            AttachedRecord {
                owner,
                collider: handle,
                synced: local,
            },
        );
    }

    /// The rapier collider for a description, or `None` while a mesh shape's [`ColliderMesh`]
    /// is missing or when the shape is invalid (warned once; the entity is then skipped).
    fn collider_builder(
        &mut self,
        world: &World,
        entity: Entity,
        c: &ColliderDesc,
    ) -> Option<ColliderBuilder> {
        match c.force_event_threshold {
            Some(threshold) => {
                self.own_thresholds.insert(entity, threshold);
            }
            None => {
                self.own_thresholds.remove(&entity);
            }
        }
        let scale = world_transform(world, entity).map_or(Vec3::ONE, |t| t.scale);
        let mesh = world.get::<ColliderMesh>(entity).map(|m| m.0.clone());
        let shape = match &c.shape {
            ShapeDesc::Cuboid {
                half_extents: [x, y, z],
            } => Ok(ColliderBuilder::cuboid(*x, *y, *z)),
            ShapeDesc::Ball { radius } => Ok(ColliderBuilder::ball(*radius)),
            ShapeDesc::Capsule {
                half_height,
                radius,
            } => Ok(ColliderBuilder::capsule_y(*half_height, *radius)),
            ShapeDesc::Cylinder {
                half_height,
                radius,
            } => Ok(ColliderBuilder::cylinder(*half_height, *radius)),
            ShapeDesc::Cone {
                half_height,
                radius,
            } => Ok(ColliderBuilder::cone(*half_height, *radius)),
            ShapeDesc::RoundCuboid {
                half_extents: [x, y, z],
                border_radius,
            } => Ok(ColliderBuilder::round_cuboid(*x, *y, *z, *border_radius)),
            ShapeDesc::ConvexHull { mesh: file } => {
                let mesh = mesh?;
                let points: Vec<Vec3> = mesh.vertices.iter().map(|v| *v * scale).collect();
                ColliderBuilder::convex_hull(&points)
                    .ok_or_else(|| format!("the convex hull of `{file}` is flat or empty"))
            }
            ShapeDesc::TriMesh { mesh: file } => {
                let mesh = mesh?;
                let count = mesh.vertices.len();
                if mesh.indices.iter().flatten().any(|&i| i as usize >= count) {
                    Err(format!("`{file}` has triangles past its {count} vertices"))
                } else if mesh.vertices.iter().any(|v| !v.is_finite()) {
                    Err(format!("`{file}` has vertices that aren't finite"))
                } else {
                    let vertices = mesh.vertices.iter().map(|v| *v * scale).collect();
                    // A scale that mirrors the mesh (an odd number of negative axes) turns
                    // every triangle's winding round; turned back, each still faces the way
                    // it faced, which is what a triangle's solid side is told by.
                    let mut indices = mesh.indices.clone();
                    if scale.x * scale.y * scale.z < 0.0 {
                        for triangle in &mut indices {
                            triangle.swap(1, 2);
                        }
                    }
                    ColliderBuilder::trimesh_with_flags(
                        vertices,
                        indices,
                        TriMeshFlags::FIX_INTERNAL_EDGES,
                    )
                    .map_err(|e| format!("`{file}` is not a valid triangle mesh: {e}"))
                }
            }
            ShapeDesc::HeightField {
                size,
                rows,
                columns,
                heights,
            } => height_field(*size, *rows, *columns, heights),
        };
        let shape = match shape {
            Ok(shape) => shape,
            Err(message) => {
                tracing::warn!(?entity, "collider skipped: {message}");
                self.invalid.insert(entity);
                return None;
            }
        };
        let groups = self.layers.groups(self.layer_index(entity, &c.layer));
        let mut builder = shape
            .collision_groups(groups)
            .friction(c.friction)
            .restitution(c.restitution)
            .friction_combine_rule(combine_rule(c.friction_combine))
            .restitution_combine_rule(combine_rule(c.restitution_combine))
            .density(c.density)
            .sensor(c.sensor)
            .active_events(match c.force_event_threshold.or(self.impact_threshold) {
                Some(_) => ActiveEvents::COLLISION_EVENTS | ActiveEvents::CONTACT_FORCE_EVENTS,
                None => ActiveEvents::COLLISION_EVENTS,
            })
            .contact_force_event_threshold(
                c.force_event_threshold
                    .or(self.impact_threshold)
                    .unwrap_or(f32::MAX),
            )
            .user_data(u128::from(entity.to_bits()));
        if c.sensor {
            // Detect overlaps with kinematic characters and fixed geometry too.
            builder = builder.active_collision_types(ActiveCollisionTypes::all());
        }
        Some(builder)
    }

    /// Forgets `entity`'s body or collider, so the next sync makes it again from the entity's
    /// components as they are then: a collider whose [`ColliderMesh`] was replaced, or none
    /// where the entity no longer has a [`Collider`]. Nothing for an entity physics never made
    /// anything of.
    pub fn forget(&mut self, entity: Entity) {
        self.remove(entity);
        self.invalid.remove(&entity);
    }

    fn remove(&mut self, entity: Entity) {
        if let Some(record) = self.records.remove(&entity) {
            // Removing the body removes its attached colliders too.
            let colliders: Vec<ColliderHandle> = self
                .world
                .bodies
                .get(record.body)
                .map(|b| b.colliders().to_vec())
                .unwrap_or_default();
            for collider in colliders {
                self.entity_by_collider.remove(&collider);
            }
            self.attached.retain(|_, a| a.owner != entity);
            self.world.remove_body(record.body);
        }
        if let Some(record) = self.attached.remove(&entity) {
            self.entity_by_collider.remove(&record.collider);
            self.world.remove_collider(record.collider);
        }
    }

    /// Copies the simulation state and the transforms of simulated entities.
    pub fn snapshot(&self, world: &World) -> PhysicsSnapshot {
        let mut transforms: Vec<(Entity, Transform)> = self
            .records
            .keys()
            .filter_map(|&e| Some((e, *world.get::<Transform>(e)?)))
            .collect();
        transforms.sort_by_key(|(e, _)| e.to_bits());
        let w = &self.world;
        PhysicsSnapshot {
            gravity: w.gravity,
            integration_parameters: w.integration_parameters,
            islands: w.islands.clone(),
            broad_phase: w.broad_phase.clone(),
            narrow_phase: w.narrow_phase.clone(),
            bodies: w.bodies.clone(),
            colliders: w.colliders.clone(),
            impulse_joints: w.impulse_joints.clone(),
            multibody_joints: w.multibody_joints.clone(),
            records: self.records.clone(),
            attached: self.attached.clone(),
            entity_by_collider: self.entity_by_collider.clone(),
            joints: self.joints.clone(),
            world_anchor: self.world_anchor,
            fixed: self.fixed.clone(),
            transforms,
            bones: self.bones.clone(),
            bone_joints: self.bone_joints.clone(),
            bone_by_collider: self.bone_by_collider.clone(),
            terrain_tiles: self.terrain_tiles.clone(),
            vehicles: self.vehicles.clone(),
            platforms: self.platforms.clone(),
            water_time: self.water.time,
        }
    }

    /// Rewinds to a snapshot and puts the simulated entities' transforms back.
    ///
    /// Entities despawned since the snapshot are dropped at the next sync; physics
    /// entities spawned since then are added again at their current transforms.
    pub fn restore(&mut self, world: &mut World, snapshot: &PhysicsSnapshot) {
        let s = snapshot.clone();
        self.world.gravity = s.gravity;
        self.world.integration_parameters = s.integration_parameters;
        self.world.islands = s.islands;
        self.world.broad_phase = s.broad_phase;
        self.world.narrow_phase = s.narrow_phase;
        self.world.bodies = s.bodies;
        self.world.colliders = s.colliders;
        self.world.impulse_joints = s.impulse_joints;
        self.world.multibody_joints = s.multibody_joints;
        // Workspaces only; fresh ones behave the same.
        self.world.physics_pipeline = PhysicsPipeline::new();
        self.world.ccd_solver = CCDSolver::new();
        self.records = s.records;
        self.attached = s.attached;
        // The restored records' last poses are the snapshot's: check every body again.
        self.synced_tick = None;
        self.entity_by_collider = s.entity_by_collider;
        self.joints = s.joints;
        self.world_anchor = s.world_anchor;
        self.bones = s.bones;
        self.bone_joints = s.bone_joints;
        self.bone_by_collider = s.bone_by_collider;
        self.terrain_tiles = s.terrain_tiles;
        self.vehicles = s.vehicles;
        // What each character stood on at the snapshot, not what it stands on now: riding
        // carries it by how far the platform moved since then.
        self.platforms = s.platforms;
        self.water.time = s.water_time;
        self.broken_joints.clear();
        self.impacts.clear();
        // The restored broad phase is the snapshot's, with every collider it had in it.
        self.fresh.clear();
        self.fixed = s.fixed;
        self.events.clear();
        for (entity, transform) in s.transforms {
            if let Some(t) = world.get_mut::<Transform>(entity) {
                *t = transform;
            }
        }
    }

    /// A fingerprint of every simulated body: entity, position, rotation and velocities,
    /// by their exact bits, in entity order. Equal hashes mean identical simulations.
    pub fn world_hash(&self) -> u64 {
        let mut bodies: Vec<(u64, u32, RigidBodyHandle)> = self
            .records
            .iter()
            .map(|(e, r)| (e.to_bits(), 0, r.body))
            .collect();
        // Bone bodies after their entity's own body, in bone order.
        for (entity, bones) in &self.bones {
            for bone in bones {
                bodies.push((entity.to_bits(), u32::from(bone.bone) + 1, bone.body));
            }
        }
        bodies.sort_by_key(|&(entity, bone, _)| (entity, bone));
        let mut hash = Fnv::default();
        for (entity, bone, handle) in bodies {
            let Some(body) = self.world.bodies.get(handle) else {
                continue;
            };
            hash.write_u64(entity);
            if bone != 0 {
                hash.write_u32(bone);
            }
            let pose = body.position();
            for v in [pose.translation, body.linvel(), body.angvel()] {
                v.to_array()
                    .iter()
                    .for_each(|x| hash.write_u32(x.to_bits()));
            }
            pose.rotation
                .to_array()
                .iter()
                .for_each(|x| hash.write_u32(x.to_bits()));
        }
        vehicle::hash_vehicles(&self.vehicles, &mut |x| hash.write_u32(x));
        hash.0
    }

    /// Removes every body and terrain tile (e.g. before loading another scene).
    pub fn clear(&mut self) {
        for terrain in self.terrain_entities() {
            self.remove_terrain(terrain);
        }
        // In entity order, not the maps': the order bodies, colliders and joints leave rapier's
        // arenas decides the handles the next scene's get, and so the solver's order. In the
        // maps' order a replay that loads a scene repeats only until it does.
        let mut entities: Vec<Entity> = self.records.keys().copied().collect();
        entities.sort_by_key(|e| e.to_bits());
        let mut joints: Vec<Entity> = self.joints.keys().copied().collect();
        joints.sort_by_key(|e| e.to_bits());
        for entity in joints {
            self.remove_joint(entity);
        }
        for entity in entities {
            self.remove(entity);
        }
        for entity in self.bone_entities() {
            self.remove_bones(entity);
        }
        self.vehicles.clear();
        self.surfaces.clear();
        self.impacts.clear();
        self.platforms.clear();
        self.fresh.clear();
        self.events.clear();
        self.force_events.clear();
        self.broken_joints.clear();
        self.stepped = false;
    }

    fn write_back(&mut self, world: &mut World) {
        self.write_back_vehicles(world);
        // Parents before children: a child body's local transform is taken relative to its
        // parent's pose, so the parent must already be in place. Fixed bodies never move, so
        // only the others are ordered (and written).
        let bodies = &self.world.bodies;
        let mut order: Vec<(usize, Entity)> = self
            .records
            .iter()
            .filter(|(_, record)| bodies.get(record.body).is_some_and(|body| !body.is_fixed()))
            .map(|(&entity, _)| {
                let mut depth = 0;
                let mut current = entity;
                while let Some(parent) = world.get::<Parent>(current) {
                    depth += 1;
                    current = parent.0;
                }
                (depth, entity)
            })
            .collect();
        order.sort_by_key(|&(depth, entity)| (depth, entity.to_bits()));
        for (_, entity) in order {
            let Some(record) = self.records.get_mut(&entity) else {
                continue;
            };
            let entity = &entity;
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

    /// An impulse (N·s) at a world-space point: it pushes the body and spins it about its
    /// center of mass.
    pub fn apply_impulse_at_point(&mut self, entity: Entity, impulse: Vec3, point: Vec3) -> bool {
        self.body_mut(entity)
            .map(|b| b.apply_impulse_at_point(impulse, point, true))
            .is_some()
    }

    /// An angular impulse (N·m·s) about the body's center of mass.
    pub fn apply_torque_impulse(&mut self, entity: Entity, impulse: Vec3) -> bool {
        self.body_mut(entity)
            .map(|b| b.apply_torque_impulse(impulse, true))
            .is_some()
    }

    /// A force (N) acting through the body's center of mass during the next fixed step. Add
    /// it every fixed step for a continuous push.
    pub fn add_force(&mut self, entity: Entity, force: Vec3) -> bool {
        self.body_mut(entity)
            .map(|b| {
                b.add_force(force, true);
                b.wake_up(true);
            })
            .is_some()
    }

    /// A force (N) at a world-space point during the next fixed step.
    pub fn add_force_at_point(&mut self, entity: Entity, force: Vec3, point: Vec3) -> bool {
        self.body_mut(entity)
            .map(|b| {
                b.add_force_at_point(force, point, true);
                b.wake_up(true);
            })
            .is_some()
    }

    /// A torque (N·m) during the next fixed step.
    pub fn add_torque(&mut self, entity: Entity, torque: Vec3) -> bool {
        self.body_mut(entity)
            .map(|b| {
                b.add_torque(torque, true);
                b.wake_up(true);
            })
            .is_some()
    }

    /// Radians per second about each world axis.
    pub fn angular_velocity(&self, entity: Entity) -> Option<Vec3> {
        self.body(entity).map(|b| b.angvel())
    }

    pub fn set_angular_velocity(&mut self, entity: Entity, velocity: Vec3) -> bool {
        self.body_mut(entity)
            .map(|b| b.set_angvel(velocity, true))
            .is_some()
    }

    /// Changes an existing body's kind (a networked client makes the server's dynamic bodies
    /// kinematic, so snapshots drive them instead of its own simulation). The entity's
    /// `RigidBody` description is not changed.
    pub fn set_body_kind(&mut self, entity: Entity, kind: BodyKind) -> bool {
        use rapier3d::dynamics::RigidBodyType;
        let body_type = match kind {
            BodyKind::Dynamic => RigidBodyType::Dynamic,
            BodyKind::Fixed => RigidBodyType::Fixed,
            BodyKind::Kinematic => RigidBodyType::KinematicPositionBased,
        };
        self.body_mut(entity)
            .map(|b| b.set_body_type(body_type, true))
            .is_some()
    }

    /// The friction of the entity's own collider, if it has one.
    pub fn friction(&self, entity: Entity) -> Option<f32> {
        let handle = self.own_colliders(entity).first().copied()?;
        self.world.colliders.get(handle).map(|c| c.friction())
    }

    /// Sets the friction of every collider the entity owns, and returns whether it had any.
    ///
    /// "Owns" is the entity's own collider and, for a child whose collider is part of an
    /// ancestor's body, that one; a parent's other children keep theirs. A terrain entity owns
    /// its tile colliders too, so one call re-surfaces a whole terrain -- which is the blunt
    /// version of what the weather does, and the weather instead calls
    /// [`Physics::set_terrain_tile_friction`] per tile because wetness is not the same
    /// everywhere.
    ///
    /// Friction changes on the collider, never by rebuilding it: rebuilding a terrain tile
    /// would touch tile data, and tile data is what the network handshake hashes.
    pub fn set_friction(&mut self, entity: Entity, friction: f32) -> bool {
        let friction = friction.max(0.0);
        let mut handles = self.own_colliders(entity);
        let tiles: Vec<(u32, u32)> = self.terrain_tiles(entity);
        for tile in tiles {
            self.set_terrain_tile_friction(entity, tile, friction);
        }
        handles.retain(|handle| match self.world.colliders.get_mut(*handle) {
            Some(collider) => {
                collider.set_friction(friction);
                true
            }
            None => false,
        });
        // A sleeping body keeps the contacts it fell asleep with, so it would slide on the old
        // friction until something else woke it.
        if !handles.is_empty()
            && let Some(body) = self.body_mut(entity)
        {
            body.wake_up(true);
        }
        !handles.is_empty()
    }

    /// The colliders an entity owns itself: its body's own, or the one it contributes to an
    /// ancestor's body. Terrain tiles are not among them (they are keyed by tile).
    fn own_colliders(&self, entity: Entity) -> Vec<ColliderHandle> {
        self.records
            .get(&entity)
            .and_then(|record| record.collider)
            .into_iter()
            .chain(self.attached.get(&entity).map(|record| record.collider))
            .collect()
    }

    pub fn gravity_scale(&self, entity: Entity) -> Option<f32> {
        self.body(entity).map(|b| b.gravity_scale())
    }

    pub fn set_gravity_scale(&mut self, entity: Entity, scale: f32) -> bool {
        self.body_mut(entity)
            .map(|b| {
                b.set_gravity_scale(scale, true);
                // rapier only wakes bodies already asleep; one about to doze off would sleep
                // through the change.
                b.wake_up(true);
            })
            .is_some()
    }

    /// Turns continuous collision detection on or off, and sets the soft CCD distance (0 off).
    pub fn set_ccd(&mut self, entity: Entity, enabled: bool, soft_distance: f32) -> bool {
        self.body_mut(entity)
            .map(|b| {
                b.enable_ccd(enabled);
                b.set_soft_ccd_prediction(soft_distance.max(0.0));
                b.wake_up(true);
            })
            .is_some()
    }

    /// Locks movement along and rotation about world axes.
    pub fn set_locked_axes(
        &mut self,
        entity: Entity,
        translation: AxisLocks,
        rotation: AxisLocks,
    ) -> bool {
        self.body_mut(entity)
            .map(|b| {
                b.set_enabled_translations(!translation.x, !translation.y, !translation.z, true);
                b.set_enabled_rotations(!rotation.x, !rotation.y, !rotation.z, true);
                let (linear, angular) = (b.linvel(), b.angvel());
                b.set_linvel(unlocked(linear, translation), true);
                b.set_angvel(unlocked(angular, rotation), true);
                b.wake_up(true);
            })
            .is_some()
    }

    /// Contacts between bodies of different dominance (-127 to 127) only move the lower one:
    /// the higher body keeps its motion, and the lower is pushed out of its way.
    pub fn set_dominance(&mut self, entity: Entity, dominance: i32) -> bool {
        self.body_mut(entity)
            .map(|b| {
                b.set_dominance_group(dominance.clamp(-127, 127) as i8);
                b.wake_up(true);
            })
            .is_some()
    }

    /// Whether the body is asleep (at rest, not simulated until something disturbs it).
    pub fn is_sleeping(&self, entity: Entity) -> Option<bool> {
        self.body(entity).map(|b| b.is_sleeping())
    }

    /// Puts the body to sleep now, or wakes it up.
    pub fn set_sleeping(&mut self, entity: Entity, asleep: bool) -> bool {
        self.body_mut(entity)
            .map(|b| {
                if asleep {
                    b.sleep();
                } else {
                    b.wake_up(true);
                }
            })
            .is_some()
    }

    /// The body an entity simulates as: its own, or its owner's for an attached collider.
    fn body_handle(&self, entity: Entity) -> Option<RigidBodyHandle> {
        match self.records.get(&entity) {
            Some(record) => Some(record.body),
            None => Some(self.records.get(&self.attached.get(&entity)?.owner)?.body),
        }
    }

    fn body(&self, entity: Entity) -> Option<&rapier3d::dynamics::RigidBody> {
        self.world.bodies.get(self.body_handle(entity)?)
    }

    fn body_mut(&mut self, entity: Entity) -> Option<&mut rapier3d::dynamics::RigidBody> {
        let handle = self.body_handle(entity)?;
        self.world.bodies.get_mut(handle)
    }

    /// Every rigid body that belongs to an entity: the one its own collider sits on and, while it
    /// is ragdolling, one per bone of the ragdoll.
    ///
    /// This is what a query's `exclude` means. Excluding the entity's own body alone is not enough
    /// for anything that carries a ragdoll, because the bone capsules stand where the animation
    /// puts them whether the ragdoll is limp or kinematic: a ray cast from inside the character --
    /// foot placement casts one down from above each ankle -- would start inside its own shin and
    /// answer a hit at its own origin.
    pub(crate) fn bodies_of(&self, entity: Entity) -> Vec<RigidBodyHandle> {
        let mut bodies: Vec<RigidBodyHandle> = self.body_handle(entity).into_iter().collect();
        if let Some(bones) = self.bones.get(&entity) {
            bodies.extend(bones.iter().map(|bone| bone.body));
        }
        bodies
    }

    /// The bodies a query's `exclude` stands for; empty when it excludes nothing.
    pub(crate) fn excluded_bodies(&self, exclude: Option<Entity>) -> Vec<RigidBodyHandle> {
        exclude
            .map(|entity| self.bodies_of(entity))
            .unwrap_or_default()
    }

    /// The entity whose body an entity's collider belongs to: itself, or for an attached
    /// collider, the ancestor it is attached to. `None` if it isn't simulated.
    pub fn body_entity(&self, entity: Entity) -> Option<Entity> {
        if self.records.contains_key(&entity) {
            Some(entity)
        } else {
            self.attached.get(&entity).map(|a| a.owner)
        }
    }

    /// Where the simulation has the entity's body: its position and rotation in world space.
    pub fn body_pose(&self, entity: Entity) -> Option<(Vec3, Quat)> {
        let pose = self.body(entity)?.position();
        Some((pose.translation, pose.rotation))
    }

    /// Whether the entity's collider only senses, so nothing bumps into it.
    pub fn is_sensor(&self, entity: Entity) -> bool {
        let collider = match self.records.get(&entity) {
            Some(record) => record.collider,
            None => self.attached.get(&entity).map(|a| a.collider),
        };
        collider
            .and_then(|collider| self.world.colliders.get(collider))
            .is_some_and(rapier3d::geometry::Collider::is_sensor)
    }

    /// Whether the entity has a collider in the simulation, its own or as part of a body.
    pub fn has_collider(&self, entity: Entity) -> bool {
        self.attached.contains_key(&entity)
            || self
                .records
                .get(&entity)
                .is_some_and(|record| record.collider.is_some())
    }

    /// The entities with a body of their own that is moving, in their order, with how fast it
    /// goes, and those whose collider is on none of the layers in `mask` left out.
    pub fn moving_bodies(&self, mask: LayerMask) -> Vec<(Entity, Vec3)> {
        let mut out: Vec<(Entity, Vec3)> = (self.records.iter())
            .filter_map(|(entity, record)| {
                let body = self.world.bodies.get(record.body)?;
                let collider = self.world.colliders.get(record.collider?)?;
                let layers = collider.collision_groups().memberships.bits();
                let moves = !body.is_fixed() && !body.is_sleeping();
                (moves && layers & mask.0 != 0).then(|| (*entity, body.linvel()))
            })
            .collect();
        out.sort_unstable_by_key(|(entity, _)| entity.to_bits());
        out
    }

    /// The box round each entity's collider, in world space, and whether its body is moving, for
    /// the entities `wanted` says yes to (told the entity and whether it moves), in entity order.
    pub fn collider_boxes(
        &self,
        wanted: impl Fn(Entity, bool) -> bool,
    ) -> Vec<(Entity, Vec3, Vec3)> {
        let own = self
            .records
            .iter()
            .filter_map(|(e, r)| Some((*e, r.body, r.collider?)));
        let attached = self.attached.iter().filter_map(|(e, a)| {
            let owner = self.records.get(&a.owner)?;
            Some((*e, owner.body, a.collider))
        });
        let mut out: Vec<(Entity, Vec3, Vec3)> = own
            .chain(attached)
            .filter_map(|(entity, body, collider)| {
                let moves = self
                    .world
                    .bodies
                    .get(body)
                    .is_some_and(|b| !b.is_fixed() && !b.is_sleeping());
                if !wanted(entity, moves) {
                    return None;
                }
                let bounds = self.world.colliders.get(collider)?.compute_aabb();
                let (lo, hi) = (bounds.mins, bounds.maxs);
                Some((
                    entity,
                    Vec3::new(lo.x, lo.y, lo.z),
                    Vec3::new(hi.x, hi.y, hi.z),
                ))
            })
            .collect();
        out.sort_by_key(|(entity, _, _)| entity.to_bits());
        out
    }

    /// The body's mass in kilograms, from its colliders' shapes and densities (or `mass`).
    pub fn mass(&self, entity: Entity) -> Option<f32> {
        self.body(entity).map(|b| b.mass())
    }

    /// The body's center of mass in world space.
    pub fn center_of_mass(&self, entity: Entity) -> Option<Vec3> {
        self.body(entity).map(|b| b.center_of_mass())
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
        // Riding: a character that stood on a kinematic body (a lift, a train) goes where the
        // body took the point it stood on, before its own move, turning with it too.
        let mut transform = transform;
        if let Some((ground, then)) = self.platforms.get(&entity).copied()
            && let Some(now) = world_transform(world, ground)
            && (now.translation != then.translation || now.rotation != then.rotation)
        {
            let local = then.rotation.inverse() * (transform.translation - then.translation);
            let carried = now.translation + now.rotation * local;
            let turn = now.rotation * then.rotation.inverse();
            transform.translation = carried;
            transform.rotation = (turn * transform.rotation).normalize();
        }
        let pose = Pose::from_parts(transform.translation, transform.rotation);
        // The character hits what its layer collides with.
        let groups = self
            .world
            .colliders
            .get(collider_handle)?
            .collision_groups();
        // A character that also carries a ragdoll must not walk into its own bones, the same way
        // no other query hits the entity it excludes (see `Physics::bodies_of`).
        let excluded = self.excluded_bodies(Some(entity));
        let not_its_own = |_: ColliderHandle, collider: &rapier3d::geometry::Collider| {
            collider
                .parent()
                .is_none_or(|body| !excluded.contains(&body))
        };
        let filter = QueryFilter::default()
            .exclude_rigid_body(body_handle)
            .exclude_sensors()
            .groups(groups)
            .predicate(&not_its_own);
        // rapier's controller drags a character along a kinematic body it touches (its
        // "kinematic friction", sideways only and only while there are contacts); the riding
        // above already carried it, so the platform's velocity is set aside for this move.
        let ridden = self
            .platforms
            .get(&entity)
            .and_then(|(ground, _)| self.records.get(ground))
            .map(|record| record.body)
            .and_then(|handle| {
                // Its colliders go where its transform is now (the step would put them there),
                // so the character meets the platform where it stands rather than a frame back.
                if let Some((ground, _)) = self.platforms.get(&entity)
                    && let Some(now) = world_transform(world, *ground)
                {
                    let pose = Pose::from_parts(now.translation, now.rotation);
                    let colliders: Vec<ColliderHandle> =
                        self.world.bodies.get(handle)?.colliders().to_vec();
                    for collider in colliders {
                        if let Some(collider) = self.world.colliders.get_mut(collider) {
                            let local = collider.position_wrt_parent().copied().unwrap_or_default();
                            collider.set_position(pose * local);
                        }
                    }
                }
                let body = self.world.bodies.get_mut(handle)?;
                // A position-based kinematic body ignores velocities set on it: it is made
                // velocity-based for the move, and put back as it was after.
                let kind = body.body_type();
                let saved = (body.linvel(), body.angvel());
                body.set_body_type(RigidBodyType::KinematicVelocityBased, false);
                body.set_linvel(Vec3::ZERO, false);
                body.set_angvel(Vec3::ZERO, false);
                Some((handle, kind, saved))
            });
        // A swimmer in deep water swims rather than walks (Phase 52f).
        let desired = self.swim(world, entity, transform.translation, desired, dt);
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

        if let Some((handle, kind, (linvel, angvel))) = ridden
            && let Some(body) = self.world.bodies.get_mut(handle)
        {
            body.set_linvel(linvel, false);
            body.set_angvel(angvel, false);
            body.set_body_type(kind, false);
        }
        let new_translation = transform.translation + movement.translation;
        if let Some(body) = self.world.bodies.get_mut(body_handle) {
            body.set_next_kinematic_translation(new_translation);
            body.set_next_kinematic_rotation(transform.rotation);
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
            t.rotation = moved.rotation;
            let synced = *t;
            if let Some(record) = self.records.get_mut(&entity) {
                record.synced = synced;
            }
        }
        // What it stands on now, when that is a kinematic body: the next move rides it.
        let platform = movement
            .grounded
            .then(|| {
                let options = rapier3d::parry::query::ShapeCastOptions {
                    max_time_of_impact: controller_desc.snap_to_ground.max(0.05) + 0.02,
                    target_distance: 0.0,
                    stop_at_penetration: true,
                    compute_impact_geometry_on_penetration: false,
                };
                let below = Pose::from_parts(new_translation, transform.rotation);
                self.world
                    .cast_shape(&below, Vec3::NEG_Y, &*shape, options, filter)
                    .map(|(handle, _)| handle)
            })
            .flatten()
            .and_then(|handle| {
                let body = self.world.colliders.get(handle)?.parent()?;
                self.world
                    .bodies
                    .get(body)?
                    .is_kinematic()
                    .then(|| self.entity_by_collider.get(&handle).copied())
                    .flatten()
            })
            .and_then(|ground| Some((ground, world_transform(world, ground)?)));
        match platform {
            Some(platform) => {
                self.platforms.insert(entity, platform);
            }
            None => {
                self.platforms.remove(&entity);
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

    /// Makes a character's capsule `half_height` tall (from its centre to each end's centre;
    /// Phase 39d), keeping its feet where they are: a crouch, and standing up again. Growing
    /// is refused, answering `false` and changing nothing, when the taller capsule would
    /// overlap something solid its layer collides with (a low ceiling). Only a capsule
    /// collider on the character's own body resizes.
    pub fn resize_character(
        &mut self,
        world: &mut World,
        entity: Entity,
        half_height: f32,
    ) -> bool {
        self.sync(world);
        let Some(record) = self.records.get(&entity) else {
            return false;
        };
        let (Some(collider_handle), body_handle) = (record.collider, record.body) else {
            return false;
        };
        let Some(Collider(desc)) = world.get::<Collider>(entity).cloned() else {
            return false;
        };
        let ShapeDesc::Capsule {
            half_height: old,
            radius,
        } = desc.shape
        else {
            return false;
        };
        if !(half_height.is_finite() && half_height >= 0.0) {
            return false;
        }
        let Some(transform) = world_transform(world, entity) else {
            return false;
        };
        let up = transform.rotation * Vec3::Y;
        let center = transform.translation + up * (half_height - old);
        if half_height > old {
            let groups = match self.world.colliders.get(collider_handle) {
                Some(collider) => collider.collision_groups(),
                None => return false,
            };
            let excluded = self.excluded_bodies(Some(entity));
            let not_its_own = |_: ColliderHandle, collider: &rapier3d::geometry::Collider| {
                collider
                    .parent()
                    .is_none_or(|body| !excluded.contains(&body))
            };
            let filter = QueryFilter::default()
                .exclude_rigid_body(body_handle)
                .exclude_sensors()
                .groups(groups)
                .predicate(&not_its_own);
            let taller = SharedShape::capsule_y(half_height, radius);
            let blocked = self
                .world
                .intersect_shape(
                    Pose::from_parts(center, transform.rotation),
                    &*taller,
                    filter,
                )
                .next()
                .is_some();
            if blocked {
                return false;
            }
        }
        if let Some(collider) = self.world.colliders.get_mut(collider_handle) {
            collider.set_shape(SharedShape::capsule_y(half_height, radius));
        }
        if let Some(Collider(desc)) = world.get_mut::<Collider>(entity) {
            desc.shape = ShapeDesc::Capsule {
                half_height,
                radius,
            };
        }
        if let Some(body) = self.world.bodies.get_mut(body_handle) {
            body.set_next_kinematic_translation(center);
        }
        let mut moved = transform;
        moved.translation = center;
        if world.has::<Parent>(entity) {
            set_world_transform(world, entity, moved);
        } else if let Some(t) = world.get_mut::<Transform>(entity) {
            t.translation = center;
        }
        if let Some(record) = self.records.get_mut(&entity) {
            record.synced = world_transform(world, entity).unwrap_or(moved);
        }
        true
    }

    /// Casts a ray and returns the closest hit on any layer (sensors are ignored).
    ///
    /// Bodies added since the last [`Physics::step`] are not hit until the next step.
    pub fn raycast(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        exclude: Option<Entity>,
    ) -> Option<RayHit> {
        self.raycast_layers(origin, direction, max_distance, exclude, LayerMask::ALL)
    }

    /// [`Physics::raycast`] that only hits colliders on the layers in `mask`.
    pub fn raycast_layers(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        exclude: Option<Entity>,
        mask: LayerMask,
    ) -> Option<RayHit> {
        let direction = direction.try_normalize()?;
        let ray = Ray::new(origin, direction);
        let on_layers = on_layers(mask);
        let excluded = self.excluded_bodies(exclude);
        let rewound: Vec<(RigidBodyHandle, Pose)> = self
            .rewound
            .iter()
            .filter_map(|(entity, translation, rotation)| {
                let body = self.body_handle(*entity)?;
                Some((body, Pose::from_parts(*translation, *rotation)))
            })
            .filter(|(body, _)| !excluded.contains(body))
            .collect();
        let live = |handle: ColliderHandle, collider: &rapier3d::geometry::Collider| {
            on_layers(handle, collider)
                && collider.parent().is_none_or(|body| {
                    !excluded.contains(&body) && rewound.iter().all(|(b, _)| *b != body)
                })
        };
        let filter = QueryFilter::default().exclude_sensors().predicate(&live);
        let mut best = self
            .world
            .cast_ray_and_get_normal(&ray, max_distance, true, filter)
            .map(|(handle, hit)| (handle, hit.time_of_impact, hit.normal));
        // Rewound bodies: each collider where it sits on the body, the body where it was.
        for (handle, pose) in &rewound {
            let Some(body) = self.world.bodies.get(*handle) else {
                continue;
            };
            let from_body = body.position().inverse();
            for &collider_handle in body.colliders() {
                let Some(collider) = self.world.colliders.get(collider_handle) else {
                    continue;
                };
                if collider.is_sensor() || !on_layers(collider_handle, collider) {
                    continue;
                }
                let at = *pose * (from_body * *collider.position());
                let limit = best.map_or(max_distance, |(_, distance, _)| distance);
                if let Some(hit) = collider
                    .shape()
                    .cast_ray_and_get_normal(&at, &ray, limit, true)
                    && best.is_none_or(|(_, distance, _)| hit.time_of_impact < distance)
                {
                    best = Some((collider_handle, hit.time_of_impact, hit.normal));
                }
            }
        }
        let (handle, distance, normal) = best?;
        Some(RayHit {
            entity: *self.entity_by_collider.get(&handle)?,
            distance,
            point: ray.point_at(distance),
            normal,
            bone: self.bone_of_collider(handle),
        })
    }

    /// Entities whose colliders currently overlap this entity's sensor (or that this
    /// entity's collider overlaps as a sensor).
    pub fn overlapping(&self, entity: Entity) -> Vec<Entity> {
        self.overlapping_layers(entity, LayerMask::ALL)
    }

    /// [`Physics::overlapping`], keeping colliders on the layers in `mask`. Each entity once,
    /// in the entities' order, as [`Physics::overlap_shape`] answers.
    pub fn overlapping_layers(&self, entity: Entity, mask: LayerMask) -> Vec<Entity> {
        let collider = match self.records.get(&entity) {
            Some(record) => record.collider,
            None => self.attached.get(&entity).map(|a| a.collider),
        };
        let Some(collider) = collider else {
            return Vec::new();
        };
        let found = self
            .world
            .intersection_pairs_with(collider)
            .filter(|(.., intersecting)| *intersecting)
            .filter_map(|(h1, _, h2, _, _)| {
                let other = if h1 == collider { h2 } else { h1 };
                let layers = self
                    .world
                    .colliders
                    .get(other)?
                    .collision_groups()
                    .memberships;
                (layers.bits() & mask.0 != 0)
                    .then(|| self.entity_by_collider.get(&other).copied())
                    .flatten()
            })
            .collect();
        queries::entity_order(found)
    }
}

/// `velocity` with the components along locked axes removed.
fn unlocked(velocity: Vec3, locks: AxisLocks) -> Vec3 {
    Vec3::new(
        if locks.x { 0.0 } else { velocity.x },
        if locks.y { 0.0 } else { velocity.y },
        if locks.z { 0.0 } else { velocity.z },
    )
}

/// A query predicate passing colliders on the layers in `mask`, whatever those layers collide
/// with (rapier's group test would also require the collider to collide with the query).
fn on_layers(mask: LayerMask) -> impl Fn(ColliderHandle, &rapier3d::geometry::Collider) -> bool {
    move |_, collider| collider.collision_groups().memberships.bits() & mask.0 != 0
}

/// Every entity whose world transform may have changed since the change tick `since`: those
/// whose `Transform` or `Parent` was written at or after it, and their descendants.
///
/// At or after, not after: without a schedule to advance the tick, a change made in the same
/// tick as the last sync would otherwise go unseen. That only ever checks a body too many.
fn moved_since(world: &World, since: u64) -> HashSet<Entity> {
    let after = since.saturating_sub(1);
    let roots: Vec<Entity> = world
        .query_ref_filtered_since::<Entity, ackee_ecs::Changed<Transform>>(after)
        .chain(world.query_ref_filtered_since::<Entity, ackee_ecs::Changed<Parent>>(after))
        .collect();
    let mut moved = HashSet::with_capacity(roots.len());
    for root in roots {
        if moved.contains(&root) {
            continue;
        }
        moved.extend(ackee_scene::hierarchy::with_descendants(world, root));
    }
    moved
}

/// The nearest ancestor of `entity` with a `RigidBody`.
fn body_ancestor(world: &World, entity: Entity) -> Option<Entity> {
    let mut current = world.get::<Parent>(entity)?.0;
    loop {
        if world.has::<RigidBody>(current) {
            return Some(current);
        }
        current = world.get::<Parent>(current)?.0;
    }
}

/// Where `child` sits relative to `owner`, without scale (collider sizes are absolute).
fn offset_from(world: &World, owner: Entity, child: Entity) -> Option<Pose> {
    let owner = world_transform(world, owner)?;
    let child = world_transform(world, child)?;
    let inverse = owner.rotation.inverse();
    Some(Pose::from_parts(
        inverse * (child.translation - owner.translation),
        (inverse * child.rotation).normalize(),
    ))
}

fn combine_rule(rule: CombineRule) -> CoefficientCombineRule {
    match rule {
        CombineRule::Average => CoefficientCombineRule::Average,
        CombineRule::Min => CoefficientCombineRule::Min,
        CombineRule::Multiply => CoefficientCombineRule::Multiply,
        CombineRule::Max => CoefficientCombineRule::Max,
    }
}

/// A rapier height field from rows of heights along Z (see [`ShapeDesc::HeightField`]).
fn height_field(
    size: [f32; 3],
    rows: u32,
    columns: u32,
    heights: &[f32],
) -> Result<ColliderBuilder, String> {
    let (rows, columns) = (rows as usize, columns as usize);
    if rows < 2 || columns < 2 {
        return Err(format!(
            "a height field needs at least 2 rows and columns, not {rows}x{columns}"
        ));
    }
    if heights.len() != rows * columns {
        return Err(format!(
            "a {rows}x{columns} height field needs {} heights, not {}",
            rows * columns,
            heights.len()
        ));
    }
    if heights.iter().any(|h| !h.is_finite()) {
        return Err("a height field's heights must be finite".into());
    }
    // rapier stores the grid column by column.
    let mut data = vec![0.0; rows * columns];
    for row in 0..rows {
        for column in 0..columns {
            data[row + column * rows] = heights[row * columns + column];
        }
    }
    Ok(ColliderBuilder::heightfield(
        rapier3d::parry::utils::Array2::new(rows, columns, data),
        Vec3::from(size),
    ))
}

/// FNV-1a, 64 bits: stable across platforms and Rust versions, unlike `DefaultHasher`.
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv {
    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }
}

/// Rotation helper for tests and gameplay: yaw (radians) around +Y.
pub fn yaw(radians: f32) -> Quat {
    Quat::from_rotation_y(radians)
}
