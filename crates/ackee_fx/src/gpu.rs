//! GPU modules (76b): a material function graph compiled by `ackee_material` -- the Phase 74
//! compiler, not a second one -- into WGSL that runs once per particle, validated by naga and
//! held to the material CPU evaluator.
//!
//! A module is a `*.matgraph.ron` of Function Inputs and Function Outputs. Its inputs are the
//! particle's, by name:
//!
//! | Function Input | width | what it is                                    |
//! |----------------|-------|-----------------------------------------------|
//! | `Position`     | 3     | where the particle is                         |
//! | `Velocity`     | 3     | how fast it is going                          |
//! | `Color`        | 4     | its colour as the stack has it                |
//! | `Age`          | 1     | seconds since it was born                     |
//! | `Life`         | 1     | `Age / lifetime`, 0 to 1                      |
//! | `Size`         | 1     | its size as the stack has it                  |
//! | `Random`       | 1     | a number in [0, 1) fixed for the particle     |
//! | `Time`         | 1     | seconds since the effect started              |
//!
//! and its outputs replace what is drawn: `Color` (4), `Size` (1) and `Offset` (3, added to
//! where the billboard is drawn). A GPU module is **visual only**: it never moves a particle
//! where gameplay or the parity reports see it.
//!
//! The subset a module may use is the material graph's value nodes -- maths, vectors, noise,
//! parameters, functions and custom WGSL. Textures and what reads the frame (Scene Color, Depth
//! Fade, Dynamic Irradiance, Wetness, screen position, pixel depth, parallax) are refused with
//! their reason: a particle has no surface to sample them at.
//!
//! How it is compiled: the module is placed, as a Material Function node, in a wrapper graph
//! whose inputs are the material inputs a particle fills -- `world_position` the position,
//! `geometry_normal` the velocity, `vertex_color` the colour, `paint` (age, life, size, random)
//! and `time` -- and whose Function Outputs are the module's. `ackee_material` compiles that
//! wrapper to one `graph_function_<n>(c: GraphContext) -> vec4<f32>` per output, and the kernel
//! here fills a `GraphContext` from each particle and calls them.

use std::collections::BTreeMap;

use ackee_graph::GraphAsset;
use ackee_material::eval::{Bindings, SampleContext, Value};
use ackee_material::program::{Op, Program, Ref};
use ackee_material::{CompileOptions, Tier};

/// The particle inputs a module may declare, and how wide each is.
pub const INPUTS: [(&str, u8); 8] = [
    ("Position", 3),
    ("Velocity", 3),
    ("Color", 4),
    ("Age", 1),
    ("Life", 1),
    ("Size", 1),
    ("Random", 1),
    ("Time", 1),
];

/// The outputs a module may have, and how wide each is.
pub const OUTPUTS: [(&str, u8); 3] = [("Color", 4), ("Size", 1), ("Offset", 3)];

/// One particle as a GPU module reads it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ParticleIn {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub color: [f32; 4],
    pub age: f32,
    pub lifetime: f32,
    pub size: f32,
    pub random: f32,
}

/// What a module made of one particle: the outputs it has, in [`GpuModule::outputs`] order.
pub type ParticleOut = Vec<[f32; 4]>;

/// A GPU module compiled for the Full tier.
#[derive(Debug, Clone)]
pub struct GpuModule {
    pub graph: String,
    pub program: Program,
    /// The module's outputs, in the order the generated functions are numbered.
    pub outputs: Vec<String>,
    /// The generated functions, after `ackee_material`'s library.
    pub wgsl: String,
    /// The whole kernel (gpu jobs' prelude, the particle prelude, the library, the generated
    /// code and the entry point), as naga validated it.
    pub kernel: String,
    /// The naga instruction estimate: what the debugger shows as the module's cost.
    pub instructions: usize,
}

/// Why a module was refused.
fn refuse(graph: &str, message: impl std::fmt::Display) -> String {
    format!("{graph}: {message}")
}

fn names_of(asset: &GraphAsset, key: &str) -> Vec<String> {
    let mut nodes: Vec<_> = asset
        .event_graphs
        .iter()
        .flat_map(|g| g.nodes.iter())
        .filter(|n| n.key == key)
        .collect();
    nodes.sort_by_key(|n| n.id);
    let mut names: Vec<String> = nodes
        .iter()
        .filter_map(|n| match n.settings.get("name") {
            Some(ackee_graph::PropertyLiteral::Text(s)) => Some(s.clone()),
            _ => None,
        })
        .collect();
    names.dedup();
    names
}

/// The wrapper graph a module is compiled through (see the module documentation).
fn wrapper(inputs: &[String], outputs: &[String]) -> String {
    let quoted = |names: &[String]| {
        names
            .iter()
            .map(|n| format!("\"{n}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut nodes = vec![
        "(id: 1, key: \"material.WorldPosition\")".to_owned(),
        "(id: 2, key: \"material.VertexNormal\")".to_owned(),
        "(id: 3, key: \"material.VertexColor\")".to_owned(),
        "(id: 4, key: \"material.PaintWeights\")".to_owned(),
        "(id: 5, key: \"material.Time\")".to_owned(),
        format!(
            "(id: 10, key: \"material.Function\", settings: {{\"graph\": \"module\", \"inputs\": [{}], \"outputs\": [{}]}})",
            quoted(inputs),
            quoted(outputs)
        ),
    ];
    let mut links = Vec::new();
    for input in inputs {
        let from = match input.as_str() {
            "Position" => "(1, \"Out\")",
            "Velocity" => "(2, \"Out\")",
            "Color" => "(3, \"RGBA\")",
            "Age" => "(4, \"R\")",
            "Life" => "(4, \"G\")",
            "Size" => "(4, \"B\")",
            "Random" => "(4, \"A\")",
            _ => "(5, \"Seconds\")",
        };
        links.push(format!("(from: {from}, to: (10, \"{input}\"))"));
    }
    for (i, output) in outputs.iter().enumerate() {
        let id = 20 + i;
        nodes.push(format!(
            "(id: {id}, key: \"material.FunctionOutput\", settings: {{\"name\": \"{output}\"}})"
        ));
        links.push(format!("(from: (10, \"{output}\"), to: ({id}, \"In\"))"));
    }
    format!(
        "(version: 1, kind: Material, event_graphs: [(name: \"Material\", nodes: [{}], links: [{}])])",
        nodes.join(", "),
        links.join(", ")
    )
}

/// The particle prelude: what `ackee_material`'s library asks of the pass that runs a graph,
/// for a compute kernel with no surface. Parameters come from a buffer; textures are declared
/// for the library's helpers but a module may not sample them.
const PRELUDE: &str = r#"
@group(1) @binding(0) var material_sampler: sampler;
@group(1) @binding(1) var base_color_texture: texture_2d<f32>;
@group(1) @binding(2) var normal_texture: texture_2d<f32>;
@group(1) @binding(3) var metallic_roughness_texture: texture_2d<f32>;
@group(1) @binding(4) var occlusion_texture: texture_2d<f32>;
@group(1) @binding(5) var emissive_texture: texture_2d<f32>;
@group(1) @binding(6) var clearcoat_texture: texture_2d<f32>;
@group(1) @binding(7) var sheen_texture: texture_2d<f32>;
@group(1) @binding(8) var layer_texture: texture_2d<f32>;
@group(1) @binding(9) var height_texture: texture_2d<f32>;
@group(1) @binding(10) var detail_normal_texture: texture_2d<f32>;

struct ParticleIn {
    position_age: vec4<f32>,
    velocity_lifetime: vec4<f32>,
    color: vec4<f32>,
    // x: size, y: random, z: the effect's time
    extra: vec4<f32>,
};

@group(0) @binding(1) var<storage, read> particles: array<ParticleIn>;
// The module's parameters (32), then the globals (8).
@group(0) @binding(2) var<storage, read> fx_parameters: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> fx_out: array<vec4<f32>>;

fn gm_sample(t: texture_2d<f32>, map: u32, uv: vec2<f32>, uv1: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(t, material_sampler, uv, 0.0);
}

fn gm_sample_at(t: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(t, material_sampler, uv, 0.0);
}

fn gm_param(i: u32) -> vec4<f32> {
    return fx_parameters[i];
}

fn gm_global(i: u32) -> vec4<f32> {
    return fx_parameters[32u + i];
}
"#;

/// The kernel's entry point: a `GraphContext` from the particle, then each output.
fn entry(outputs: usize) -> String {
    let mut calls = String::new();
    for i in 0..outputs {
        calls.push_str(&format!(
            "    fx_out[item * {outputs}u + {i}u] = graph_function_{i}(c);\n"
        ));
    }
    format!(
        r#"
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
    if id.x >= slice.count {{
        return;
    }}
    let item = slice.offset + id.x;
    // Every binding is used, so the layout the pipeline derives has them all.
    _ = fx_parameters[0];
    let p = particles[item];
    let lifetime = p.velocity_lifetime.w;
    var life = 1.0;
    if lifetime > 0.0 {{
        life = clamp(p.position_age.w / lifetime, 0.0, 1.0);
    }}
    var c: GraphContext;
    c.uv = vec2<f32>(life, p.extra.y);
    c.uv1 = vec2<f32>(0.0, 0.0);
    c.world_position = p.position_age.xyz;
    c.geometry_normal = p.velocity_lifetime.xyz;
    c.to_eye = vec3<f32>(0.0, 0.0, 1.0);
    c.view_tangent = vec3<f32>(0.0, 0.0, 1.0);
    c.camera_position = vec3<f32>(0.0, 0.0, 0.0);
    c.screen_uv = vec2<f32>(0.5, 0.5);
    c.view_depth = 0.0;
    c.time = p.extra.z;
    c.vertex_color = p.color;
    c.paint = vec4<f32>(p.position_age.w, life, p.extra.x, p.extra.y);
    c.clip_position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
{calls}}}
"#
    )
}

/// Whether an instruction reads what a particle does not have.
fn refused_op(op: &Op) -> Option<&'static str> {
    use ackee_material::program::Input;
    match op {
        Op::Sample { .. }
        | Op::Triplanar { .. }
        | Op::WorldAligned { .. }
        | Op::Parallax { .. }
        | Op::DetailNormal { .. } => Some("a GPU particle module cannot sample textures"),
        Op::SceneColor { .. } | Op::DepthFade { .. } | Op::Irradiance | Op::Wetness => {
            Some("a GPU particle module cannot read the frame")
        }
        Op::Input(
            Input::ScreenPosition
            | Input::PixelDepth
            | Input::ViewTangent
            | Input::ViewDirection
            | Input::CameraPosition
            | Input::TexCoord0
            | Input::TexCoord1,
        ) => Some("a GPU particle module reads the particle's inputs, not a surface's"),
        _ => None,
    }
}

impl GpuModule {
    /// Compiles a module graph: checks its inputs and outputs, compiles the wrapper through
    /// `ackee_material`, refuses what a particle cannot read, and validates the kernel with
    /// naga.
    pub fn compile(asset: &GraphAsset, graph: &str) -> Result<Self, String> {
        if !asset.is_material() {
            return Err(refuse(graph, "a GPU module is a material function graph"));
        }
        let inputs = names_of(asset, "material.FunctionInput");
        for input in &inputs {
            if !INPUTS.iter().any(|(n, _)| n == input) {
                return Err(refuse(
                    graph,
                    format!("`{input}` is not a particle input (see ackee_fx::gpu::INPUTS)"),
                ));
            }
        }
        let outputs = names_of(asset, "material.FunctionOutput");
        if outputs.is_empty() {
            return Err(refuse(
                graph,
                "a GPU module has at least one Function Output",
            ));
        }
        for output in &outputs {
            if !OUTPUTS.iter().any(|(n, _)| n == output) {
                return Err(refuse(
                    graph,
                    format!("`{output}` is not a particle output: Color, Size or Offset"),
                ));
            }
        }
        let text = wrapper(&inputs, &outputs);
        let wrapper = GraphAsset::parse(&text, std::path::Path::new("module.matgraph.ron"))
            .map_err(|e| refuse(graph, format!("the wrapper does not parse: {e}")))?;
        let switches = BTreeMap::new();
        let module = asset.clone();
        let loader = move |name: &str| -> Result<GraphAsset, String> {
            if name == "module" {
                Ok(module.clone())
            } else {
                Err(format!("a GPU module calls no other graph (`{name}`)"))
            }
        };
        let compiled = ackee_material::compile_material(
            &wrapper,
            CompileOptions {
                tier: Tier::Full,
                switches: &switches,
                loader: &loader,
            },
        )
        .map_err(|e| refuse(graph, e.message))?;
        for instruction in &compiled.program.instructions {
            if let Some(reason) = refused_op(&instruction.op) {
                return Err(refuse(graph, reason));
            }
        }
        let kernel = format!(
            "{}{}\n{}\n{}",
            ackee_gpu_jobs::KERNEL_PRELUDE,
            PRELUDE,
            compiled.wgsl,
            entry(outputs.len())
        );
        ackee_material::validate_wgsl(&kernel)
            .map_err(|e| refuse(graph, format!("the kernel does not validate: {e}")))?;
        Ok(Self {
            graph: graph.to_owned(),
            program: compiled.program,
            outputs,
            wgsl: compiled.wgsl,
            kernel,
            instructions: compiled.instructions,
        })
    }

    /// Reads and compiles a module from its file.
    pub fn load(asset_root: &std::path::Path, graph: &str) -> Result<Self, String> {
        let path = asset_root.join(graph);
        let text = ackee_vfs::read_to_string(&path).map_err(|e| refuse(graph, e))?;
        let asset = GraphAsset::parse(&text, &path).map_err(|e| e.to_string())?;
        Self::compile(&asset, graph)
    }

    /// The module's parameters at their defaults, then the globals at one: what the kernel's
    /// parameter buffer holds unless an effect sets them.
    pub fn default_parameters(&self) -> Vec<[f32; 4]> {
        let mut out = vec![[0.0; 4]; ackee_material::MAX_PARAMETERS + ackee_material::MAX_GLOBALS];
        for (i, p) in self.program.parameters.iter().enumerate() {
            out[i] = p.default;
        }
        for g in out.iter_mut().skip(ackee_material::MAX_PARAMETERS) {
            *g = [1.0; 4];
        }
        out
    }

    /// The CPU reference: what the kernel computes for each particle, through the material
    /// evaluator.
    pub fn run_cpu(&self, particles: &[ParticleIn], time: f32) -> Vec<ParticleOut> {
        let parameters = self.default_parameters();
        let bindings = Bindings {
            parameters: parameters[..ackee_material::MAX_PARAMETERS].to_vec(),
            globals: parameters[ackee_material::MAX_PARAMETERS..].to_vec(),
            ..Default::default()
        };
        let roots: Vec<Ref> = self
            .outputs
            .iter()
            .map(|n| self.program.output(n).expect("an output the module has"))
            .collect();
        particles
            .iter()
            .map(|p| {
                let context = context(p, time);
                let values = ackee_material::eval::evaluate(&self.program, &context, &bindings);
                roots.iter().map(|r| widen(values[*r as usize])).collect()
            })
            .collect()
    }

    /// The GPU path: the kernel over every particle on `jobs`' device.
    pub fn run_gpu(
        &self,
        jobs: &mut ackee_gpu_jobs::GpuJobs,
        particles: &[ParticleIn],
        time: f32,
    ) -> Result<Vec<ParticleOut>, String> {
        if particles.is_empty() {
            return Ok(Vec::new());
        }
        let packed: Vec<[f32; 16]> = particles
            .iter()
            .map(|p| {
                [
                    p.position[0],
                    p.position[1],
                    p.position[2],
                    p.age,
                    p.velocity[0],
                    p.velocity[1],
                    p.velocity[2],
                    p.lifetime,
                    p.color[0],
                    p.color[1],
                    p.color[2],
                    p.color[3],
                    p.size,
                    p.random,
                    time,
                    0.0,
                ]
            })
            .collect();
        let parameters = self.default_parameters();
        let n = self.outputs.len();
        let size = (particles.len() * n * 16) as u64;
        let outputs = jobs.run_kernel(
            &format!("fx module {}", self.graph),
            &self.kernel,
            particles.len() as u32,
            &[
                ackee_gpu_jobs::Binding::Read(bytemuck::cast_slice(&packed)),
                ackee_gpu_jobs::Binding::Read(bytemuck::cast_slice(&parameters)),
                ackee_gpu_jobs::Binding::Output(size),
            ],
        )?;
        let values: &[[f32; 4]] = bytemuck::cast_slice(&outputs[0][..size as usize]);
        Ok(values.chunks(n).map(<[[f32; 4]]>::to_vec).collect())
    }
}

/// The context a particle fills (the kernel's `main`, on the CPU).
fn context(p: &ParticleIn, time: f32) -> SampleContext {
    let life = if p.lifetime > 0.0 {
        (p.age / p.lifetime).clamp(0.0, 1.0)
    } else {
        1.0
    };
    SampleContext {
        uv: [life, p.random],
        uv1: [0.0, 0.0],
        world_position: p.position,
        geometry_normal: p.velocity,
        to_eye: [0.0, 0.0, 1.0],
        view_tangent: [0.0, 0.0, 1.0],
        camera_position: [0.0; 3],
        screen_uv: [0.5, 0.5],
        view_depth: 0.0,
        time,
        vertex_color: p.color,
        paint: [p.age, life, p.size, p.random],
    }
}

/// A value at four lanes, as the generated code returns it (a scalar repeated; a shorter
/// vector padded with zeros and a one in w).
fn widen(value: Value) -> [f32; 4] {
    match value.width {
        1 => [value.v[0]; 4],
        4 => value.v,
        w => {
            let mut out = value.v;
            for (lane, x) in out.iter_mut().enumerate().skip(w as usize) {
                *x = if lane == 3 { 1.0 } else { 0.0 };
            }
            out
        }
    }
}

/// The largest difference between two runs, relative above one (the material tests' measure).
pub fn worst_difference(a: &[ParticleOut], b: &[ParticleOut]) -> f32 {
    let mut worst = 0.0f32;
    for (x, y) in a.iter().zip(b) {
        for (u, v) in x.iter().zip(y) {
            for lane in 0..4 {
                let scale = u[lane].abs().max(v[lane].abs()).max(1.0);
                worst = worst.max((u[lane] - v[lane]).abs() / scale);
            }
        }
    }
    worst
}

/// What the GPU is held to: the material tests' arithmetic tolerance.
pub const TOLERANCE: f32 = 2.0e-4;

/// Runs a module over `particles` on the device asked for (Phase 57's rule): the CPU is the
/// reference, and with `verify` both run and the GPU's result is held to the CPU's within
/// [`TOLERANCE`].
pub fn run_module(
    module: &GpuModule,
    particles: &[ParticleIn],
    time: f32,
    device: ackee_gpu_jobs::ToolDevice,
    verify: bool,
) -> Result<(Vec<ParticleOut>, ackee_gpu_jobs::Ran), String> {
    let compare = |gpu: &Vec<ParticleOut>, cpu: &Vec<ParticleOut>| {
        let worst = worst_difference(gpu, cpu);
        if gpu.len() == cpu.len() && worst <= TOLERANCE {
            Ok(())
        } else {
            Err(format!("worst relative difference {worst:e}"))
        }
    };
    let task = ackee_gpu_jobs::Task {
        name: "fx module",
        equivalence: ackee_gpu_jobs::Equivalence::Within(f64::from(TOLERANCE)),
        compare: &compare,
    };
    ackee_gpu_jobs::run(
        device,
        verify,
        &task,
        |jobs| module.run_gpu(jobs, particles, time),
        || module.run_cpu(particles, time),
    )
}
