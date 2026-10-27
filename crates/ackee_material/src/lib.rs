//! Material graphs (Phase 74, milestone "Surface").
//!
//! A material graph (`*.matgraph.ron`) is an [`ackee_graph::GraphAsset`] of kind
//! [`Material`](ackee_graph::GraphKind::Material), edited on the shared graph canvas: nodes from
//! [`ackee_graph::material_nodes`] -- texture samples, parameters, maths, noise, panners,
//! Fresnel, material functions and layers, static switches, custom WGSL -- wired into one output
//! node. The output node names the domain: a mesh's `Surface`, a `Decal`, a `LightFunction`, a
//! `FogDensity`, a `PostProcess` effect or a `Ui` draw; a graph that ends in `FunctionOutput`s
//! is a material function, placed in other graphs as a node.
//!
//! - [`program`]: the graph compiled for a tier into a [`Program`]: value instructions in run
//!   order, the parameters, textures and globals they read, and the outputs. Static switches,
//!   functions and layers are resolved here; a node the Downlevel tier cannot build is refused
//!   with its reason, and so is a graph that samples more textures than the tier's budget.
//! - [`wgsl`]: a program as WGSL. A surface graph becomes `graph_surface(c) -> SurfaceInputs`:
//!   the fixed surface interface (74a) that the renderer's `material_surface` adapter turns into
//!   the surface `shade_lit` lights in forward and the G-buffer pass packs in deferred, so a
//!   graph looks the same in both. Lighting stays the engine's.
//! - [`eval`]: the CPU reference evaluator (74e), which every node is tested against and the GPU
//!   is held to.
//! - [`custom`]: custom WGSL nodes, validated by naga and held to their inputs, and run on the
//!   CPU through the naga IR.
//! - [`instance`]: material instances (`*.material.ron` naming a `parent`), resolved through
//!   any depth of parents, and per-entity parameter blocks (74c).
//! - [`template`]: the engine's template materials expressed as graphs.
//! - [`preview`]: the live preview, drawn by the evaluator on a sphere, cube or plane, and any
//!   node's value as colour.
//!
//! See ADR 0117 and the book's Rendering chapter.

#![forbid(unsafe_code)]

pub mod custom;
pub mod domains;
pub mod eval;
pub mod instance;
pub mod preview;
pub mod program;
pub mod template;
pub mod wgsl;

pub use ackee_graph::GraphAsset;
pub use eval::{Bindings, CpuTexture, SampleContext, Value, evaluate};
pub use instance::{EntityParameters, MaterialInstance, ParameterBlock, resolve_instance};
pub use program::{
    Blend, CompileError, CompileOptions, MAX_GLOBALS, MAX_PARAMETERS, MAX_WORLD_OFFSET, Program,
    TEXTURE_SLOTS, Tier, compile,
};

/// The stand-alone prelude: plain bindings for everything a generated graph asks of its pass.
pub const PRELUDE: &str = include_str!("prelude.wgsl");

/// The most graph materials a project builds before the engine warns (each is a set of
/// pipelines built at start).
pub const GRAPH_MATERIAL_BUDGET: usize = 256;

/// `#ifdef NAME` / `#else` / `#endif` over `text`, for the two tier defines: the stand-alone
/// prelude's only directives.
pub fn preprocess(text: &str, defines: &[&str]) -> String {
    let mut out = String::new();
    let mut stack: Vec<(bool, bool)> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let active = stack.iter().all(|(on, _)| *on);
        if let Some(name) = trimmed.strip_prefix("#ifdef ") {
            stack.push((defines.contains(&name.trim()), active));
        } else if let Some(name) = trimmed.strip_prefix("#ifndef ") {
            stack.push((!defines.contains(&name.trim()), active));
        } else if trimmed == "#else" {
            if let Some(top) = stack.last_mut() {
                top.0 = !top.0;
            }
        } else if trimmed == "#endif" {
            stack.pop();
        } else if active {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// The define a tier's shaders are built with.
pub const fn tier_define(tier: Tier) -> &'static str {
    match tier {
        Tier::Full => "TIER_FULL",
        Tier::Downlevel => "TIER_DOWNLEVEL",
    }
}

/// A material graph ready for a pass: the program, the generated WGSL (library and generated
/// code, without any prelude) and its size.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledMaterial {
    pub program: Program,
    /// The library and the generated functions: what goes after the pass's prelude.
    pub wgsl: String,
    /// The naga instruction estimate (see [`instruction_estimate`]).
    pub instructions: usize,
}

/// A whole module with the stand-alone prelude: what the tests run and the estimate measures.
pub fn standalone_module(program: &Program, wgsl: &str) -> String {
    let prelude = preprocess(PRELUDE, &[tier_define(program.tier)]);
    format!("{prelude}\n{wgsl}")
}

/// Validates a module with naga.
pub fn validate_wgsl(source: &str) -> Result<naga::Module, String> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|e| e.emit_to_string(source))?;
    Ok(module)
}

/// How many naga IR expressions the graph's entry functions are, with the library functions
/// they call counted once each: a rough measure of what a graph costs, which the editor shows
/// beside the node count. Texture samples and the noise's hash are weighted as the several
/// instructions they become.
pub fn instruction_estimate(module: &naga::Module) -> usize {
    let mut total = 0;
    for (_, function) in module.functions.iter() {
        let Some(name) = function.name.as_deref() else {
            continue;
        };
        if !(name.starts_with("graph_") || name.starts_with("gm_custom_")) {
            continue;
        }
        if name == "graph_opacity_mask" || name == "graph_world_offset" {
            continue;
        }
        for (_, expression) in function.expressions.iter() {
            total += match expression {
                naga::Expression::Math { .. } => 2,
                naga::Expression::CallResult(_) => 4,
                naga::Expression::ImageSample { .. } => 4,
                naga::Expression::Literal(_)
                | naga::Expression::Constant(_)
                | naga::Expression::FunctionArgument(_)
                | naga::Expression::LocalVariable(_) => 0,
                _ => 1,
            };
        }
    }
    total
}

/// Compiles a graph for a tier, generates its WGSL and validates it with naga.
pub fn compile_material(
    asset: &ackee_graph::GraphAsset,
    options: CompileOptions<'_>,
) -> Result<CompiledMaterial, CompileError> {
    let program = compile(asset, options)?;
    let wgsl = format!("{}\n{}", wgsl::LIBRARY, wgsl::generate(&program));
    let module =
        validate_wgsl(&standalone_module(&program, &wgsl)).map_err(|message| CompileError {
            at: None,
            message: format!("the generated WGSL does not validate: {message}"),
        })?;
    let instructions = instruction_estimate(&module);
    Ok(CompiledMaterial {
        program,
        wgsl,
        instructions,
    })
}

/// A stable 64-bit hash of a compiled material's WGSL and what its pipelines depend on: the
/// key a renderer shares pipelines by.
pub fn pipeline_key(compiled: &CompiledMaterial) -> u64 {
    // FNV-1a: stable across runs and platforms, which the std hasher is not promised to be.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let settings = &compiled.program.settings;
    let extra = format!(
        "{:?}|{}|{}|{:?}",
        settings.blend, settings.unlit, settings.two_sided, compiled.program.tier
    );
    for byte in compiled.wgsl.bytes().chain(extra.bytes()) {
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}
