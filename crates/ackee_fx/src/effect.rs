//! The effect file (`*.fx.ron`, 76a): emitters, each a spawn, an update and a render stack of
//! modules, and the conversion both ways between an emitter's built-in modules and the fixed
//! fields a [`ParticlesDesc`] has carried since Phase 41.
//!
//! Every field of a `ParticlesDesc` is exactly one built-in module, so an emitter's stack
//! *lowers* to the description the engine's particle simulation runs ([`lower`]), and an
//! existing description *converts* to a stack ([`from_particles`]) that lowers back to the same
//! description bit for bit. That is what makes a converted effect simulate and render exactly as
//! it did: the particle code that runs it has not changed, and neither has what it is given.
//!
//! What a stack adds over the fields -- custom modules written as graphs (76b), smoke grids
//! (76c), particle lights (76e) -- lowers beside the description into a [`LoweredEmitter`].

use std::path::Path;

use ackee_scene::format::{
    CurveDesc, FlipbookDesc, GradientDesc, ParticleCollisionDesc, ParticleMeshDesc, ParticlesDesc,
    SubEmitterDesc, TrailDesc,
};
use serde::{Deserialize, Serialize};

/// What an effect file is called: `<name>.fx.ron`.
pub const EFFECT_EXTENSION: &str = ".fx.ron";

/// An effect: one or more emitters drawn together, and what the debugger holds them to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EffectDesc {
    pub emitters: Vec<EmitterDesc>,
    /// The budget the effects debugger warns past (76f).
    #[serde(skip_serializing_if = "EffectBudget::is_unset")]
    pub budget: EffectBudget,
    /// Makes the effect a data channel's pool (76d): gameplay writes events to the channel by
    /// name, and each one bursts from the effect's first emitter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<crate::channels::ChannelDesc>,
}

/// What an effect may cost before the debugger warns: live particles across its emitters,
/// particle lights, and CPU milliseconds a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EffectBudget {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub particles: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lights: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<f32>,
}

impl EffectBudget {
    fn is_unset(&self) -> bool {
        *self == Self::default()
    }
}

/// One emitter: its name and its three stacks, each run in order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmitterDesc {
    pub name: String,
    pub spawn: Vec<Module>,
    pub update: Vec<Module>,
    pub render: Vec<Module>,
}

/// Which stack a module belongs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Stage {
    /// Once, as a particle is born (and the emitter's own settings: rate, capacity).
    Spawn,
    /// Over the particle's life.
    Update,
    /// How it is drawn.
    Render,
}

impl Stage {
    pub const ALL: [Self; 3] = [Self::Spawn, Self::Update, Self::Render];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Spawn => "spawn",
            Self::Update => "update",
            Self::Render => "render",
        }
    }
}

/// A curve over a particle's life: straight lines between keys (what Phase 41 wrote), or an
/// [`ackee_curve::Curve`] with tangents, baked into [`BAKED_KEYS`] straight-line keys when the
/// emitter is lowered -- the samples the simulation's curve tables take anyway.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LifeCurve {
    Linear(CurveDesc),
    Smooth(ackee_curve::Curve),
}

/// Keys a smooth curve is baked into: one at each of the simulation's curve samples
/// (`ackee_render::particles::CURVE_SAMPLES`), so the tables read the curve exactly there.
pub const BAKED_KEYS: usize = 64;

impl LifeCurve {
    /// As the straight-line keys the simulation reads.
    pub fn to_desc(&self) -> CurveDesc {
        match self {
            Self::Linear(curve) => curve.clone(),
            Self::Smooth(curve) => {
                let keys: Vec<(f32, f32)> = (0..BAKED_KEYS)
                    .map(|i| {
                        let t = i as f32 / (BAKED_KEYS - 1) as f32;
                        (t, curve.evaluate(t))
                    })
                    .collect();
                CurveDesc::new(&keys)
            }
        }
    }

    pub fn sample(&self, t: f32) -> f32 {
        match self {
            Self::Linear(curve) => curve.sample(t),
            Self::Smooth(curve) => curve.evaluate(t.clamp(0.0, 1.0)),
        }
    }
}

/// A custom module written as a graph (76b), run on the CPU through the graph VM.
///
/// `graph` is a function library (`*.graph.ron`) relative to the asset directory; `function`
/// names the function run for each particle (in the spawn stack once at birth, in the update
/// stack every fixed step). Its inputs and outputs are matched by name -- see
/// [`crate::cpu`] for the names -- so a module takes only what it reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CpuModuleDesc {
    pub graph: String,
    #[serde(default = "default_function")]
    pub function: String,
}

fn default_function() -> String {
    "Update".to_owned()
}

/// A custom module written as a material function graph (76b), compiled to WGSL for the GPU and
/// visual only: it changes how particles are drawn, never where gameplay thinks they are. See
/// [`crate::gpu`] for its inputs and outputs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuModuleDesc {
    /// A `*.matgraph.ron` of Function Inputs and Outputs, relative to the asset directory.
    pub graph: String,
}

/// Light from an effect's particles (76e): point lights through the clustered lights, at most
/// `max_lights` of this emitter's particles at once, coloured by each particle's colour.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ParticleLightDesc {
    /// Linear RGB, times the particle's colour.
    pub color: [f32; 3],
    /// Lumens of one particle at full alpha.
    pub intensity: f32,
    /// Metres the light reaches.
    pub range: f32,
    /// The most of this emitter's particles that light at once.
    pub max_lights: u32,
    /// Scale the light by the particle's alpha (a fading ember dims).
    pub fade_with_alpha: bool,
}

impl Default for ParticleLightDesc {
    fn default() -> Self {
        Self {
            color: [1.0, 0.6, 0.3],
            intensity: 40.0,
            range: 2.5,
            max_lights: 8,
            fade_with_alpha: true,
        }
    }
}

/// A smoke or fluid grid (76c): the emitter's particles become density in a grid that the Full
/// tier simulates on the GPU; the Downlevel tier keeps CPU particles at `downlevel_fraction` of
/// the count.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GridDesc {
    /// Cells along x, y and z; a z of 1 is a 2D grid.
    pub cells: [u32; 3],
    /// Metres a cell.
    pub cell_size: f32,
    /// Upward acceleration a unit of temperature gives.
    pub buoyancy: f32,
    /// Fraction of density lost a second.
    pub dissipation: f32,
    /// Pressure iterations a step.
    pub iterations: u32,
    /// What the Downlevel tier keeps of the particle count and rate.
    pub downlevel_fraction: f32,
}

impl Default for GridDesc {
    fn default() -> Self {
        Self {
            cells: [32, 64, 32],
            cell_size: 0.1,
            buoyancy: 1.5,
            dissipation: 0.15,
            iterations: 20,
            downlevel_fraction: 0.25,
        }
    }
}

/// A module of an emitter's stacks. The built-in ones are each one field of a
/// [`ParticlesDesc`]; the rest are what a stack adds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Module {
    // ----- spawn -----
    /// Particles a second while emitting.
    Rate(f32),
    /// Particles emitted at once when the emitter starts.
    Burst(u32),
    /// The most particles alive at once.
    Capacity(u32),
    /// Seconds a particle lives, drawn between the two.
    Lifetime([f32; 2]),
    /// Speed at birth, drawn between the two.
    Speed([f32; 2]),
    /// The direction particles leave in (local space) and the cone's half angle in degrees.
    Cone {
        direction: [f32; 3],
        spread: f32,
    },
    /// Kept in the local XY plane (2D).
    Flat,
    /// Half extents of the local box particles are born in.
    Area([f32; 3]),
    /// The billboard's turn at birth, drawn between the two, in degrees.
    Rotation([f32; 2]),
    /// How much of the wind particles take at birth, 0 to 1.
    InheritWind(f32),
    /// Stops emitting after this many seconds.
    Duration(f32),
    /// Starts stopped; gameplay starts it.
    StartStopped,
    /// The entity goes once it has stopped and every particle has died.
    DespawnWhenDone,
    // ----- update -----
    Gravity([f32; 3]),
    /// Fraction of velocity lost a second.
    Drag(f32),
    SpeedOverLife(LifeCurve),
    DragOverLife(LifeCurve),
    Collision(ParticleCollisionDesc),
    SubEmitter(SubEmitterDesc),
    /// A smoke or fluid grid (76c).
    Grid(GridDesc),
    // ----- render -----
    /// Size at birth and at death.
    Size([f32; 2]),
    SizeOverLife(LifeCurve),
    /// Linear RGBA at birth and at death.
    Color {
        start: [f32; 4],
        end: [f32; 4],
    },
    ColorOverLife(GradientDesc),
    AlphaOverLife(LifeCurve),
    /// Degrees of turn added over life.
    RotationOverLife(LifeCurve),
    Texture(String),
    /// Adds light (true) or blends over (false).
    Additive(bool),
    /// Shaded by the scene's lights and probes.
    Lit,
    /// Drawn whole whatever the `particle_density` graphics setting says (ADR 0153).
    KeepDensity,
    /// Kelvin hotter than the air, to a thermal imager (ADR 0159).
    Heat(f32),
    /// Hides what is behind it from a thermal imager too (ADR 0159).
    BlocksThermal,
    Flipbook(FlipbookDesc),
    /// Metres of soft fade into the scene behind.
    Soft(f32),
    Mesh(Box<ParticleMeshDesc>),
    /// Seconds of velocity the billboard stretches along.
    Stretch(f32),
    Trail(Box<TrailDesc>),
    /// Particles that light the scene (76e).
    Light(ParticleLightDesc),
    // ----- custom (76b) -----
    /// A CPU module: spawn or update.
    Cpu(CpuModuleDesc),
    /// A GPU module: render, visual only.
    Gpu(GpuModuleDesc),
}

impl Module {
    /// The stack the module belongs in, or `None` for a custom CPU module, which runs in the
    /// spawn or the update stack.
    pub fn stage(&self) -> Option<Stage> {
        use Module::*;
        Some(match self {
            Rate(_)
            | Burst(_)
            | Capacity(_)
            | Lifetime(_)
            | Speed(_)
            | Cone { .. }
            | Flat
            | Area(_)
            | Rotation(_)
            | InheritWind(_)
            | Duration(_)
            | StartStopped
            | DespawnWhenDone => Stage::Spawn,
            Gravity(_) | Drag(_) | SpeedOverLife(_) | DragOverLife(_) | Collision(_)
            | SubEmitter(_) | Grid(_) => Stage::Update,
            Size(_)
            | SizeOverLife(_)
            | Color { .. }
            | ColorOverLife(_)
            | AlphaOverLife(_)
            | RotationOverLife(_)
            | Texture(_)
            | Additive(_)
            | Lit
            | KeepDensity
            | Heat(_)
            | BlocksThermal
            | Flipbook(_)
            | Soft(_)
            | Mesh(_)
            | Stretch(_)
            | Trail(_)
            | Light(_)
            | Gpu(_) => Stage::Render,
            Cpu(_) => return None,
        })
    }

    /// The module's name, as the stack view and the MCP tools show it.
    pub fn name(&self) -> &'static str {
        use Module::*;
        match self {
            Rate(_) => "Rate",
            Burst(_) => "Burst",
            Capacity(_) => "Capacity",
            Lifetime(_) => "Lifetime",
            Speed(_) => "Speed",
            Cone { .. } => "Cone",
            Flat => "Flat",
            Area(_) => "Area",
            Rotation(_) => "Rotation",
            InheritWind(_) => "InheritWind",
            Duration(_) => "Duration",
            StartStopped => "StartStopped",
            DespawnWhenDone => "DespawnWhenDone",
            Gravity(_) => "Gravity",
            Drag(_) => "Drag",
            SpeedOverLife(_) => "SpeedOverLife",
            DragOverLife(_) => "DragOverLife",
            Collision(_) => "Collision",
            SubEmitter(_) => "SubEmitter",
            Grid(_) => "Grid",
            Size(_) => "Size",
            SizeOverLife(_) => "SizeOverLife",
            Color { .. } => "Color",
            ColorOverLife(_) => "ColorOverLife",
            AlphaOverLife(_) => "AlphaOverLife",
            RotationOverLife(_) => "RotationOverLife",
            Texture(_) => "Texture",
            Additive(_) => "Additive",
            Lit => "Lit",
            KeepDensity => "KeepDensity",
            Heat(_) => "Heat",
            BlocksThermal => "BlocksThermal",
            Flipbook(_) => "Flipbook",
            Soft(_) => "Soft",
            Mesh(_) => "Mesh",
            Stretch(_) => "Stretch",
            Trail(_) => "Trail",
            Light(_) => "Light",
            Cpu(_) => "Cpu",
            Gpu(_) => "Gpu",
        }
    }

    /// Whether more than one of the module in a stack means anything (sub-emitters and custom
    /// modules stack; a second Rate replaces the first).
    pub fn repeats(&self) -> bool {
        matches!(self, Self::SubEmitter(_) | Self::Cpu(_) | Self::Gpu(_))
    }
}

/// Every built-in module's name and stage, in the order the stacks list them: what the editor's
/// "add module" menu and the MCP reference offer.
pub const BUILT_IN_MODULES: &[(&str, Stage)] = &[
    ("Rate", Stage::Spawn),
    ("Burst", Stage::Spawn),
    ("Capacity", Stage::Spawn),
    ("Lifetime", Stage::Spawn),
    ("Speed", Stage::Spawn),
    ("Cone", Stage::Spawn),
    ("Flat", Stage::Spawn),
    ("Area", Stage::Spawn),
    ("Rotation", Stage::Spawn),
    ("InheritWind", Stage::Spawn),
    ("Duration", Stage::Spawn),
    ("StartStopped", Stage::Spawn),
    ("DespawnWhenDone", Stage::Spawn),
    ("Gravity", Stage::Update),
    ("Drag", Stage::Update),
    ("SpeedOverLife", Stage::Update),
    ("DragOverLife", Stage::Update),
    ("Collision", Stage::Update),
    ("SubEmitter", Stage::Update),
    ("Grid", Stage::Update),
    ("Size", Stage::Render),
    ("SizeOverLife", Stage::Render),
    ("Color", Stage::Render),
    ("ColorOverLife", Stage::Render),
    ("AlphaOverLife", Stage::Render),
    ("RotationOverLife", Stage::Render),
    ("Texture", Stage::Render),
    ("Additive", Stage::Render),
    ("Lit", Stage::Render),
    ("KeepDensity", Stage::Render),
    ("Heat", Stage::Render),
    ("BlocksThermal", Stage::Render),
    ("Flipbook", Stage::Render),
    ("Soft", Stage::Render),
    ("Mesh", Stage::Render),
    ("Stretch", Stage::Render),
    ("Trail", Stage::Render),
    ("Light", Stage::Render),
];

/// A module out of place or repeated, found by [`EmitterDesc::problems`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub emitter: String,
    pub stage: Stage,
    pub index: usize,
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "emitter `{}`, {} module {}: {}",
            self.emitter,
            self.stage.name(),
            self.index,
            self.message
        )
    }
}

impl EmitterDesc {
    /// The stack of a stage.
    pub fn stack(&self, stage: Stage) -> &Vec<Module> {
        match stage {
            Stage::Spawn => &self.spawn,
            Stage::Update => &self.update,
            Stage::Render => &self.render,
        }
    }

    pub fn stack_mut(&mut self, stage: Stage) -> &mut Vec<Module> {
        match stage {
            Stage::Spawn => &mut self.spawn,
            Stage::Update => &mut self.update,
            Stage::Render => &mut self.render,
        }
    }

    /// Every module, with its stage and index, in stack order.
    pub fn modules(&self) -> impl Iterator<Item = (Stage, usize, &Module)> + '_ {
        Stage::ALL.into_iter().flat_map(move |stage| {
            self.stack(stage)
                .iter()
                .enumerate()
                .map(move |(i, m)| (stage, i, m))
        })
    }

    /// Modules in the wrong stack, a CPU module in the render stack, and built-in modules
    /// repeated (the later one wins when lowering; the editor shows the earlier as overridden).
    pub fn problems(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        for stage in Stage::ALL {
            let mut seen: Vec<&str> = Vec::new();
            for (index, module) in self.stack(stage).iter().enumerate() {
                let problem = |message: String| Problem {
                    emitter: self.name.clone(),
                    stage,
                    index,
                    message,
                };
                match module.stage() {
                    Some(own) if own != stage => out.push(problem(format!(
                        "{} belongs in the {} stack",
                        module.name(),
                        own.name()
                    ))),
                    None if stage == Stage::Render => out.push(problem(
                        "a CPU module runs in the spawn or the update stack".to_owned(),
                    )),
                    _ => {}
                }
                if !module.repeats() {
                    if seen.contains(&module.name()) {
                        out.push(problem(format!(
                            "{} is already in this stack; this one replaces it",
                            module.name()
                        )));
                    }
                    seen.push(module.name());
                }
            }
        }
        out
    }
}

/// An emitter lowered for a tier: the particle description the simulation runs, and what the
/// stack adds beside it.
#[derive(Debug, Clone, PartialEq)]
pub struct LoweredEmitter {
    pub name: String,
    pub particles: ParticlesDesc,
    /// CPU modules, in stack order with their stage.
    pub cpu: Vec<(Stage, CpuModuleDesc)>,
    /// GPU modules, in stack order.
    pub gpu: Vec<GpuModuleDesc>,
    pub light: Option<ParticleLightDesc>,
    pub grid: Option<GridDesc>,
}

impl LoweredEmitter {
    /// Whether the emitter's particles must be stepped on the CPU (a CPU update module moves
    /// them, so they cannot be placed in closed form).
    pub fn stepped(&self) -> bool {
        self.cpu.iter().any(|(stage, _)| *stage == Stage::Update)
    }
}

/// Which renderer tier an effect is lowered for: the Downlevel tier keeps a grid's particles on
/// the CPU at a reduced count (76c).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Tier {
    #[default]
    Full,
    Downlevel,
}

/// The modules an emitter that is nothing but the defaults is written with, so a converted
/// stack always shows the settings an artist reaches for first.
fn core_modules(desc: &ParticlesDesc) -> [Vec<Module>; 3] {
    let spawn = vec![
        Module::Rate(desc.rate),
        Module::Capacity(desc.max_particles),
        Module::Lifetime(desc.lifetime),
        Module::Speed(desc.speed),
        Module::Cone {
            direction: desc.direction,
            spread: desc.spread_degrees,
        },
    ];
    let render = vec![
        Module::Size(desc.size),
        Module::Color {
            start: desc.color_start,
            end: desc.color_end,
        },
        Module::Additive(desc.additive),
    ];
    [spawn, Vec::new(), render]
}

/// An existing emitter description as a module stack (76a): the core modules always, and a
/// module for every other field that differs from the default. [`lower`] gives back exactly
/// `desc`.
pub fn from_particles(name: &str, desc: &ParticlesDesc) -> EmitterDesc {
    let default = ParticlesDesc::default();
    let [mut spawn, mut update, mut render] = core_modules(desc);
    if desc.burst != default.burst {
        spawn.insert(1, Module::Burst(desc.burst));
    }
    if desc.flat {
        spawn.push(Module::Flat);
    }
    if desc.area != default.area {
        spawn.push(Module::Area(desc.area));
    }
    if desc.rotation != default.rotation {
        spawn.push(Module::Rotation(desc.rotation));
    }
    if desc.wind.to_bits() != default.wind.to_bits() {
        spawn.push(Module::InheritWind(desc.wind));
    }
    if let Some(duration) = desc.duration {
        spawn.push(Module::Duration(duration));
    }
    if !desc.emitting {
        spawn.push(Module::StartStopped);
    }
    if desc.despawn_when_done {
        spawn.push(Module::DespawnWhenDone);
    }
    if desc.gravity != default.gravity {
        update.push(Module::Gravity(desc.gravity));
    }
    if desc.drag.to_bits() != default.drag.to_bits() {
        update.push(Module::Drag(desc.drag));
    }
    if let Some(curve) = &desc.speed_curve {
        update.push(Module::SpeedOverLife(LifeCurve::Linear(curve.clone())));
    }
    if let Some(curve) = &desc.drag_curve {
        update.push(Module::DragOverLife(LifeCurve::Linear(curve.clone())));
    }
    if let Some(collision) = &desc.collision {
        update.push(Module::Collision(collision.clone()));
    }
    for sub in &desc.sub_emitters {
        update.push(Module::SubEmitter(sub.clone()));
    }
    if let Some(curve) = &desc.size_curve {
        render.push(Module::SizeOverLife(LifeCurve::Linear(curve.clone())));
    }
    if let Some(gradient) = &desc.color_gradient {
        render.push(Module::ColorOverLife(gradient.clone()));
    }
    if let Some(curve) = &desc.alpha_curve {
        render.push(Module::AlphaOverLife(LifeCurve::Linear(curve.clone())));
    }
    if let Some(curve) = &desc.rotation_curve {
        render.push(Module::RotationOverLife(LifeCurve::Linear(curve.clone())));
    }
    if let Some(texture) = &desc.texture {
        render.push(Module::Texture(texture.clone()));
    }
    if desc.lit {
        render.push(Module::Lit);
    }
    if desc.keep_density {
        render.push(Module::KeepDensity);
    }
    if let Some(kelvin) = desc.heat {
        render.push(Module::Heat(kelvin));
    }
    if desc.blocks_thermal {
        render.push(Module::BlocksThermal);
    }
    if let Some(book) = &desc.flipbook {
        render.push(Module::Flipbook(*book));
    }
    if desc.soft.to_bits() != default.soft.to_bits() {
        render.push(Module::Soft(desc.soft));
    }
    if let Some(mesh) = &desc.mesh {
        render.push(Module::Mesh(Box::new(mesh.clone())));
    }
    if desc.stretch.to_bits() != default.stretch.to_bits() {
        render.push(Module::Stretch(desc.stretch));
    }
    if let Some(trail) = &desc.trail {
        render.push(Module::Trail(Box::new(trail.clone())));
    }
    EmitterDesc {
        name: name.to_owned(),
        spawn,
        update,
        render,
    }
}

/// An emitter's stacks lowered for `tier`: each built-in module sets its field of a default
/// [`ParticlesDesc`] in stack order (spawn, update, render; a later module of the same kind
/// replaces an earlier one), and the rest is gathered beside it.
pub fn lower(emitter: &EmitterDesc, tier: Tier) -> LoweredEmitter {
    let mut desc = ParticlesDesc::default();
    let mut cpu = Vec::new();
    let mut gpu = Vec::new();
    let mut light = None;
    let mut grid = None;
    for (stage, _, module) in emitter.modules() {
        match module {
            Module::Rate(rate) => desc.rate = *rate,
            Module::Burst(count) => desc.burst = *count,
            Module::Capacity(max) => desc.max_particles = *max,
            Module::Lifetime(range) => desc.lifetime = *range,
            Module::Speed(range) => desc.speed = *range,
            Module::Cone { direction, spread } => {
                desc.direction = *direction;
                desc.spread_degrees = *spread;
            }
            Module::Flat => desc.flat = true,
            Module::Area(area) => desc.area = *area,
            Module::Rotation(range) => desc.rotation = *range,
            Module::InheritWind(wind) => desc.wind = *wind,
            Module::Duration(seconds) => desc.duration = Some(*seconds),
            Module::StartStopped => desc.emitting = false,
            Module::DespawnWhenDone => desc.despawn_when_done = true,
            Module::Gravity(gravity) => desc.gravity = *gravity,
            Module::Drag(drag) => desc.drag = *drag,
            Module::SpeedOverLife(curve) => desc.speed_curve = Some(curve.to_desc()),
            Module::DragOverLife(curve) => desc.drag_curve = Some(curve.to_desc()),
            Module::Collision(collision) => desc.collision = Some(collision.clone()),
            Module::SubEmitter(sub) => desc.sub_emitters.push(sub.clone()),
            Module::Grid(g) => grid = Some(g.clone()),
            Module::Size(size) => desc.size = *size,
            Module::SizeOverLife(curve) => desc.size_curve = Some(curve.to_desc()),
            Module::Color { start, end } => {
                desc.color_start = *start;
                desc.color_end = *end;
            }
            Module::ColorOverLife(gradient) => desc.color_gradient = Some(gradient.clone()),
            Module::AlphaOverLife(curve) => desc.alpha_curve = Some(curve.to_desc()),
            Module::RotationOverLife(curve) => desc.rotation_curve = Some(curve.to_desc()),
            Module::Texture(file) => desc.texture = Some(file.clone()),
            Module::Additive(additive) => desc.additive = *additive,
            Module::Lit => desc.lit = true,
            Module::KeepDensity => desc.keep_density = true,
            Module::Heat(kelvin) => desc.heat = Some(*kelvin),
            Module::BlocksThermal => desc.blocks_thermal = true,
            Module::Flipbook(book) => desc.flipbook = Some(*book),
            Module::Soft(soft) => desc.soft = *soft,
            Module::Mesh(mesh) => desc.mesh = Some((**mesh).clone()),
            Module::Stretch(stretch) => desc.stretch = *stretch,
            Module::Trail(trail) => desc.trail = Some((**trail).clone()),
            Module::Light(l) => light = Some(*l),
            Module::Cpu(module) => {
                // A CPU module in the render stack is a problem the editor shows; it runs where
                // it would have been nearest, the update stack.
                let stage = if stage == Stage::Spawn {
                    Stage::Spawn
                } else {
                    Stage::Update
                };
                cpu.push((stage, module.clone()));
            }
            Module::Gpu(module) => gpu.push(module.clone()),
        }
    }
    // The Downlevel tier has no grid simulation: the emitter stays CPU particles, fewer of them
    // (76c).
    if let (Tier::Downlevel, Some(g)) = (tier, &grid) {
        let keep = g.downlevel_fraction.clamp(0.0, 1.0);
        desc.max_particles = ((desc.max_particles as f32 * keep).round() as u32).max(1);
        desc.rate *= keep;
        desc.burst = (desc.burst as f32 * keep).round() as u32;
    }
    LoweredEmitter {
        name: emitter.name.clone(),
        particles: desc,
        cpu,
        gpu,
        light,
        grid,
    }
}

/// Every emitter of an effect lowered for `tier`.
pub fn lower_effect(effect: &EffectDesc, tier: Tier) -> Vec<LoweredEmitter> {
    effect.emitters.iter().map(|e| lower(e, tier)).collect()
}

/// An existing `*.particles.ron` description as a one-emitter effect, named `name`.
pub fn effect_from_particles(name: &str, desc: &ParticlesDesc) -> EffectDesc {
    EffectDesc {
        emitters: vec![from_particles(name, desc)],
        ..Default::default()
    }
}

impl EffectDesc {
    pub fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    /// Reads an effect file. A `*.particles.ron` is read as the one-emitter effect it converts to
    /// (76a), so anything that names an effect can name either.
    pub fn load(path: &Path) -> Result<Self, String> {
        // Through the VFS, so an effect in a mounted pack loads as a loose one does.
        let text =
            ackee_vfs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("emitter");
        if let Some(stem) = name.strip_suffix(".particles.ron") {
            let desc: ParticlesDesc =
                ron::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
            return Ok(effect_from_particles(stem, &desc));
        }
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The effect as its file's text, pretty and in a fixed order.
    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new()
            .depth_limit(6)
            .struct_names(false)
            .separate_tuple_members(false);
        ron::ser::to_string_pretty(self, config).expect("an effect serializes")
    }

    pub fn emitter(&self, name: &str) -> Option<&EmitterDesc> {
        self.emitters.iter().find(|e| e.name == name)
    }

    pub fn emitter_mut(&mut self, name: &str) -> Option<&mut EmitterDesc> {
        self.emitters.iter_mut().find(|e| e.name == name)
    }

    /// Every emitter's problems.
    pub fn problems(&self) -> Vec<Problem> {
        let mut out: Vec<Problem> = self
            .emitters
            .iter()
            .flat_map(EmitterDesc::problems)
            .collect();
        let mut names: Vec<&str> = Vec::new();
        for emitter in &self.emitters {
            if names.contains(&emitter.name.as_str()) {
                out.push(Problem {
                    emitter: emitter.name.clone(),
                    stage: Stage::Spawn,
                    index: 0,
                    message: "two emitters share this name".to_owned(),
                });
            }
            names.push(&emitter.name);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An effect in a mounted pack loads as a loose one does: a packaged game's muzzle flashes
    /// were read from the disk, where there is no file.
    #[test]
    fn an_effect_loads_out_of_a_mounted_pack() {
        let text = r#"(emitters: [(name: "light", spawn: [Burst(1)], update: [], render: [])])"#;
        let mut pack = ackee_vfs::PackWriter::new();
        pack.add("effects/flash.fx.ron", text.as_bytes().to_vec(), true)
            .unwrap();
        let root = std::env::temp_dir().join(format!("ackee_fx_packed_{}", std::process::id()));
        ackee_vfs::mount(&root, ackee_vfs::Pack::from_bytes(pack.to_bytes()).unwrap());
        let loaded = EffectDesc::load(&root.join("effects/flash.fx.ron")).unwrap();
        assert_eq!(loaded, EffectDesc::parse(text).unwrap());
        assert!(EffectDesc::load(&root.join("effects/missing.fx.ron")).is_err());
    }

    #[test]
    fn a_default_emitter_converts_and_lowers_back() {
        let desc = ParticlesDesc::default();
        let stack = from_particles("dot", &desc);
        assert_eq!(lower(&stack, Tier::Full).particles, desc);
        assert!(stack.problems().is_empty());
        assert_eq!(stack.spawn.len(), 5);
        assert_eq!(stack.render.len(), 3);
    }

    #[test]
    fn every_field_round_trips_through_its_module() {
        let desc = ParticlesDesc {
            rate: 7.0,
            burst: 3,
            max_particles: 99,
            lifetime: [0.1, 0.4],
            speed: [2.0, 3.0],
            direction: [1.0, 0.0, 0.0],
            spread_degrees: 90.0,
            flat: true,
            area: [1.0, 2.0, 3.0],
            gravity: [0.0, -9.8, 0.0],
            drag: 0.25,
            size: [1.0, 2.0],
            color_start: [0.1, 0.2, 0.3, 0.4],
            color_end: [0.5, 0.6, 0.7, 0.8],
            texture: Some("t.png".into()),
            additive: false,
            lit: true,
            wind: 0.5,
            emitting: false,
            duration: Some(3.0),
            despawn_when_done: true,
            size_curve: Some(CurveDesc::new(&[(0.0, 1.0), (1.0, 0.0)])),
            color_gradient: Some(GradientDesc::new(&[(0.0, [1.0; 4]), (1.0, [0.0; 4])])),
            alpha_curve: Some(CurveDesc::new(&[(0.0, 0.0), (1.0, 1.0)])),
            speed_curve: Some(CurveDesc::new(&[(0.0, 1.0), (1.0, 0.5)])),
            drag_curve: Some(CurveDesc::new(&[(0.0, 1.0), (1.0, 2.0)])),
            rotation: [-10.0, 10.0],
            rotation_curve: Some(CurveDesc::new(&[(0.0, 0.0), (1.0, 90.0)])),
            flipbook: Some(FlipbookDesc {
                columns: 4,
                rows: 2,
                frames: 8,
                fps: 12.0,
                blend: true,
            }),
            soft: 0.3,
            collision: Some(ParticleCollisionDesc::default()),
            sub_emitters: vec![SubEmitterDesc::default(), SubEmitterDesc::default()],
            mesh: None,
            stretch: 0.1,
            trail: Some(TrailDesc::default()),
            keep_density: true,
            heat: Some(600.0),
            blocks_thermal: true,
        };
        let stack = from_particles("all", &desc);
        assert_eq!(lower(&stack, Tier::Full).particles, desc);
        assert_eq!(lower(&stack, Tier::Downlevel).particles, desc);
        let effect = EffectDesc {
            emitters: vec![stack],
            ..Default::default()
        };
        let text = effect.to_ron();
        assert_eq!(EffectDesc::parse(&text).unwrap(), effect, "{text}");
    }

    #[test]
    fn modules_out_of_place_and_repeated_are_problems() {
        let emitter = EmitterDesc {
            name: "e".into(),
            spawn: vec![
                Module::Rate(1.0),
                Module::Gravity([0.0; 3]),
                Module::Rate(2.0),
            ],
            update: vec![],
            render: vec![Module::Cpu(CpuModuleDesc {
                graph: "g.graph.ron".into(),
                function: "Update".into(),
            })],
        };
        let problems = emitter.problems();
        assert_eq!(problems.len(), 3, "{problems:?}");
        // The later Rate wins.
        assert_eq!(lower(&emitter, Tier::Full).particles.rate, 2.0);
    }

    #[test]
    fn smooth_curves_bake_at_the_simulation_samples() {
        let curve = ackee_curve::Curve::new(vec![
            ackee_curve::CurveKey::new(0.0, 0.0),
            ackee_curve::CurveKey::new(0.5, 1.0),
            ackee_curve::CurveKey::new(1.0, 0.0),
        ]);
        let baked = LifeCurve::Smooth(curve.clone()).to_desc();
        assert_eq!(baked.keys.len(), BAKED_KEYS);
        for i in 0..BAKED_KEYS {
            let t = i as f32 / (BAKED_KEYS - 1) as f32;
            assert_eq!(baked.sample(t), curve.evaluate(t));
        }
    }

    #[test]
    fn the_downlevel_tier_keeps_a_fraction_of_a_grid_emitter() {
        let mut emitter = from_particles(
            "smoke",
            &ParticlesDesc {
                rate: 100.0,
                max_particles: 400,
                ..Default::default()
            },
        );
        emitter.update.push(Module::Grid(GridDesc::default()));
        let full = lower(&emitter, Tier::Full);
        let down = lower(&emitter, Tier::Downlevel);
        assert_eq!(full.particles.max_particles, 400);
        assert_eq!(down.particles.max_particles, 100);
        assert_eq!(down.particles.rate, 25.0);
        assert!(full.grid.is_some() && down.grid.is_some());
    }
}
