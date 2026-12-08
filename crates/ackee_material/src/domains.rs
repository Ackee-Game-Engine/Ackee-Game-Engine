//! The domains beyond a mesh's surface (74d): what a graph of each compiles into where the
//! engine runs it.
//!
//! - **Post-process** graphs join 63c's interface: [`post_effect_source`] is a whole effect,
//!   `fn effect(input: PostInput) -> vec4<f32>`, which the engine hands the renderer as it does
//!   a hand-written one (`*.post.ron` naming a `*.matgraph.ron` as its shader). Scene Color is
//!   the picture at the stage, offset in UV; the parameters are the effect's own
//!   (`params.values`), by name.
//! - **Decal**, **light function**, **fog density** and **UI** graphs compile, validate and
//!   evaluate on the CPU (`graph_decal`, `graph_light_function`, `graph_fog_density`,
//!   `graph_ui`); the passes that would run them are follow-up work (Phase 74d).

use std::fmt::Write as _;

use ackee_graph::registry::MaterialDomain;

use crate::program::{Op, Program};

/// The stand-in a post effect's module gives the library for the bindings it does not have: a
/// post effect samples no material textures (its picture is Scene Color), so these are
/// declared for the library to compile and never read.
const POST_PRELUDE: &str = r"
// ----- a material graph as a post effect (ackee_material::domains) -----
@group(1) @binding(0) var material_sampler: sampler;

fn gm_sample(t: texture_2d<f32>, map: u32, uv: vec2<f32>, uv1: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(1.0);
}

fn gm_sample_at(t: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(1.0);
}

fn gm_global(i: u32) -> vec4<f32> {
    return vec4<f32>(1.0);
}

fn gm_scene_color(c: GraphContext, offset: vec2<f32>) -> vec3<f32> {
    return post_sample(c.screen_uv + offset).rgb;
}

fn gm_depth_fade(c: GraphContext, distance: f32) -> f32 {
    return 1.0;
}

fn gm_wetness(c: GraphContext) -> f32 {
    return 0.0;
}

fn gm_irradiance(c: GraphContext) -> vec3<f32> {
    return vec3<f32>(0.0);
}
";

/// Why a post-process graph cannot be an effect, if it cannot.
pub fn post_effect_refusal(program: &Program) -> Option<String> {
    if program.domain != MaterialDomain::PostProcess {
        return Some(format!(
            "a post effect is a post-process graph, not a {} graph",
            program.domain.label()
        ));
    }
    if !program.textures.is_empty() {
        return Some(
            "a post-process graph samples no textures of its own: the picture is Scene Color"
                .into(),
        );
    }
    if program.parameters.len() > 16 {
        return Some("a post effect has at most 16 parameters".into());
    }
    None
}

/// A post-process graph as a 63c post effect's source. `slots` names, for each of the graph's
/// parameters, the index of the effect parameter (`params.values`) it reads, or `None` to read
/// its default.
pub fn post_effect_source(program: &Program, slots: &[Option<usize>]) -> Result<String, String> {
    if let Some(why) = post_effect_refusal(program) {
        return Err(why);
    }
    let mut out = String::new();
    out.push_str(POST_PRELUDE);
    out.push_str("\nfn gm_param(i: u32) -> vec4<f32> {\n    switch i {\n");
    for (i, parameter) in program.parameters.iter().enumerate() {
        match slots.get(i).copied().flatten() {
            Some(slot) => {
                let _ = writeln!(
                    out,
                    "        case {i}u: {{ return params.values[{slot}]; }}"
                );
            }
            None => {
                let d = parameter.default;
                let _ = writeln!(
                    out,
                    "        case {i}u: {{ return vec4<f32>({}, {}, {}, {}); }}",
                    crate::wgsl::float(d[0]),
                    crate::wgsl::float(d[1]),
                    crate::wgsl::float(d[2]),
                    crate::wgsl::float(d[3])
                );
            }
        }
    }
    out.push_str("        default: { return vec4<f32>(0.0); }\n    }\n}\n");
    out.push_str(crate::wgsl::LIBRARY);
    out.push('\n');
    out.push_str(&crate::wgsl::generate(program));
    out.push_str(
        r"
fn effect(input: PostInput) -> vec4<f32> {
    var c: GraphContext;
    c.uv = input.uv;
    c.uv1 = input.uv;
    c.screen_uv = input.uv;
    c.view_depth = input.depth;
    c.time = post_seconds();
    c.vertex_color = vec4<f32>(1.0);
    c.paint = vec4<f32>(0.0);
    c.geometry_normal = vec3<f32>(0.0, 0.0, 1.0);
    c.to_eye = vec3<f32>(0.0, 0.0, 1.0);
    c.view_tangent = vec3<f32>(0.0, 0.0, 1.0);
    c.clip_position = vec4<f32>(vec2<f32>(input.pixel), input.depth, 1.0);
    let graph = graph_post_process(c, input.color.rgb);
    return vec4<f32>(input.color.rgb + (graph.rgb - input.color.rgb) * graph.a, input.color.a);
}
",
    );
    Ok(out)
}

/// Whether a graph reads the scene's colour (a post-process graph almost always does).
pub fn reads_scene_color(program: &Program) -> bool {
    program
        .instructions
        .iter()
        .any(|i| matches!(i.op, Op::SceneColor { .. }))
}
