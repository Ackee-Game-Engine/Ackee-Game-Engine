//! Strand hair in a running world: the grooms a scene or a character names, where they are
//! rooted, what they collide with and which simulation moves them.
//!
//! The renderer knows how to draw a groom and how to step one in a compute pass; it does not
//! know which entity wears which, where the scalp is this tick, or what a head is shaped like.
//! That is this module. A character's `hair` list and an entity's `hair:` block both become
//! [`HairRenderer`]s with a [`HairSimulation`] beside them, and [`update_hair`] keeps their
//! root, their collision capsules and their wind current every fixed tick.
//!
//! **One groom per entity.** An ECS holds one component of a type per entity and a person has
//! four grooms -- scalp hair, brows, lashes, a beard -- so a character's grooms live on child
//! entities of their own, one each, parented to the character and carrying nothing but the
//! hair. The renderer resolves [`HairRoot::Joint`] against the *owning* entity's skinning
//! palette, and a child entity has no palette, so those children are rooted with
//! [`HairRoot::Transform`] which this module rewrites every tick from the joint's model-space
//! transform. That costs one matrix per groom per tick and is exactly what the palette would
//! have given. Hair a scene puts on an entity that has its own skeleton needs none of that and
//! uses [`HairRoot::Joint`], which is the renderer's own path.
//!
//! **Which simulation.** [`HairModeDesc`] chooses, per scene. The renderer's compute
//! simulation is free on a Full-tier GPU and is not something the engine can hash; the CPU one
//! ([`ackee_anim::xpbd::StrandSim`]) costs a few hundred microseconds a head, repeats bit for
//! bit and goes into the simulation report. `Auto` -- the default -- takes the renderer's where
//! there is one with compute, and the CPU's headless, on a Downlevel device, and in a player
//! built for deterministic physics.
//!
//! **Determinism.** [`update_hair`] is an exclusive `FixedUpdate` system that walks its
//! entities in [`Entity::to_bits`] order, reads the fixed step and nothing else, and steps
//! every strand from the pose the tick ended with. Nothing here looks at the frame time, the
//! camera or a thread count, so `ACKEE_THREADS=1` and the default agree to the bit.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use ackee_anim::xpbd::{Capsule, StrandSettings, StrandSim, particle_hash};
use ackee_asset::animation::Skeleton;
use ackee_core::FixedTime;
use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_ragdoll::{HumanoidBone, RagdollShape, Side};
use ackee_render::animation::Animator;
use ackee_render::{
    GroomData, HAIR_POINTS, HairCapsule, HairMaterial, HairPhysics, HairRenderer, HairRoot,
    MAX_HAIR_CAPSULES, Renderer,
};
use ackee_scene::character::CharacterHair;
use ackee_scene::format::{EntityDesc, HairDesc, HairMaterialDesc, HairModeDesc, HairPhysicsDesc};
use ackee_scene::{Name, Transform};

use crate::characters::{Character, world_matrix};

/// How far a root may move in one fixed tick before it counts as a teleport rather than a walk.
///
/// A sprinting character covers about a tenth of a metre a tick and a car half of one, so a
/// quarter of a metre is comfortably above anything that is still travel and comfortably below
/// anything that is a cut to another room. A teleport resets the strands onto the new scalp
/// instead of letting them whip across the world at a hundred metres a second, which is what
/// an unconstrained distance constraint would do with the old positions.
const TELEPORT: f32 = 0.25;

/// The wind every groom (and, in Phase 21, every cloth) feels, in metres a second, world space.
///
/// A resource rather than a scene setting because it is weather: Phase 21 drives it from the
/// sky and the time of day. Zero -- the default -- is still air, which is what every scene
/// written before there was weather gets.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Wind(pub Vec3);

/// What the hair did this tick, for tests and for the profiler.
///
/// The renderer has [`ackee_render::HairStats`] for what a *frame* drew; this is the engine's
/// side of it, which is what says that the compute simulation was advanced once per fixed tick
/// rather than once per frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HairCounters {
    /// Fixed ticks the engine handed to [`Renderer::step_hair`].
    pub gpu_steps: u64,
    /// Fixed ticks the engine stepped a [`StrandSim`] on.
    pub cpu_steps: u64,
    /// Grooms in the world, simulated or not.
    pub grooms: u32,
    /// Of those, the ones the CPU moves and the report hashes.
    pub cpu_grooms: u32,
}

/// A capsule of the ragdoll, in its own bone's space.
///
/// Kept per bone rather than per groom because the pose moves every tick and the shape does
/// not: the tick multiplies these by the joint's model-space transform and has its collision
/// volumes, without going near the physics world.
#[derive(Debug, Clone, Copy, PartialEq)]
struct BoneCapsule {
    joint: usize,
    a: Vec3,
    b: Vec3,
    radius: f32,
}

/// What a groom's root turned out to be.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Binding {
    /// Not looked up yet. A groom's joint may be on the entity above it, and that entity is
    /// not the parent of this one until the whole scene tree has been spawned, so the lookup
    /// waits for the first tick exactly as a [`crate::characters::Socket`]'s does.
    Pending,
    /// A joint of the owner's skeleton.
    Joint(usize),
    /// The owner's own transform: hair on something that is not skinned at all.
    Transform,
    /// Named a joint nothing has. Said once, then left alone.
    Missing,
}

/// The engine's half of one groom: where it is rooted, what it collides with, and the strand
/// simulation when the engine is the one stepping it.
///
/// Sits beside the [`HairRenderer`] on the same entity, and on its own on a headless world,
/// where there is no renderer to hold a groom and the simulation is the whole of the hair.
pub struct HairSimulation {
    /// The groom file, relative to the asset directory: what the report names it after.
    groom: String,
    /// The same file as the cache keyed it, so a despawn can give the buffers back without
    /// having to work out where the world's assets are.
    path: std::path::PathBuf,
    /// The entity whose skeleton the groom rides: the character, for a groom on a child of
    /// one, and the entity itself for hair a scene put on one entity.
    owner: Entity,
    /// The joint the groom asked for, by name.
    joint: Option<String>,
    binding: Binding,
    /// The resampled rest guides, `guide * HAIR_POINTS + k`, in the root joint's space. The
    /// renderer's own [`ackee_render::build_groom`] produced them, so the two simulations start
    /// from the same points whether or not there is a device.
    rest: Arc<[Vec3]>,
    /// What the groom collides with, in the bones' own spaces. Empty for a skeleton whose
    /// joints play no recognisable humanoid role.
    capsules: Vec<BoneCapsule>,
    settings: StrandSettings,
    /// The same numbers the renderer's compute simulation is given, so the two paths are one
    /// groom under two engines rather than two grooms.
    physics: HairPhysics,
    sim: Option<StrandSim>,
    /// Where the root was last tick, to tell a walk from a cut.
    previous_root: Option<Mat4>,
    /// Whether the strands move at all. False for brows and lashes.
    simulate: bool,
    /// Whether the engine moves them, rather than the renderer's compute pass.
    cpu: bool,
    /// This tick's world-space guide points, handed to the renderer and hashed into the report.
    positions: Option<Arc<[Vec3]>>,
    hash: u64,
}

impl Component for HairSimulation {}

impl std::fmt::Debug for HairSimulation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HairSimulation")
            .field("groom", &self.groom)
            .field("owner", &self.owner)
            .field("joint", &self.joint)
            .field("binding", &self.binding)
            .field("guides", &(self.rest.len() / HAIR_POINTS))
            .field("capsules", &self.capsules.len())
            .field("simulate", &self.simulate)
            .field("cpu", &self.cpu)
            .finish_non_exhaustive()
    }
}

impl HairSimulation {
    /// The groom file this is, relative to the asset directory.
    pub fn groom(&self) -> &str {
        &self.groom
    }

    /// The groom file as the asset cache holds it.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The entity whose skeleton the groom rides.
    pub fn owner(&self) -> Entity {
        self.owner
    }

    /// The joint of the owner's skeleton the groom is rooted to, once the name has been looked
    /// up. `None` for a groom rooted to the entity's transform.
    pub fn joint(&self) -> Option<usize> {
        match self.binding {
            Binding::Joint(index) => Some(index),
            _ => None,
        }
    }

    /// The numbers both simulations are given, as the scene or the character file set them.
    pub fn physics(&self) -> HairPhysics {
        self.physics
    }

    /// Whether the strands move.
    pub fn simulated(&self) -> bool {
        self.simulate
    }

    /// Whether the engine steps them, which is also whether they are in the report.
    pub fn on_cpu(&self) -> bool {
        self.cpu && self.simulate
    }

    /// This tick's guide points in world space, `guide * HAIR_POINTS + k`. Empty until the
    /// first tick, and always empty where the renderer is the one stepping the groom.
    pub fn positions(&self) -> &[Vec3] {
        self.positions.as_deref().unwrap_or(&[])
    }

    /// The rest guides, in the root joint's space.
    pub fn rest(&self) -> &[Vec3] {
        &self.rest
    }

    /// How many guide strands the groom has.
    pub fn guide_count(&self) -> usize {
        self.rest.len() / HAIR_POINTS
    }

    /// [`particle_hash`] of this tick's points, which is what the simulation report records.
    /// Zero for a groom the engine does not step.
    pub fn hash(&self) -> u64 {
        self.hash
    }

    /// Puts the strands back on the scalp and forgets their motion, as a teleport does.
    /// The next tick works it out; nothing is needed here but the flag.
    pub fn teleport(&mut self) {
        self.previous_root = None;
    }
}

/// Which simulation a world's hair uses, once the scene's wish and the device have both been
/// taken into account.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HairMode {
    /// What the scene asked for.
    pub wanted: HairModeDesc,
}

impl HairMode {
    /// Whether the engine steps the strands.
    ///
    /// `Cpu` always, `Gpu` only where there is no compute simulation to fall back from, and
    /// `Auto` wherever the renderer's would not run or would not repeat: headless, on a
    /// WebGL2-class device, and in a player built for deterministic physics, where a hash that
    /// two machines agree on is the whole point of the build.
    pub fn on_cpu(&self, world: &World) -> bool {
        let compute = world.resource::<Renderer>().is_some_and(|renderer| {
            let caps = renderer.caps();
            caps.compute_shaders && caps.storage_buffers
        });
        match self.wanted {
            HairModeDesc::Cpu => true,
            HairModeDesc::Gpu => !compute,
            HairModeDesc::Auto => !compute || cfg!(feature = "deterministic"),
        }
    }
}

/// The scene's hair mode, as [`crate::game::apply_environment`] recorded it.
fn mode(world: &World) -> HairMode {
    world.resource::<HairMode>().copied().unwrap_or_default()
}

// ----- Spawning ---------------------------------------------------------------------------

/// Gives a spawned entity the grooms it and its character name.
///
/// Called at the end of the entity's spawn, after the animator is on it, so the skeleton the
/// joints are looked up against is the one the entity will be posed with. A character's grooms
/// become children; an entity's own `hair:` block goes on the entity itself.
pub(crate) fn attach_hair(world: &mut World, entity: Entity, desc: &EntityDesc, asset_root: &Path) {
    let character = world.get::<Character>(entity).map(|c| c.asset.clone());
    if let Some(asset) = character {
        for (slot, hair) in asset.hair.iter().enumerate() {
            attach_character_groom(world, entity, slot, hair, asset_root);
        }
    }
    if let Some(hair) = &desc.hair {
        attach_entity_groom(world, entity, hair, asset_root);
    }
}

/// One of a character's grooms, on a child entity of its own.
fn attach_character_groom(
    world: &mut World,
    owner: Entity,
    slot: usize,
    hair: &CharacterHair,
    asset_root: &Path,
) {
    let Some((path, (handle, rest))) = groom_asset(world, asset_root, &hair.groom) else {
        return;
    };
    let mut material = hair.look.map(hair_material).unwrap_or_default();
    if let Some(colour) = hair.colour {
        material.root_colour = Some(colour.root);
        material.tip_colour = Some(colour.tip);
    }
    let physics = hair.physics.map(hair_physics).unwrap_or_default();
    // A groom that says nothing is judged by what it is: brows and lashes hold the shape they
    // were groomed in, and everything else swings. A file that says either way is obeyed.
    let simulate = hair.simulate.unwrap_or_else(|| swings(&hair.groom));
    let child = world.spawn();
    let _ = world.insert(child, Transform::default());
    install(
        world,
        child,
        owner,
        GroomInstall {
            groom: hair.groom.clone(),
            path,
            joint: Some(hair.joint.clone()),
            handle,
            rest,
            material,
            physics,
            simulate,
        },
    );
    if let Err(error) = ackee_scene::hierarchy::set_parent(world, child, Some(owner), false) {
        ackee_core::log::error!(%error, groom = %hair.groom, "cannot parent a groom");
        world.despawn(child);
        return;
    }
    ackee_core::log::debug!(groom = %hair.groom, slot, "a character's groom");
}

/// The groom a scene put on an entity, on that entity.
fn attach_entity_groom(world: &mut World, entity: Entity, hair: &HairDesc, asset_root: &Path) {
    let Some((path, (handle, rest))) = groom_asset(world, asset_root, &hair.groom) else {
        return;
    };
    install(
        world,
        entity,
        entity,
        GroomInstall {
            groom: hair.groom.clone(),
            path,
            joint: hair.joint.clone(),
            handle,
            rest,
            material: hair.material.map(hair_material).unwrap_or_default(),
            physics: hair.physics.map(hair_physics).unwrap_or_default(),
            simulate: hair.simulate,
        },
    );
}

/// Everything one groom needs on the entity that will wear it.
struct GroomInstall {
    groom: String,
    path: std::path::PathBuf,
    joint: Option<String>,
    handle: Option<ackee_core::Handle<ackee_render::GpuGroom>>,
    rest: Arc<[Vec3]>,
    material: HairMaterial,
    physics: HairPhysics,
    simulate: bool,
}

/// Puts the components on an entity. Headless (no renderer, so no groom handle) it is the
/// simulation alone, which is what keeps a replay and a parity run playing out on a server.
fn install(world: &mut World, entity: Entity, owner: Entity, groom: GroomInstall) {
    let cpu = mode(world).on_cpu(world);
    let settings = strand_settings(&groom.physics);
    let sim = (cpu && groom.simulate)
        .then(|| StrandSim::new(&groom.rest, &first_points(groom.rest.len())));
    if let Some(handle) = groom.handle {
        let _ = world.insert(
            entity,
            HairRenderer {
                groom: handle,
                material: groom.material,
                physics: groom.physics,
                root: HairRoot::default(),
                capsules: Vec::new(),
                guides: None,
                // Where the engine hands the points in, the renderer takes them as given and
                // never steps them; saying so as well keeps the stats honest.
                simulate: groom.simulate && !cpu,
                wind: Vec3::ZERO,
                visible: true,
            },
        );
    }
    let _ = world.insert(
        entity,
        HairSimulation {
            groom: groom.groom,
            path: groom.path,
            owner,
            joint: groom.joint,
            binding: Binding::Pending,
            rest: groom.rest,
            capsules: Vec::new(),
            settings,
            physics: groom.physics,
            sim,
            previous_root: None,
            simulate: groom.simulate,
            cpu,
            positions: None,
            hash: 0,
        },
    );
}

/// Whether a groom of this name is hair that moves.
///
/// Brows and lashes are grooms like any other and are the two that must not swing: a hundred
/// strands a centimetre long, pinned to the skin, that would read as an insect if they did.
/// The name is what says which is which, because nothing else does -- the file is a list of
/// strands either way.
fn swings(groom: &str) -> bool {
    let name = groom
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(groom)
        .to_ascii_lowercase();
    !(name.contains("brow") || name.contains("lash"))
}

/// A groom's points, one strand every [`HAIR_POINTS`], as `StrandSim::new` wants them.
fn first_points(points: usize) -> Vec<u32> {
    (0..points / HAIR_POINTS)
        .map(|guide| (guide * HAIR_POINTS) as u32)
        .collect()
}

/// The renderer's material, from a scene's description of one.
fn hair_material(desc: HairMaterialDesc) -> HairMaterial {
    HairMaterial {
        root_colour: desc.root_colour,
        tip_colour: desc.tip_colour,
        cuticle_tilt: desc.cuticle_tilt,
        longitudinal_roughness: desc.longitudinal_roughness,
        azimuthal_roughness: desc.azimuthal_roughness,
        ior: desc.ior,
        specular: desc.specular,
        scatter: desc.scatter,
        scatter_depth: desc.scatter_depth,
        width_scale: desc.width_scale,
        card_width: desc.card_width,
        self_shadow: desc.self_shadow,
        lod_cards: desc.lod_cards,
        lod_strands: desc.lod_strands,
    }
}

/// The renderer's physics, from a scene's description of them.
fn hair_physics(desc: HairPhysicsDesc) -> HairPhysics {
    HairPhysics {
        shape: desc.shape,
        damping: desc.damping,
        gravity: Vec3::from(desc.gravity),
        wind: desc.wind,
        substeps: desc.substeps,
        iterations: desc.iterations,
        collision_margin: desc.collision_margin,
        friction: desc.friction,
    }
}

/// The CPU simulation's settings, from the same numbers the compute one is given.
fn strand_settings(physics: &HairPhysics) -> StrandSettings {
    StrandSettings {
        shape: physics.shape,
        wind: physics.wind,
        seed: 0,
        step: ackee_anim::xpbd::StepSettings {
            gravity: physics.gravity,
            damping: physics.damping,
            substeps: physics.substeps,
            iterations: physics.iterations,
            collision_margin: physics.collision_margin,
            friction: physics.friction,
        },
    }
}

/// Reads a groom, uploads it once per file, and gives back its handle (where there is a
/// renderer) and its rest guides.
///
/// The guides come from [`ackee_render::build_groom`] rather than from the renderer, so a
/// headless world resamples exactly what a windowed one uploaded: the function is pure, takes
/// only the file, and is the same one `upload_groom` writes its buffers from.
fn groom_asset(
    world: &mut World,
    asset_root: &Path,
    groom: &str,
) -> Option<(std::path::PathBuf, crate::game::SharedGroomAsset)> {
    let path = asset_root.join(groom);
    if let Some(shared) = crate::game::cached_groom(world, &path) {
        return Some((path, shared));
    }
    let bytes = match ackee_vfs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            ackee_core::log::error!(%error, groom, "cannot read a groom");
            return None;
        }
    };
    let data = match GroomData::named(&bytes, groom) {
        Ok(data) => data,
        Err(error) => {
            ackee_core::log::error!(%error, groom, "cannot read a groom");
            return None;
        }
    };
    let rest: Arc<[Vec3]> = ackee_render::build_groom(&data).guides.into();
    let handle = world
        .resource_mut::<Renderer>()
        .map(|renderer| renderer.upload_groom(&data));
    crate::game::cache_groom(world, &path, handle, rest.clone());
    Some((path, (handle, rest)))
}

// ----- The fixed-step system --------------------------------------------------------------

/// What one groom needs from the world before it can be stepped.
struct HairInput {
    entity: Entity,
    /// The root in the owner's model space: what the renderer is told, and half of what the
    /// simulation is stepped with.
    root_model: Mat4,
    /// The owner's place in the world.
    owner_world: Mat4,
    /// The capsules in the owner's model space, for the renderer.
    model_capsules: Vec<HairCapsule>,
    /// The same in world space, for the simulation.
    world_capsules: Vec<Capsule>,
    /// The joint and its bind-space global, where the groom may use the renderer's own root:
    /// the entity owns the skeleton, so the palette the renderer already has can be undone
    /// back to the joint's model-space transform without anything being pushed in per frame.
    renderer_root: Option<(u32, Mat4)>,
}

/// Steps every groom by one fixed tick and keeps the renderer's copy current.
///
/// **Where in the schedule.** After the ragdoll read-back, which is the point at which the
/// tick's pose is final: the animation graph has played, the rig has corrected it and a limp
/// character's bones have been read back out of the physics world. Hair follows the head, and
/// the head is not where it ends up until all three have happened. Sockets are hung off the
/// same pose for the same reason, one stage later in the frame.
pub fn update_hair(world: &mut World) {
    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &HairSimulation)>()
        .map(|(entity, _)| entity)
        .collect();
    if entities.is_empty() {
        return;
    }
    entities.sort_unstable_by_key(|entity| entity.to_bits());
    let step = world
        .resource::<FixedTime>()
        .map_or(0.0, FixedTime::step_secs);
    let wind = world.resource::<Wind>().map_or(Vec3::ZERO, |w| w.0);

    for &entity in &entities {
        bind(world, entity);
    }

    // Read the world first and step afterwards: a groom needs its owner's pose, its owner's
    // place in the world and its own component at once, and a component borrow reaches one.
    let mut poses: HashMap<Entity, (Arc<Vec<Mat4>>, Mat4)> = HashMap::new();
    let mut inputs: Vec<HairInput> = Vec::with_capacity(entities.len());
    for &entity in &entities {
        let Some(hair) = world.get::<HairSimulation>(entity) else {
            continue;
        };
        let (owner, binding) = (hair.owner, hair.binding);
        if binding == Binding::Missing {
            continue;
        }
        let bones = hair.capsules.clone();
        let (globals, owner_world) = match poses.get(&owner) {
            Some(found) => found.clone(),
            None => {
                let globals = world
                    .get::<Animator>(owner)
                    .map_or_else(Vec::new, |a| a.skeleton().global_poses(&a.final_pose()));
                let found = (Arc::new(globals), world_matrix(world, owner));
                poses.insert(owner, found.clone());
                found
            }
        };
        let root_model = match binding {
            Binding::Joint(index) => globals.get(index).copied().unwrap_or(Mat4::IDENTITY),
            _ => Mat4::IDENTITY,
        };
        let renderer_root = match (binding, entity == owner) {
            (Binding::Joint(index), true) => world
                .get::<Animator>(owner)
                .and_then(|a| a.skeleton().inverse_bind.get(index).map(Mat4::inverse))
                .zip(u32::try_from(index).ok())
                .map(|(bind_global, index)| (index, bind_global)),
            _ => None,
        };
        let scale = model_scale(owner_world);
        let (mut model_capsules, mut world_capsules) = (Vec::new(), Vec::new());
        for bone in &bones {
            let Some(global) = globals.get(bone.joint) else {
                continue;
            };
            let (a, b) = (
                global.transform_point3(bone.a),
                global.transform_point3(bone.b),
            );
            model_capsules.push(HairCapsule {
                a,
                b,
                radius: bone.radius,
            });
            world_capsules.push(Capsule {
                a: owner_world.transform_point3(a),
                b: owner_world.transform_point3(b),
                radius: bone.radius * scale,
            });
        }
        inputs.push(HairInput {
            entity,
            root_model,
            owner_world,
            model_capsules,
            world_capsules,
            renderer_root,
        });
    }

    let mut counters = HairCounters::default();
    let mut on_the_gpu = false;
    for input in inputs {
        counters.grooms += 1;
        let Some(hair) = world.get_mut::<HairSimulation>(input.entity) else {
            continue;
        };
        let root = input.owner_world * input.root_model;
        let points = step_one(hair, root, &input.world_capsules, wind, step);
        if points.is_some() {
            counters.cpu_grooms += 1;
        }
        on_the_gpu |= !hair.cpu && hair.simulate;
        let simulate = hair.simulate && !hair.cpu;
        let Some(renderer) = world.get_mut::<HairRenderer>(input.entity) else {
            continue;
        };
        renderer.root = match input.renderer_root {
            Some((index, bind_global)) => HairRoot::Joint { index, bind_global },
            // A child entity has no palette of its own, so the joint's model-space transform
            // is written out here instead. It is the same matrix either way.
            None => HairRoot::Transform(input.root_model),
        };
        renderer.capsules = input.model_capsules;
        renderer.capsules.truncate(MAX_HAIR_CAPSULES);
        renderer.wind = wind;
        renderer.simulate = simulate;
        renderer.guides = points;
    }
    if counters.cpu_grooms > 0 {
        counters.cpu_steps = 1;
    }
    // The compute simulation is advanced once per fixed tick, by the tick's own step, rather
    // than by however long a frame took: `step_hair` accumulates, so several ticks in one
    // frame come out as one longer step and a frame with none leaves the hair still.
    if on_the_gpu
        && step > 0.0
        && let Some(renderer) = world.resource_mut::<Renderer>()
    {
        renderer.step_hair(step);
        counters.gpu_steps = 1;
    }
    match world.resource_mut::<HairCounters>() {
        Some(totals) => {
            totals.gpu_steps += counters.gpu_steps;
            totals.cpu_steps += counters.cpu_steps;
            totals.grooms = counters.grooms;
            totals.cpu_grooms = counters.cpu_grooms;
        }
        None => {
            world.insert_resource(counters);
        }
    }
}

/// Steps one groom, and gives back the world-space points where the engine is the one moving
/// it.
fn step_one(
    hair: &mut HairSimulation,
    root: Mat4,
    capsules: &[Capsule],
    wind: Vec3,
    step: f32,
) -> Option<Arc<[Vec3]>> {
    let Some(sim) = hair.sim.as_mut() else {
        hair.previous_root = Some(root);
        return None;
    };
    // The first tick, and any tick the scalp jumped across the world: put the strands on the
    // scalp and forget their motion, rather than letting a distance constraint drag them there
    // at the speed the jump implies.
    let teleported = hair.previous_root.is_none_or(|previous| {
        previous.w_axis.truncate().distance(root.w_axis.truncate()) > TELEPORT
    });
    match teleported {
        true => sim.reset(root),
        false => sim.step(root, capsules, wind, &hair.settings, step),
    }
    hair.previous_root = Some(root);
    let points: Arc<[Vec3]> = sim.positions().into();
    hair.hash = particle_hash(&points);
    hair.positions = Some(points.clone());
    Some(points)
}

/// The scale a world matrix applies, for the capsule radii that go with it.
fn model_scale(matrix: Mat4) -> f32 {
    matrix.x_axis.truncate().length()
}

/// Resolves a groom's joint against its owner, and builds the capsules it collides with.
///
/// The lookup waits for a tick because a groom's joint may be on the entity *above* it and
/// that entity is not this one's parent until the whole scene tree has been spawned -- the
/// same reason a socket binds late.
fn bind(world: &mut World, entity: Entity) {
    let Some(hair) = world.get::<HairSimulation>(entity) else {
        return;
    };
    if hair.binding != Binding::Pending {
        return;
    }
    let (owner, joint) = (hair.owner, hair.joint.clone());
    let Some(name) = joint else {
        if let Some(hair) = world.get_mut::<HairSimulation>(entity) {
            hair.binding = Binding::Transform;
        }
        return;
    };
    // The entity's own skeleton, else the one above it: a mane on a horse's own skeleton and a
    // wig on a hat stand's parent are the same block in a scene file.
    let owner = match world.get::<Animator>(owner).is_some() {
        true => Some(owner),
        false => ackee_scene::hierarchy::parent(world, entity)
            .filter(|parent| world.get::<Animator>(*parent).is_some()),
    };
    let found = owner.and_then(|owner| {
        let animator = world.get::<Animator>(owner)?;
        let index = animator.skeleton().joint_index(&name)?;
        Some((owner, index, animator.skeleton().clone()))
    });
    let Some((owner, index, skeleton)) = found else {
        ackee_core::log::warn!(
            joint = %name,
            "no joint of that name for a groom; it stays where it was groomed",
        );
        if let Some(hair) = world.get_mut::<HairSimulation>(entity) {
            hair.binding = Binding::Missing;
        }
        return;
    };
    let capsules = collision_capsules(world, owner, &skeleton);
    if let Some(hair) = world.get_mut::<HairSimulation>(entity) {
        hair.owner = owner;
        hair.binding = Binding::Joint(index);
        hair.capsules = capsules;
    }
}

/// The bones a groom collides with: the head, the neck, the chest and spine, and both upper
/// arms, from the character's ragdoll file or from the one its skeleton suggests.
///
/// Those six and no more. A groom whose simulation collided with a whole skeleton would cost
/// what the rig costs rather than what the hair costs, and a hand is not something hair ever
/// reaches. A skeleton whose joints play no recognisable humanoid role gets none, and its hair
/// simulates and passes through whatever it is growing on -- which is the right answer for a
/// creature nobody has told the engine the shape of.
fn collision_capsules(world: &World, owner: Entity, skeleton: &Skeleton) -> Vec<BoneCapsule> {
    let generated;
    let asset = match world.get::<ackee_ragdoll::Ragdoll>(owner) {
        Some(ragdoll) => ragdoll.asset.as_ref(),
        None => {
            generated = ackee_ragdoll::generate(skeleton, None, &Default::default());
            match &generated {
                Some(asset) => asset,
                None => return Vec::new(),
            }
        }
    };
    let mut found: Vec<(u8, BoneCapsule)> = Vec::new();
    for bone in &asset.bones {
        let Some(rank) = rank(HumanoidBone::from_name(&bone.bone)) else {
            continue;
        };
        let Some(joint) = skeleton.joint_index(&bone.bone) else {
            continue;
        };
        found.push((rank, capsule_of(bone, joint)));
    }
    // Nearest the scalp first, so the truncation below keeps the head and drops an arm rather
    // than the other way about.
    found.sort_by_key(|(rank, capsule)| (*rank, capsule.joint));
    found.truncate(MAX_HAIR_CAPSULES);
    found.into_iter().map(|(_, capsule)| capsule).collect()
}

/// How close to the scalp a humanoid bone is, and `None` for one hair never touches.
fn rank(bone: Option<HumanoidBone>) -> Option<u8> {
    Some(match bone? {
        HumanoidBone::Head => 0,
        HumanoidBone::Neck => 1,
        HumanoidBone::Chest => 2,
        HumanoidBone::Spine => 3,
        HumanoidBone::UpperArm(Side::Left) => 4,
        HumanoidBone::UpperArm(Side::Right) => 5,
        _ => return None,
    })
}

/// One ragdoll bone's shape as a capsule in that bone's space.
///
/// A box (the hips, the spine and the chest are boxes) becomes a capsule along its longest
/// axis, as thick as the mean of the other two half extents: hair sliding over a chest wants a
/// rounded obstacle, and the corners a box would add are corners no strand should catch on.
fn capsule_of(bone: &ackee_ragdoll::RagdollBoneDesc, joint: usize) -> BoneCapsule {
    let offset = Vec3::from(bone.offset);
    let [x, y, z] = bone.rotation.map(f32::to_radians);
    let rotation = ackee_core::math::Quat::from_euler(ackee_core::math::EulerRot::XYZ, x, y, z);
    let (half, radius) = match bone.shape {
        RagdollShape::Capsule {
            half_height,
            radius,
        } => (Vec3::Y * half_height, radius),
        RagdollShape::Sphere { radius } => (Vec3::ZERO, radius),
        RagdollShape::Box { half_extents } => {
            let extents = Vec3::from(half_extents);
            let axis = match (extents.x, extents.y, extents.z) {
                (x, y, z) if x >= y && x >= z => Vec3::X,
                (_, y, z) if y >= z => Vec3::Y,
                _ => Vec3::Z,
            };
            let along = extents.dot(axis);
            let across = (extents.dot(Vec3::ONE) - along) * 0.5;
            (axis * (along - across).max(0.0), across)
        }
    };
    let along = rotation * half;
    BoneCapsule {
        joint,
        a: offset - along,
        b: offset + along,
        radius,
    }
}

// ----- What the report records ------------------------------------------------------------

/// Every CPU-simulated groom in the world, by the name the report gives it.
///
/// A groom on a named entity is that name. A character's grooms are on children of their own,
/// which are not scene entities and have no names, so they are the character's name and the
/// groom file's stem: `Hero/bob`. Two characters wearing one groom are told apart by the first
/// half and two grooms on one character by the second, which is what a report is for.
pub fn hair_hashes(world: &World) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for (entity, hair) in world.query_ref::<(Entity, &HairSimulation)>() {
        if !hair.on_cpu() || hair.positions.is_none() {
            continue;
        }
        let key = match world.get::<Name>(entity) {
            Some(name) => name.0.clone(),
            None => {
                let owner = world.get::<Name>(hair.owner).map(|name| name.0.as_str());
                format!("{}/{}", owner.unwrap_or("hair"), stem(&hair.groom))
            }
        };
        out.insert(key, hair.hash);
    }
    out
}

/// A groom path's file name without its `.ackhair`.
fn stem(groom: &str) -> &str {
    let name = groom.rsplit(['/', '\\']).next().unwrap_or(groom);
    name.strip_suffix(ackee_scene::character::GROOM_SUFFIX)
        .unwrap_or(name)
}

/// The grooms a character is wearing, in the order its file names them.
///
/// The child entities are the engine's own and carry no scene id, so this is how gameplay and
/// the tests reach them.
pub fn grooms_of(world: &World, owner: Entity) -> Vec<Entity> {
    let mut found: Vec<Entity> = world
        .query_ref::<(Entity, &HairSimulation)>()
        .filter(|(entity, hair)| hair.owner == owner && *entity != owner)
        .map(|(entity, _)| entity)
        .collect();
    found.sort_unstable_by_key(|entity| entity.to_bits());
    if world.has::<HairSimulation>(owner) {
        found.insert(0, owner);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brows_and_lashes_are_the_grooms_that_hold_their_shape() {
        assert!(swings("hair/bob.ackhair"));
        assert!(swings("Ada.ponytail.ackhair"));
        assert!(!swings("Ada.brows.ackhair"));
        assert!(!swings("hair/Lashes.ackhair"));
        assert!(!swings("eyebrows.ackhair"));
    }

    #[test]
    fn a_grooms_report_name_is_its_file_stem() {
        assert_eq!(stem("hair/bob.ackhair"), "bob");
        assert_eq!(stem("Ada.brows.ackhair"), "Ada.brows");
        assert_eq!(stem("plain"), "plain");
    }

    #[test]
    fn strands_are_handed_to_the_simulation_eight_points_at_a_time() {
        assert_eq!(first_points(24), [0, 8, 16]);
        assert!(first_points(0).is_empty());
    }

    /// A box becomes a capsule that fits inside it: as long as its longest axis and as thick
    /// as the other two, so hair slides over a chest instead of catching on a corner.
    #[test]
    fn a_boxy_bone_is_rounded_into_a_capsule() {
        let bone = ackee_ragdoll::RagdollBoneDesc {
            bone: "chest".into(),
            shape: RagdollShape::Box {
                half_extents: [0.1, 0.2, 0.08],
            },
            ..Default::default()
        };
        let capsule = capsule_of(&bone, 3);
        assert_eq!(capsule.joint, 3);
        assert!((capsule.radius - 0.09).abs() < 1e-6, "{}", capsule.radius);
        assert!((capsule.b.y - 0.11).abs() < 1e-6, "{}", capsule.b.y);
        assert_eq!(capsule.a, -capsule.b);

        let sphere = ackee_ragdoll::RagdollBoneDesc {
            shape: RagdollShape::Sphere { radius: 0.09 },
            offset: [0.0, 0.05, 0.0],
            ..Default::default()
        };
        let capsule = capsule_of(&sphere, 0);
        assert_eq!((capsule.a, capsule.b), (Vec3::Y * 0.05, Vec3::Y * 0.05));
    }

    /// The scene's descriptions and the renderer's structs are two spellings of one thing, and
    /// a field added to either that the other has not got would be silently dropped.
    #[test]
    fn the_scene_spells_the_renderers_defaults() {
        assert_eq!(
            hair_material(HairMaterialDesc::default()),
            HairMaterial::default()
        );
        assert_eq!(
            hair_physics(HairPhysicsDesc::default()),
            HairPhysics::default()
        );
        let settings = strand_settings(&HairPhysics::default());
        assert_eq!(settings, StrandSettings::default());
    }
}
