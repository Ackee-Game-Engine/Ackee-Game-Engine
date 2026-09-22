//! Cloth in a running world: the garments a scene or a character names, what they are pinned
//! to, what they collide with and which simulation moves them.
//!
//! The renderer knows how to draw a painted mesh as cloth and how to step one in a compute
//! pass; it does not know which entity is wearing which garment, where the hips are this tick,
//! or that a `*.cloth.ron` exists at all. That is this module. A character's cloth side-cars and
//! an entity's `cloth:` block both become [`ClothRenderer`]s with a [`ClothSimulation`] beside
//! them, and [`update_cloth`] keeps their capsules, their wind and their particles current every
//! fixed tick.
//!
//! **One garment per entity.** [`ClothRenderer`] names one primitive of one model, and the
//! renderer finds a garment by its entity, so an entity has one. Hair got round the same limit
//! by putting each groom on a child entity, and cloth cannot: a child has no mesh of its own and
//! the renderer resolves `part` against the *drawing* entity's model. So a character with
//! several painted meshes simulates the first of them, draws the rest skinned, and says so once.
//! What the renderer would need is written out where this module attaches a garment.
//!
//! **What is pinned to what.** A cloth vertex's `_CLOTH` paint is how far it is allowed to leave
//! the skin: zero holds it exactly where skinning puts it and one lets it swing on a leash of
//! `max_distance`. Both simulations therefore need this tick's *skinned* positions of the
//! garment's particles. The renderer's compute pass reads them out of the posed copy the
//! skinning pass has just written, which costs it nothing; the engine has no such copy, so
//! this module does linear-blend skinning on the CPU for the particles alone --
//! the eight influences of the render vertex each particle was welded from, against the
//! animator's final pose. That is a few thousand multiplications for a cape, against the tens of
//! thousands a whole mesh would be, and it is only done where the engine is the one stepping.
//!
//! Morph targets are deliberately not in it. A blendshape moves a face, and a garment bound to a
//! face is not a thing anyone has; folding the morph pass into the particle skinning would cost
//! every garment the price of a shape nothing paints.
//!
//! **Which simulation.** [`ClothMode`] chooses, per scene, exactly as [`crate::hair::HairMode`]
//! does and from the same `Auto | Gpu | Cpu`. The renderer's compute simulation is free on a
//! Full-tier GPU and is not something the engine can hash; `ackee_anim::xpbd::ClothSim` costs a
//! few hundred microseconds a garment, repeats bit for bit and goes into the simulation report.
//!
//! **Determinism.** [`update_cloth`] is an exclusive `FixedUpdate` system that walks its
//! entities in [`Entity::to_bits`] order, reads the fixed step and nothing else, and steps every
//! garment from the pose the tick ended with. Nothing here looks at the frame time, the camera
//! or a thread count, so `ACKEE_THREADS=1` and the default agree to the bit.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_anim::xpbd::{Capsule, ClothSettings, ClothSim, particle_hash};
use ackee_asset::{MeshData, ModelData};
use ackee_core::FixedTime;
use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_ragdoll::{HumanoidBone, Side};
use ackee_render::animation::Animator;
use ackee_render::{
    ClothCapsule, ClothParams, ClothRenderer, ClothTopology, MAX_CLOTH_CAPSULES,
    MAX_DOWNLEVEL_CLOTH_VERTICES, Renderer, build_cloth,
};
use ackee_scene::Name;
use ackee_scene::character::{ClothRegion, ClothSidecar};
use ackee_scene::format::{ClothDesc, ClothParamsDesc, EntityDesc, MeshDesc, SimulationModeDesc};

use crate::characters::{Character, world_matrix};
use crate::simulation::{BoneCapsule, RendererStepped, bone_capsules, model_scale};

/// How far a character's garment is kept off the bodies it rests on, in metres.
///
/// The renderer's default is four millimetres, which is the right number for a flag against a
/// pole: a clearance is an error term, and a pole is exactly the shape the solver is told it is.
/// A **body** is not. What a garment collides with is a dozen capsules standing in for a skinned
/// mesh, and the two agree to a centimetre at best -- a thigh is an ellipse in section and a
/// capsule is a circle, and one of them has to be inside the other. A garment resting four
/// millimetres off that stand-in is resting on the skin itself wherever the stand-in is a
/// little small, and a coarse garment is worse again: the cloth between two particles is a
/// straight chord and the leg under it is round, so the chord cuts the corner even where every
/// particle is outside. Both come out as the same picture -- a leg through a skirt.
///
/// Twelve millimetres is a hem hanging clear of a thigh and is still under the thickness of the
/// cloth anybody would cut it from. Cloth a scene puts on an entity keeps the renderer's number:
/// a scene that says `cloth:` has said what it is simulating and what the shapes around it are.
const GARMENT_CLEARANCE: f32 = 0.012;

/// The rate a side-car's `damping` is converted against where a world has no fixed step to ask,
/// in hertz. Sixty is the engine's own default and the rate a groom's `shape` is written against.
const DEFAULT_HZ: f32 = 60.0;

/// The rate the world runs its fixed step at, in hertz.
///
/// The side-car says how much velocity a vertex loses *per step* and both solvers want how much
/// it keeps *per second*, so the two are a power apart and the power is a tick rate. It is the
/// **world's** rate rather than a constant sixty: a game stepping at 30 Hz and converting at 60
/// would ask its solver to keep a fraction it only reaches in twice as many ticks as it takes, and
/// its cloth would settle at half the speed the number says. Converted against the world's own
/// rate, a garment loses the share it was authored to lose on each of the ticks it actually gets.
///
/// The reciprocal is taken in double precision from the step's own `Duration`, because the
/// engine's usual step is a sixtieth of a second and the single-precision round trip through it
/// comes back as 59.999996 rather than sixty. The exponent decides a hash every parity run
/// compares, so it has to be the number the artist typed and not a number near it.
fn fixed_hz(world: &World) -> f32 {
    let step = world
        .resource::<FixedTime>()
        .map_or(0.0, |fixed| fixed.step().as_secs_f64());
    match step > 0.0 {
        true => (1.0 / step) as f32,
        false => DEFAULT_HZ,
    }
}

/// What the cloth did this tick, for tests and for the profiler.
///
/// The renderer has [`ackee_render::ClothStats`] for what a *frame* drew; this is the engine's
/// side of it, which is what says that the compute simulation was advanced once per fixed tick
/// rather than once per frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClothCounters {
    /// Fixed ticks the engine advanced the renderer's own simulations on, from this system.
    /// Zero where the hair system got there first, which it does whenever there is hair: the
    /// two are stepped by one call ([`Renderer::step_simulations`]).
    pub gpu_steps: u64,
    /// Fixed ticks the engine stepped a [`ClothSim`] on.
    pub cpu_steps: u64,
    /// Garments in the world, simulated or not.
    pub cloths: u32,
    /// Of those, the ones the CPU moves and the report hashes.
    pub cpu_cloths: u32,
}

/// Which simulation a world's cloth uses, as the scene asked for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClothMode {
    /// What the scene asked for.
    pub wanted: SimulationModeDesc,
}

impl ClothMode {
    /// Whether the engine steps the particles, which is also whether they are in the report.
    pub fn on_cpu(&self, world: &World) -> bool {
        crate::simulation::on_cpu(world, self.wanted)
    }
}

/// The scene's cloth mode, as [`crate::game::apply_environment`] recorded it.
fn mode(world: &World) -> ClothMode {
    world.resource::<ClothMode>().copied().unwrap_or_default()
}

/// The influences one particle inherits from the render vertex it was welded from.
///
/// Eight of them because glTF carries up to eight and Phase 20's characters use all of them;
/// a vertex with four leaves the other four at zero weight and costs four comparisons.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ParticleSkin {
    joints: [u16; 8],
    weights: [f32; 8],
}

impl ParticleSkin {
    /// The influences of one render vertex, or no influences at all for a mesh with no skin.
    ///
    /// Taken from a single vertex rather than averaged over the vertices that welded to the
    /// particle: they are the same point of the same surface, so an exporter that split them
    /// over a UV seam gave them the same weights, and averaging would only be a way of getting
    /// a different answer where a file disagreed with itself.
    fn of(mesh: &MeshData, vertex: usize) -> Self {
        let mut skin = Self {
            joints: [0; 8],
            weights: [0.0; 8],
        };
        let take = |out: &mut Self, at: usize, j: Option<&[u16; 4]>, w: Option<&[f32; 4]>| {
            let (Some(j), Some(w)) = (j, w) else { return };
            for k in 0..4 {
                out.joints[at + k] = j[k];
                out.weights[at + k] = w[k].max(0.0);
            }
        };
        take(
            &mut skin,
            0,
            mesh.joints.get(vertex),
            mesh.weights.get(vertex),
        );
        take(
            &mut skin,
            4,
            mesh.joints1.get(vertex),
            mesh.weights1.get(vertex),
        );
        skin
    }
}

/// One painted primitive of a model, prepared once and shared by every entity wearing it.
#[derive(Debug)]
struct Painted {
    /// The glTF mesh's name: what a side-car calls it and what the report names it after.
    name: String,
    /// Which primitive of the model it is. Primitive 0 is the entity's own mesh; primitive
    /// `i + 1` is [`ackee_render::MeshParts`] entry `i`, which is what `part` counts.
    primitive: usize,
    /// The welded particles, straight from [`build_cloth`] -- the same function the renderer
    /// builds its own topology with, so a headless world and a windowed one weld identically.
    topology: Arc<ClothTopology>,
    /// One per particle, in the topology's order.
    skin: Vec<ParticleSkin>,
}

impl Painted {
    /// `None` where the primitive has no paint, no triangles or a paint channel that does not
    /// match its vertices: a garment whose paint is wrong hangs off the skin rather than
    /// stopping the spawn.
    fn of(primitive: usize, mesh: &MeshData, name: Option<&str>) -> Option<Self> {
        let topology = build_cloth(mesh)?;
        if topology.is_empty() {
            return None;
        }
        let skin = topology
            .vertices
            .iter()
            .map(|&vertex| ParticleSkin::of(mesh, vertex as usize))
            .collect();
        Some(Self {
            name: name.unwrap_or_default().to_owned(),
            primitive,
            topology: Arc::new(topology),
            skin,
        })
    }

    /// The `part` a [`ClothRenderer`] names this primitive by.
    fn part(&self) -> Option<usize> {
        self.primitive.checked_sub(1)
    }
}

/// Painted primitives by model file, so a crowd in one outfit welds one set of particles.
#[derive(Debug, Default)]
struct ClothCache(HashMap<PathBuf, Arc<[Arc<Painted>]>>);

/// Meshes and characters something has already been said about, so it is said once.
#[derive(Debug, Default)]
struct ClothWarnings(BTreeSet<String>);

/// Says `message` the first time `about` comes up in this world, and never again.
fn warn_once(world: &mut World, about: String, message: &str) {
    if world.resource::<ClothWarnings>().is_none() {
        world.insert_resource(ClothWarnings::default());
    }
    let said = world
        .resource_mut::<ClothWarnings>()
        .is_some_and(|warnings| !warnings.0.insert(about.clone()));
    if !said {
        ackee_core::log::warn!(cloth = %about, "{message}");
    }
}

/// The engine's half of one garment: which primitive it is, what it is pinned to, what it
/// collides with, and the cloth simulation when the engine is the one stepping it.
///
/// Sits beside the entity's [`ClothRenderer`], and on its own on a headless world, where there
/// is no renderer to draw a garment and the simulation is the whole of the cloth.
pub struct ClothSimulation {
    /// The entity whose skeleton poses the garment. The entity itself: a garment is a primitive
    /// of that entity's own model, and there is nowhere else for it to be.
    owner: Entity,
    /// Whether a character's side-car put it here, rather than the scene's `cloth:` block. It
    /// decides what the report calls the garment and nothing else.
    from_character: bool,
    painted: Arc<Painted>,
    /// What the garment collides with, in the bones' own spaces. Empty for a skeleton whose
    /// joints play no recognisable humanoid role, and for a mesh with no skeleton at all.
    capsules: Vec<BoneCapsule>,
    /// The same numbers the renderer's compute simulation is given, so the two paths are one
    /// garment under two engines rather than two garments.
    params: ClothParams,
    settings: ClothSettings,
    sim: Option<ClothSim>,
    /// This tick's skinned particle positions in world space: where the pinned ones sit exactly
    /// and the painted ones are leashed to. Kept between ticks only to save the allocation.
    skinned: Vec<Vec3>,
    /// Where the owner was last tick, to tell a walk from a cut.
    previous_owner: Option<Vec3>,
    /// The owner's uniform scale this tick: what a rest length authored in the model's own
    /// space is multiplied by before it is compared with a world-space edge.
    world_scale: f32,
    /// Whether this tick was a cut. The renderer's compute path needs to be told; the CPU one
    /// has already been.
    teleported: bool,
    /// Whether the particles move at all.
    simulate: bool,
    /// Whether the engine moves them, rather than the renderer's compute pass.
    cpu: bool,
    blend: f32,
    /// This tick's world-space particles, handed to the renderer and hashed into the report.
    positions: Option<Arc<[Vec3]>>,
    hash: u64,
}

impl Component for ClothSimulation {}

impl std::fmt::Debug for ClothSimulation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClothSimulation")
            .field("mesh", &self.painted.name)
            .field("part", &self.painted.part())
            .field("owner", &self.owner)
            .field("particles", &self.painted.topology.particle_count())
            .field("capsules", &self.capsules.len())
            .field("simulate", &self.simulate)
            .field("cpu", &self.cpu)
            .finish_non_exhaustive()
    }
}

impl ClothSimulation {
    /// The glTF mesh's name: what the side-car called it and what the report names it after.
    pub fn mesh(&self) -> &str {
        &self.painted.name
    }

    /// Which primitive of the model the garment is, as a [`ClothRenderer`] names it: `None` is
    /// the entity's own mesh and `Some(i)` is `MeshParts` entry `i`.
    pub fn part(&self) -> Option<usize> {
        self.painted.part()
    }

    /// The entity whose skeleton poses the garment.
    pub fn owner(&self) -> Entity {
        self.owner
    }

    /// How many welded particles the garment has. Fewer than its vertices wherever it has a
    /// seam, which is every garment with a UV layout.
    pub fn particle_count(&self) -> usize {
        self.painted.topology.rest.len()
    }

    /// Each particle's paint: 0 pinned to the skin, 1 free on its leash.
    pub fn paint(&self) -> &[f32] {
        &self.painted.topology.paint
    }

    /// The numbers both simulations are given, as the side-car or the scene set them.
    pub fn params(&self) -> ClothParams {
        self.params
    }

    /// Whether the particles move.
    pub fn simulated(&self) -> bool {
        self.simulate && self.sim.is_some()
    }

    /// Whether the engine steps them, which is also whether they are in the report.
    pub fn on_cpu(&self) -> bool {
        self.cpu && self.simulated()
    }

    /// This tick's particles in world space, in the topology's order. Empty until the first
    /// tick, and always empty where the renderer is the one stepping the garment.
    pub fn positions(&self) -> &[Vec3] {
        self.positions.as_deref().unwrap_or(&[])
    }

    /// This tick's *skinned* particle positions in world space: where the cloth would be with
    /// no simulation at all, which is what a pinned particle sits on exactly and what a painted
    /// one is leashed to. Empty where the renderer is the one stepping the garment.
    pub fn skinned(&self) -> &[Vec3] {
        &self.skinned
    }

    /// [`particle_hash`] of this tick's particles, which is what the simulation report records.
    /// Zero for a garment the engine does not step.
    pub fn hash(&self) -> u64 {
        self.hash
    }

    /// The longest of the garment's edges this tick as a multiple of the length it was built
    /// at: 1 is a garment at its rest size, and a seam pulled open reads several.
    ///
    /// Only the edges are measured, not the bending pairs across them: a bending pair is a
    /// diagonal and is *meant* to close as the cloth folds, so a hem hanging in a fold would
    /// read as compressed rather than as anything wrong. Zero before the first tick, and for a
    /// garment the renderer is the one stepping.
    ///
    /// What it is for: a tear has no hash and no single bad particle, but it always has an edge
    /// stretched past anything cloth does. It is the cheap half of "the garment is still a
    /// garment", and `crates/ackee_engine/tests/portrait.rs` holds the skirt to it.
    pub fn worst_stretch(&self) -> f32 {
        self.stretched().0
    }

    /// How far past the length it was built at the most stretched of the garment's edges is
    /// pulled, in metres.
    ///
    /// The companion to [`ClothSimulation::worst_stretch`] and the one to reach for on a mesh
    /// that has been through a decimator: a ratio taken over a five-millimetre edge left by a
    /// simplifier says three where the hole it stands for is a millimetre wide, and a hole is a
    /// distance rather than a multiple.
    pub fn worst_gap(&self) -> f32 {
        self.stretched().1
    }

    /// The worst edge this tick, as a multiple of its rest length and as metres past it.
    fn stretched(&self) -> (f32, f32) {
        let scale = self.world_scale;
        let points = self.positions();
        if points.is_empty() || scale <= 0.0 {
            return (0.0, 0.0);
        }
        self.painted
            .topology
            .constraints
            .iter()
            .filter(|constraint| !constraint.bending && constraint.rest > 1e-6)
            .filter_map(|constraint| {
                let a = points.get(constraint.a as usize)?;
                let b = points.get(constraint.b as usize)?;
                let rest = constraint.rest * scale;
                let length = a.distance(*b);
                Some((length / rest, length - rest))
            })
            .fold((0.0, 0.0), |(ratio, gap), (r, g)| {
                (ratio.max(r), gap.max(g))
            })
    }

    /// How far the furthest particle is from where skinning put it this tick, in metres. Zero
    /// before the first tick, and for a garment the renderer is the one stepping.
    pub fn worst_drift(&self) -> f32 {
        self.positions()
            .iter()
            .zip(&self.skinned)
            .map(|(particle, skinned)| particle.distance(*skinned))
            .fold(0.0, f32::max)
    }

    /// Puts the cloth back on the skin and forgets its motion, as a teleport does.
    /// The next tick works it out; nothing is needed here but the flag.
    pub fn teleport(&mut self) {
        self.previous_owner = None;
    }

    /// This tick's skinned particle positions, by linear-blend skinning of each particle's rest
    /// position against the animator's final pose.
    ///
    /// `palette` is the joint's model-space global times its inverse bind, which is exactly what
    /// the renderer's skinning pass is handed, so the two paths pose the same garment. A
    /// particle with no influences at all -- an unskinned mesh, a flag on a pole -- rides the
    /// entity's own transform, which is what the renderer draws it with.
    fn skin(&mut self, palette: &[Mat4], owner_world: Mat4) {
        let rest = &self.painted.topology.rest;
        self.skinned.clear();
        self.skinned.reserve(rest.len());
        for (particle, rest) in rest.iter().enumerate() {
            let skin = &self.painted.skin[particle];
            let mut blended = Vec3::ZERO;
            let mut total = 0.0;
            for influence in 0..8 {
                let weight = skin.weights[influence];
                if weight <= 0.0 {
                    continue;
                }
                let Some(matrix) = palette.get(skin.joints[influence] as usize) else {
                    continue;
                };
                blended += matrix.transform_point3(*rest) * weight;
                total += weight;
            }
            // Divided by the weights that were actually found rather than assumed to be one: a
            // file whose weights do not quite sum, or one naming a joint the skeleton has not
            // got, should move the garment slightly rather than collapse it towards the origin.
            let model = match total > 0.0 {
                true => blended / total,
                false => *rest,
            };
            self.skinned.push(owner_world.transform_point3(model));
        }
    }

    /// Steps the garment, and gives back the world-space particles where the engine is the one
    /// moving it.
    fn step_one(&mut self, capsules: &[Capsule], wind: Vec3, step: f32, owner: Mat4) -> bool {
        // The first tick, and any tick the wearer jumped across the world: put the cloth back on
        // the skin and forget its motion, rather than letting a leash drag it there at the speed
        // the jump implies.
        let origin = owner.w_axis.truncate();
        self.world_scale = model_scale(owner);
        self.teleported = self
            .previous_owner
            .is_none_or(|previous| previous.distance(origin) > self.params.teleport_distance);
        self.previous_owner = Some(origin);
        let Some(sim) = self.sim.as_mut() else {
            return false;
        };
        match self.teleported {
            true => sim.reset(&self.skinned),
            false => sim.step(&self.skinned, capsules, wind, &self.settings, step),
        }
        let points: Arc<[Vec3]> = sim.positions().into();
        self.hash = particle_hash(&points);
        self.positions = Some(points);
        true
    }
}

// ----- Spawning ---------------------------------------------------------------------------

/// Gives a spawned entity the cloth it and its character name.
///
/// Called at the end of the entity's spawn, beside [`crate::hair::attach_hair`], so the skeleton
/// the particles are skinned against is the one the entity will be posed with and the ragdoll
/// the capsules come from is already on it.
///
/// **A character with several painted meshes.** The regions are gathered in the order the
/// character names its side-cars and each side-car names its regions, followed by any painted
/// primitive no region mentioned, in the model's own order. The first of them is attached and
/// the rest are named in one warning. That is a limit of the renderer's component and not of
/// this module: [`ClothRenderer`] carries one `part`, and `cloth_for` in `cloth_pass.rs` finds
/// at most one garment per entity, so a second region has nowhere to live -- a child entity
/// would not do, because `part` is resolved against the drawing entity's own model and a child
/// draws nothing. Lifting it wants one of two changes in `crates/ackee_render/src/cloth.rs` and
/// `crates/ackee_render/src/cloth_pass.rs`: either `ClothRenderer::part` becomes a list of parts
/// with their own params, capsules and positions, or a `parts: Vec<ClothPart>` component sits
/// beside it and `cloth_for` returns the entry whose part matches the draw's slot rather than
/// the entity's only garment.
pub(crate) fn attach_cloth(
    world: &mut World,
    entity: Entity,
    desc: &EntityDesc,
    asset_root: &Path,
) {
    let character = world.get::<Character>(entity).cloned();
    let model = desc
        .mesh
        .as_ref()
        .and_then(MeshDesc::model)
        .map(str::to_owned)
        .or_else(|| character.as_ref().map(|c| c.model.clone()));
    let Some(model) = model else {
        if desc.cloth.is_some() {
            ackee_core::log::warn!("an entity with cloth has no model to take it from");
        }
        return;
    };
    let path = asset_root.join(&model);
    let painted = painted_primitives(world, &path);
    if painted.is_empty() {
        if desc.cloth.is_some()
            || character
                .as_ref()
                .is_some_and(|c| !c.asset.cloth.is_empty())
        {
            warn_once(
                world,
                model.clone(),
                "the model has no mesh with `_CLOTH` paint; nothing simulates",
            );
        }
        return;
    }

    if let Some(character) = &character {
        attach_character_cloth(world, entity, character, &painted, asset_root);
    }
    // The scene's own block last, and it wins: an entity that says `cloth:` is being told what
    // to simulate, and the one component the ECS has for it should be what was asked for.
    if let Some(cloth) = &desc.cloth {
        if world.has::<ClothSimulation>(entity) {
            warn_once(
                world,
                model,
                "the entity's `cloth:` block replaces the garment its character's side-car named",
            );
        }
        attach_entity_cloth(world, entity, cloth, &painted);
    }
}

/// The garments a character's side-cars name, of which the first that resolves is worn.
fn attach_character_cloth(
    world: &mut World,
    entity: Entity,
    character: &Character,
    painted: &[Arc<Painted>],
    asset_root: &Path,
) {
    let mut regions: Vec<ClothRegion> = Vec::new();
    for file in &character.asset.cloth {
        match ClothSidecar::load(&asset_root.join(file)) {
            Ok(sidecar) => regions.extend(sidecar.regions),
            Err(error) => {
                ackee_core::log::error!(%error, sidecar = %file, "cannot read a cloth side-car")
            }
        }
    }
    // What the character could wear, in the order it named it: the side-cars' regions first,
    // then every painted mesh no region mentioned, on the defaults the side-car reference
    // gives -- the paint is what turns simulation on, and a mesh that carries it is cloth
    // whether or not anybody wrote a line about it.
    let mut wanted: Vec<(Arc<Painted>, ClothRegion)> = Vec::new();
    for region in &regions {
        if let Some(found) = painted.iter().find(|p| p.name == region.mesh) {
            wanted.push((found.clone(), region.clone()));
        } else {
            ackee_core::log::warn!(
                mesh = %region.mesh,
                "a cloth region names a mesh the model has not got, or has not painted",
            );
        }
    }
    for found in painted {
        if !regions.iter().any(|region| region.mesh == found.name) {
            wanted.push((found.clone(), ClothRegion::new(&found.name)));
        }
    }

    let Some((first, region)) = wanted.first().cloned() else {
        return;
    };
    if wanted.len() > 1 {
        let rest: Vec<&str> = wanted[1..].iter().map(|(p, _)| p.name.as_str()).collect();
        ackee_core::log::warn!(
            simulated = %first.name,
            skinned = %rest.join(", "),
            "an entity draws one simulated garment; the rest of this character's painted \
             meshes follow the skin",
        );
    }
    let params = region_params(&region, fixed_hz(world));
    install(world, entity, first, params, true, true, 1.0);
}

/// The garment a scene put on an entity.
fn attach_entity_cloth(
    world: &mut World,
    entity: Entity,
    cloth: &ClothDesc,
    painted: &[Arc<Painted>],
) {
    let primitive = cloth.part.map_or(0, |part| part + 1);
    let Some(found) = painted.iter().find(|p| p.primitive == primitive) else {
        ackee_core::log::warn!(
            part = ?cloth.part,
            "the primitive a `cloth:` block names carries no `_CLOTH` paint; nothing simulates",
        );
        return;
    };
    install(
        world,
        entity,
        found.clone(),
        cloth_params(cloth.params),
        false,
        cloth.simulate,
        cloth.blend,
    );
}

/// Puts the components on an entity.
///
/// Headless (no renderer, so nothing to draw with) it is the simulation alone, which is what
/// keeps a replay and a parity run playing out on a server.
fn install(
    world: &mut World,
    entity: Entity,
    painted: Arc<Painted>,
    params: ClothParams,
    from_character: bool,
    simulate: bool,
    blend: f32,
) {
    let cpu = mode(world).on_cpu(world);
    let particles = painted.topology.particle_count();
    // A garment past what a CPU-stepped one carries is drawn skinned rather than at whatever a
    // solve of it would cost: the renderer says the same thing about the same number when it is
    // handed positions, and this is the half of it that decides not to produce any.
    let too_many = cpu && particles > MAX_DOWNLEVEL_CLOTH_VERTICES;
    if too_many {
        warn_once(
            world,
            painted.name.clone(),
            "the garment has more particles than a CPU-stepped one carries; it follows the skin",
        );
    }
    let settings = cloth_settings(&params);
    let sim = (simulate && cpu && !too_many).then(|| {
        let indices: Vec<u32> = painted
            .topology
            .triangles
            .iter()
            .flatten()
            .copied()
            .collect();
        ClothSim::new(
            &painted.topology.rest,
            &indices,
            &painted.topology.paint,
            &settings,
        )
    });
    let capsules = collision_capsules(world, entity);
    if world.resource::<Renderer>().is_some() {
        let _ = world.insert(
            entity,
            ClothRenderer {
                part: painted.part(),
                params,
                capsules: Vec::new(),
                wind: Vec3::ZERO,
                // Where the engine hands the particles in, the renderer takes them as given and
                // never steps them; saying so as well keeps the stats honest.
                simulate: simulate && !cpu,
                positions: None,
                blend,
                reset: false,
            },
        );
    }
    let _ = world.insert(
        entity,
        ClothSimulation {
            owner: entity,
            from_character,
            painted,
            capsules,
            params,
            settings,
            sim,
            skinned: Vec::new(),
            previous_owner: None,
            world_scale: 1.0,
            teleported: false,
            simulate,
            cpu,
            blend,
            positions: None,
            hash: 0,
        },
    );
}

/// Every painted primitive of a model, welded once per file.
fn painted_primitives(world: &mut World, model: &Path) -> Arc<[Arc<Painted>]> {
    if let Some(cache) = world.resource::<ClothCache>()
        && let Some(found) = cache.0.get(model)
    {
        return found.clone();
    }
    let built: Arc<[Arc<Painted>]> = crate::game::with_model(world, model, prepare)
        .unwrap_or_default()
        .into();
    if world.resource::<ClothCache>().is_none() {
        world.insert_resource(ClothCache::default());
    }
    if let Some(cache) = world.resource_mut::<ClothCache>() {
        cache.0.insert(model.to_owned(), built.clone());
    }
    built
}

/// The painted primitives of one imported model, in the file's own order.
fn prepare(model: &ModelData) -> Vec<Arc<Painted>> {
    model
        .primitives
        .iter()
        .enumerate()
        .filter_map(|(index, primitive)| {
            Painted::of(index, &primitive.mesh, primitive.name.as_deref()).map(Arc::new)
        })
        .collect()
}

/// The bones a garment collides with: the hips, the spine and chest, both legs and both arms,
/// from the character's ragdoll file or from the one its skeleton suggests.
///
/// Twelve, which is [`MAX_CLOTH_CAPSULES`] exactly, and ranked from the hips outwards because
/// that is where a skirt and a cape both hang from. Hair ranks from the head and stops at the
/// upper arms; a cape that could not feel a shin would pass straight through a walking leg,
/// which is the one thing a cape must not do.
fn collision_capsules(world: &World, owner: Entity) -> Vec<BoneCapsule> {
    let Some(skeleton) = world.get::<Animator>(owner).map(|a| a.skeleton().clone()) else {
        return Vec::new();
    };
    bone_capsules(world, owner, &skeleton, rank, MAX_CLOTH_CAPSULES)
}

/// How near the body a garment hangs off a humanoid bone is, and `None` for one cloth never
/// meets. A hand and a foot are left out: a sleeve's cuff and a hem are painted pinned, and a
/// capsule for either would be two of the twelve spent on the least of the body.
fn rank(bone: HumanoidBone) -> Option<u8> {
    Some(match bone {
        HumanoidBone::Hips => 0,
        HumanoidBone::Spine => 1,
        HumanoidBone::Chest => 2,
        HumanoidBone::UpperLeg(Side::Left) => 3,
        HumanoidBone::UpperLeg(Side::Right) => 4,
        HumanoidBone::LowerLeg(Side::Left) => 5,
        HumanoidBone::LowerLeg(Side::Right) => 6,
        HumanoidBone::UpperArm(Side::Left) => 7,
        HumanoidBone::UpperArm(Side::Right) => 8,
        HumanoidBone::LowerArm(Side::Left) => 9,
        HumanoidBone::LowerArm(Side::Right) => 10,
        HumanoidBone::Head => 11,
        _ => return None,
    })
}

/// The renderer's parameters, from a scene's description of them.
fn cloth_params(desc: ClothParamsDesc) -> ClothParams {
    ClothParams {
        stiffness: desc.stiffness,
        bending: desc.bending,
        max_distance: desc.max_distance,
        wind: desc.wind,
        seed: desc.seed,
        gravity: Vec3::from(desc.gravity),
        damping: desc.damping,
        substeps: desc.substeps,
        iterations: desc.iterations,
        collision_margin: desc.collision_margin,
        friction: desc.friction,
        self_collision: desc.self_collision,
        self_collision_distance: desc.self_collision_distance,
        teleport_distance: desc.teleport_distance,
    }
}

/// The renderer's parameters, from one region of a character's `*.cloth.ron`.
///
/// The side-car is the artist's half of the settings -- the six numbers a Blender panel offers
/// -- and the rest are the solver's, which nobody has ever wanted to type. So the defaults come
/// from the renderer and the region overrides what it knows about. `damping` is the one that
/// needs converting: the side-car counts velocity lost per step and both solvers count velocity
/// kept per second, so `hz` is the rate the world ticks at (see [`fixed_hz`]).
fn region_params(region: &ClothRegion, hz: f32) -> ClothParams {
    ClothParams {
        stiffness: region.stiffness,
        bending: region.bending,
        max_distance: region.max_distance,
        wind: region.wind,
        self_collision: region.self_collision,
        damping: (1.0 - region.damping.clamp(0.0, 1.0)).powf(hz),
        collision_margin: GARMENT_CLEARANCE,
        ..ClothParams::default()
    }
}

/// The CPU simulation's settings, from the same numbers the compute one is given.
fn cloth_settings(params: &ClothParams) -> ClothSettings {
    ClothSettings {
        stiffness: params.stiffness,
        bending: params.bending,
        max_distance: params.max_distance,
        wind: params.wind,
        seed: params.seed,
        step: ackee_anim::xpbd::StepSettings {
            gravity: params.gravity,
            damping: params.damping,
            substeps: params.substeps,
            iterations: params.iterations,
            collision_margin: params.collision_margin,
            friction: params.friction,
        },
    }
}

// ----- The fixed-step system --------------------------------------------------------------

/// What one garment needs from the world before it can be stepped.
struct ClothInput {
    entity: Entity,
    /// The owner's place in the world.
    owner_world: Mat4,
    /// The pose as the skinning pass is handed it: the joint's global times its inverse bind.
    palette: Arc<Vec<Mat4>>,
    /// The capsules in the owner's model space, for the renderer.
    model_capsules: Vec<ClothCapsule>,
    /// The same in world space, for the simulation.
    world_capsules: Vec<Capsule>,
}

/// Steps every garment by one fixed tick and keeps the renderer's copy current.
///
/// **Where in the schedule.** Immediately after [`crate::hair::update_hair`], which is itself
/// after the ragdoll read-back. Both want the same thing and want it for the same reason: the
/// tick's pose is not final until the animation graph has played, the rig has corrected it and a
/// limp character's bones have come back out of the physics world, and cloth is pinned to that
/// pose. Cloth goes second so that the one call that advances the renderer's compute solvers can
/// be made by whichever of the two runs first and not made twice.
pub fn update_cloth(world: &mut World) {
    // Whatever the hair system did with the renderer's simulations belongs to this tick and no
    // other, so the mark is cleared here whether or not this world has any cloth at all.
    let already_stepped = world
        .resource::<RendererStepped>()
        .is_some_and(|stepped| stepped.0);
    world.insert_resource(RendererStepped(false));

    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &ClothSimulation)>()
        .map(|(entity, _)| entity)
        .collect();
    if entities.is_empty() {
        return;
    }
    entities.sort_unstable_by_key(|entity| entity.to_bits());
    let step = world
        .resource::<FixedTime>()
        .map_or(0.0, FixedTime::step_secs);
    // The wind, per garment rather than per particle: a cape is a metre of cloth and the field
    // does not change across it, so it is sampled once at the wearer's root and every particle
    // of that garment feels the same vector. The alternative -- a sample a particle -- would be
    // a wind gradient inside a skirt, which nobody can see and everybody pays for.
    let field = crate::wind::field(world);

    // Read the world first and step afterwards: a garment needs its owner's pose, its owner's
    // place in the world and its own component at once, and a component borrow reaches one.
    let mut poses: HashMap<Entity, OwnerPose> = HashMap::new();
    let mut inputs: Vec<ClothInput> = Vec::with_capacity(entities.len());
    for &entity in &entities {
        let Some(cloth) = world.get::<ClothSimulation>(entity) else {
            continue;
        };
        let (owner, bones) = (cloth.owner, cloth.capsules.clone());
        let OwnerPose {
            globals,
            palette,
            world: owner_world,
        } = match poses.get(&owner) {
            Some(found) => found.clone(),
            None => {
                let found = pose_of(world, owner);
                poses.insert(owner, found.clone());
                found
            }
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
            model_capsules.push(ClothCapsule {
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
        model_capsules.truncate(MAX_CLOTH_CAPSULES);
        world_capsules.truncate(MAX_CLOTH_CAPSULES);
        inputs.push(ClothInput {
            entity,
            owner_world,
            palette,
            model_capsules,
            world_capsules,
        });
    }

    let mut counters = ClothCounters::default();
    let mut on_the_gpu = false;
    for input in inputs {
        counters.cloths += 1;
        let Some(cloth) = world.get_mut::<ClothSimulation>(input.entity) else {
            continue;
        };
        if cloth.sim.is_some() {
            cloth.skin(&input.palette, input.owner_world);
        }
        let wind = field.at(input.owner_world.w_axis.truncate());
        let stepped = cloth.step_one(&input.world_capsules, wind, step, input.owner_world);
        if stepped {
            counters.cpu_cloths += 1;
        }
        on_the_gpu |= !cloth.cpu && cloth.simulate;
        let (simulate, blend) = (cloth.simulate && !cloth.cpu, cloth.blend);
        let (params, positions) = (cloth.params, cloth.positions.clone());
        // The renderer's compute path has to be told about a cut; the CPU one has already been
        // put back on the skin by `step_one` and would only be reset a second time.
        let reset = cloth.teleported && !cloth.cpu;
        let Some(renderer) = world.get_mut::<ClothRenderer>(input.entity) else {
            continue;
        };
        renderer.params = params;
        renderer.capsules = input.model_capsules;
        renderer.wind = wind;
        renderer.simulate = simulate;
        renderer.positions = positions;
        renderer.blend = blend;
        renderer.reset = reset;
    }
    if counters.cpu_cloths > 0 {
        counters.cpu_steps = 1;
    }
    // The compute simulations are advanced once per fixed tick, by the tick's own step. The
    // hair system makes the same call for the same reason, so this one is only made on a tick
    // where it did not: one call, hair and cloth together.
    if on_the_gpu
        && !already_stepped
        && step > 0.0
        && let Some(renderer) = world.resource_mut::<Renderer>()
    {
        renderer.step_simulations(step);
        counters.gpu_steps = 1;
    }
    match world.resource_mut::<ClothCounters>() {
        Some(totals) => {
            totals.gpu_steps += counters.gpu_steps;
            totals.cpu_steps += counters.cpu_steps;
            totals.cloths = counters.cloths;
            totals.cpu_cloths = counters.cpu_cloths;
        }
        None => {
            world.insert_resource(counters);
        }
    }
}

/// One owner's pose, worked out once a tick however many garments it is wearing.
///
/// Both halves of it are needed and neither is the other: the capsules are placed by the joints'
/// model-space globals, and the particles are skinned by the palette, which is a global times its
/// joint's inverse bind.
#[derive(Clone)]
struct OwnerPose {
    globals: Arc<Vec<Mat4>>,
    palette: Arc<Vec<Mat4>>,
    /// Where the entity is, as everything that reads a pose out of the simulation works it out.
    world: Mat4,
}

/// An owner's joint globals, its skinning palette and its place in the world.
fn pose_of(world: &World, owner: Entity) -> OwnerPose {
    let (globals, palette) = match world.get::<Animator>(owner) {
        Some(animator) => {
            let globals = animator.skeleton().global_poses(&animator.final_pose());
            let palette = globals
                .iter()
                .zip(&animator.skeleton().inverse_bind)
                .map(|(global, inverse_bind)| *global * *inverse_bind)
                .collect();
            (globals, palette)
        }
        None => (Vec::new(), Vec::new()),
    };
    OwnerPose {
        globals: Arc::new(globals),
        palette: Arc::new(palette),
        world: world_matrix(world, owner),
    }
}

// ----- What the report records ------------------------------------------------------------

/// Every CPU-simulated garment in the world, by the name the report gives it.
///
/// A character's cloth is the character's name and the mesh's: `Hero/Cape`. Two characters in
/// one outfit are told apart by the first half and, once the renderer can carry more than one
/// garment an entity, two garments on one character by the second. Cloth a scene put on an
/// entity of its own is that entity's name, as a groom on an entity is.
pub fn cloth_hashes(world: &World) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for (entity, cloth) in world.query_ref::<(Entity, &ClothSimulation)>() {
        if !cloth.on_cpu() || cloth.positions.is_none() {
            continue;
        }
        let name = world.get::<Name>(entity).map(|name| name.0.as_str());
        let key = match (cloth.from_character, name) {
            (false, Some(name)) => name.to_owned(),
            (_, name) => format!("{}/{}", name.unwrap_or("cloth"), cloth.painted.name),
        };
        out.insert(key, cloth.hash);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scene's descriptions and the renderer's structs are two spellings of one thing, and
    /// a field added to either that the other has not got would be silently dropped.
    #[test]
    fn the_scene_spells_the_renderers_defaults() {
        assert_eq!(
            cloth_params(ClothParamsDesc::default()),
            ClothParams::default()
        );
        let settings = cloth_settings(&ClothParams::default());
        assert_eq!(settings, ClothSettings::default());
    }

    /// A side-car that says nothing but a mesh name is the same garment as a painted mesh with
    /// no side-car at all, which is what the side-car reference promises.
    #[test]
    fn a_side_car_of_defaults_is_the_garment_a_painted_mesh_gets_anyway() {
        let region = region_params(&ClothRegion::new("Cape"), DEFAULT_HZ);
        let defaults = ClothParams::default();
        assert_eq!(region.stiffness, defaults.stiffness);
        assert_eq!(region.bending, defaults.bending);
        assert_eq!(region.max_distance, defaults.max_distance);
        assert_eq!(region.wind, defaults.wind);
        assert_eq!(region.self_collision, defaults.self_collision);
        assert_eq!(region.gravity, defaults.gravity);
    }

    /// The side-car counts velocity lost per tick and the solvers count velocity kept per
    /// second, which is a power of the tick rate apart. Losing none keeps all of it; losing all
    /// of it keeps none.
    #[test]
    fn the_side_cars_damping_per_tick_becomes_the_solvers_damping_per_second() {
        let keep = |lost, hz| {
            region_params(
                &ClothRegion {
                    damping: lost,
                    ..ClothRegion::new("c")
                },
                hz,
            )
            .damping
        };
        assert_eq!(keep(0.0, 60.0), 1.0);
        assert_eq!(keep(1.0, 60.0), 0.0);
        assert!((keep(0.02, 60.0) - 0.98f32.powf(60.0)).abs() < 1e-6);
        // And a nonsense number is clamped rather than turned into a NaN every particle feels.
        assert_eq!(keep(-1.0, 60.0), 1.0);
        assert_eq!(keep(4.0, 60.0), 0.0);
        // The exponent is the world's own rate: half the ticks a second is the same fraction
        // lost on each of them, which is more of the velocity left at the end of the second.
        assert!((keep(0.02, 30.0) - 0.98f32.powf(30.0)).abs() < 1e-6);
        assert!(keep(0.02, 30.0) > keep(0.02, 60.0));
    }

    /// A world with no fixed step at all -- a test that never inserted one -- still converts,
    /// against the engine's own default rate rather than against nothing.
    #[test]
    fn a_world_with_no_fixed_step_converts_against_the_engines_own_rate() {
        let mut world = World::new();
        assert_eq!(fixed_hz(&world), DEFAULT_HZ);
        world.insert_resource(FixedTime::default());
        assert_eq!(
            fixed_hz(&world),
            60.0,
            "exactly sixty, not a float near it: the exponent decides a hash"
        );
    }

    /// The bones cloth collides with, and the ones it does not: a hem is painted pinned and a
    /// foot capsule would be one of the twelve spent on the least of the body.
    #[test]
    fn cloth_collides_from_the_hips_outwards_and_with_a_foot_never() {
        assert_eq!(rank(HumanoidBone::Hips), Some(0));
        assert!(rank(HumanoidBone::Hips) < rank(HumanoidBone::LowerLeg(Side::Left)));
        assert!(rank(HumanoidBone::LowerLeg(Side::Right)).is_some());
        assert_eq!(rank(HumanoidBone::Foot(Side::Left)), None);
        assert_eq!(rank(HumanoidBone::Hand(Side::Right)), None);
        // Every rank has to fit in the capsules a garment is allowed, or the twelfth bone would
        // be found, sorted and thrown away every spawn.
        for bone in [
            HumanoidBone::Hips,
            HumanoidBone::Spine,
            HumanoidBone::Chest,
            HumanoidBone::Head,
            HumanoidBone::UpperArm(Side::Left),
            HumanoidBone::UpperArm(Side::Right),
            HumanoidBone::LowerArm(Side::Left),
            HumanoidBone::LowerArm(Side::Right),
            HumanoidBone::UpperLeg(Side::Left),
            HumanoidBone::UpperLeg(Side::Right),
            HumanoidBone::LowerLeg(Side::Left),
            HumanoidBone::LowerLeg(Side::Right),
        ] {
            assert!(usize::from(rank(bone).expect("a ranked bone")) < MAX_CLOTH_CAPSULES);
        }
    }

    /// `part` is the renderer's index into `MeshParts`, which is one behind the primitive: the
    /// model's own mesh is drawn by the entity and the parts are what follows it.
    #[test]
    fn the_first_primitive_is_the_entitys_own_mesh_and_the_rest_are_parts() {
        let part = |primitive: usize| primitive.checked_sub(1);
        assert_eq!(part(0), None);
        assert_eq!(part(1), Some(0));
        assert_eq!(part(5), Some(4));
    }

    /// A particle takes the eight influences of the vertex it was welded from, and a mesh with
    /// no skin at all gives it none -- which is what puts a flag on its entity's transform
    /// instead of at the origin.
    #[test]
    fn a_particle_is_skinned_by_the_vertex_it_was_welded_from() {
        let mut mesh = MeshData::default();
        mesh.positions.push([0.0; 3]);
        mesh.joints.push([3, 4, 0, 0]);
        mesh.weights.push([0.6, 0.4, 0.0, 0.0]);
        let skin = ParticleSkin::of(&mesh, 0);
        assert_eq!(skin.joints[..2], [3, 4]);
        assert_eq!(skin.weights[..2], [0.6, 0.4]);
        assert_eq!(skin.weights[4..], [0.0; 4], "no fifth to eighth influence");

        mesh.joints1.push([7, 0, 0, 0]);
        mesh.weights1.push([0.25, 0.0, 0.0, 0.0]);
        let eight = ParticleSkin::of(&mesh, 0);
        assert_eq!((eight.joints[4], eight.weights[4]), (7, 0.25));

        let bare = ParticleSkin::of(&MeshData::default(), 0);
        assert_eq!(bare.weights, [0.0; 8]);
    }
}
