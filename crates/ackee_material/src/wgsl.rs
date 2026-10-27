//! A program as WGSL: the library, then one `let` per instruction in program order, inside a
//! function per output the pass needs.
//!
//! What it emits for a domain:
//! - surface: `graph_surface(c) -> SurfaceInputs`, `graph_opacity_mask(c) -> f32` (for the
//!   shadow and depth passes, which need the mask and nothing else) and
//!   `graph_world_offset(c) -> vec3<f32>` (held to [`MAX_WORLD_OFFSET`]), and constants that
//!   say which pins are wired (`GRAPH_HAS_NORMAL`, ...), which the renderer's adapter branches
//!   on at compile time;
//! - decal: `graph_decal(c) -> DecalInputs`;
//! - light function: `graph_light_function(c) -> vec3<f32>`;
//! - fog density: `graph_fog_density(c) -> vec4<f32>` (albedo, density);
//! - post-process: `graph_post_process(c, scene: vec3<f32>) -> vec4<f32>` (colour, opacity);
//! - UI: `graph_ui(c) -> vec4<f32>` (colour, opacity);
//! - function: `graph_function_<n>(c) -> vec4<f32>`, one per output, for the preview.
//!
//! Arithmetic is written the way `common/material.wgsl` writes the same thing (a scalar beside
//! a vector stays a scalar, a lerp is `a + (b - a) * t`), so a template converted to a graph
//! compiles to the expressions the template shader has.

use std::fmt::Write as _;

use ackee_graph::registry::MaterialDomain;

use crate::program::{Binary, Blend, Input, MAX_WORLD_OFFSET, Op, Program, Ref, SampleUv, Unary};

/// The library every generated module starts with (after the pass's prelude).
pub const LIBRARY: &str = include_str!("library.wgsl");

/// The WGSL variable each texture slot is bound to, in slot order.
pub const SLOT_VARIABLES: [&str; 10] = [
    "base_color_texture",
    "normal_texture",
    "metallic_roughness_texture",
    "occlusion_texture",
    "emissive_texture",
    "clearcoat_texture",
    "sheen_texture",
    "layer_texture",
    "height_texture",
    "detail_normal_texture",
];

/// The `MAP_*` bit each slot's `material_map` call names (common/material.wgsl): which UV set
/// and transform a template gave that map. Zero for the slots a template samples by hand.
pub const SLOT_MAP_BITS: [u32; 10] = [1, 2, 4, 8, 16, 32, 64, 128, 0, 0];

/// WGSL's name for a value `width` floats wide.
pub fn type_name(width: u8) -> &'static str {
    match width {
        1 => "f32",
        2 => "vec2<f32>",
        3 => "vec3<f32>",
        _ => "vec4<f32>",
    }
}

/// A float as a WGSL `f32` literal.
pub fn float(value: f32) -> String {
    let text = format!("{value:?}");
    if value.is_sign_negative() {
        format!("({text}f)")
    } else {
        format!("{text}f")
    }
}

fn v(r: Ref) -> String {
    format!("v{r}")
}

fn constant(value: &[f32; 4], width: u8) -> String {
    match width {
        1 => float(value[0]),
        w => {
            let parts: Vec<String> = value[..w as usize].iter().map(|x| float(*x)).collect();
            format!("{}({})", type_name(w), parts.join(", "))
        }
    }
}

const LANES: [&str; 4] = ["x", "y", "z", "w"];

fn expression(program: &Program, r: Ref) -> String {
    let instruction = &program.instructions[r as usize];
    let width = instruction.width;
    let w = |x: Ref| program.instructions[x as usize].width;
    let texture = |t: u16| SLOT_VARIABLES[program.textures[t as usize].slot as usize];
    match &instruction.op {
        Op::Const(value) => constant(value, width),
        Op::Input(input) => format!("c.{}", input.field()),
        Op::Param(i) => match width {
            1 => format!("gm_param({i}u).x"),
            _ => format!("gm_param({i}u)"),
        },
        Op::Global(i) => format!("gm_global({i}u)"),
        Op::Swizzle(x, lanes) => {
            let from = w(*x);
            let lanes = &lanes[..width as usize];
            if from == 1 {
                // A scalar repeated.
                return match width {
                    1 => v(*x),
                    _ => format!("{}({})", type_name(width), v(*x)),
                };
            }
            if lanes.iter().all(|&l| l < 4) {
                let names: String = lanes.iter().map(|&l| LANES[l as usize]).collect();
                return format!("{}.{names}", v(*x));
            }
            let parts: Vec<String> = lanes
                .iter()
                .map(|&l| match l {
                    4 => "0.0f".to_owned(),
                    5 => "1.0f".to_owned(),
                    l => format!("{}.{}", v(*x), LANES[l as usize]),
                })
                .collect();
            format!("{}({})", type_name(width), parts.join(", "))
        }
        Op::Compose(parts) => {
            let parts: Vec<String> = parts.iter().map(|p| v(*p)).collect();
            format!("{}({})", type_name(width), parts.join(", "))
        }
        Op::Unary(op, x) => {
            let x_name = v(*x);
            let scalar = w(*x) == 1;
            match op {
                Unary::Saturate => format!("saturate({x_name})"),
                Unary::OneMinus => format!("(1.0f - {x_name})"),
                Unary::Abs => format!("abs({x_name})"),
                Unary::Floor => format!("floor({x_name})"),
                Unary::Frac => format!("fract({x_name})"),
                Unary::Sqrt => format!("sqrt({x_name})"),
                Unary::Sin => format!("sin({x_name})"),
                Unary::Cos => format!("cos({x_name})"),
                Unary::Normalize if scalar => format!("sign({x_name})"),
                Unary::Normalize => format!("normalize({x_name})"),
                Unary::Length if scalar => format!("abs({x_name})"),
                Unary::Length => format!("length({x_name})"),
            }
        }
        Op::Binary(op, a, b) => {
            let (a_name, b_name) = (v(*a), v(*b));
            let scalar = w(*a) == 1 && w(*b) == 1;
            match op {
                Binary::Add => format!("({a_name} + {b_name})"),
                Binary::Sub => format!("({a_name} - {b_name})"),
                Binary::Mul => format!("({a_name} * {b_name})"),
                Binary::Div => format!("({a_name} / {b_name})"),
                Binary::Min => format!("min({a_name}, {b_name})"),
                Binary::Max => format!("max({a_name}, {b_name})"),
                Binary::Pow => format!("pow({a_name}, {b_name})"),
                Binary::Step => format!("step({a_name}, {b_name})"),
                Binary::Dot if scalar => format!("({a_name} * {b_name})"),
                Binary::Dot => format!("dot({a_name}, {b_name})"),
                Binary::Distance if scalar => format!("abs({a_name} - {b_name})"),
                Binary::Distance => format!("distance({a_name}, {b_name})"),
                Binary::Cross => format!("cross({a_name}, {b_name})"),
            }
        }
        Op::Lerp(a, b, t) => format!("({} + ({} - {}) * {})", v(*a), v(*b), v(*a), v(*t)),
        Op::Clamp(x, lo, hi) => format!("clamp({}, {}, {})", v(*x), v(*lo), v(*hi)),
        Op::SmoothStep(lo, hi, x) => format!("smoothstep({}, {}, {})", v(*lo), v(*hi), v(*x)),
        Op::Select {
            a,
            b,
            greater,
            otherwise,
        } => format!(
            "select({}, {}, {} > {})",
            v(*otherwise),
            v(*greater),
            v(*a),
            v(*b)
        ),
        Op::Sample { texture: t, uv } => {
            let slot = program.textures[*t as usize].slot as usize;
            let map = SLOT_MAP_BITS[slot];
            match uv {
                SampleUv::Mesh(0) => format!("gm_sample({}, {map}u, c.uv, c.uv1)", texture(*t)),
                SampleUv::Mesh(_) => format!("gm_sample({}, {map}u, c.uv1, c.uv1)", texture(*t)),
                SampleUv::Mapped(r) => {
                    format!("gm_sample({}, {map}u, {}, c.uv1)", texture(*t), v(*r))
                }
                SampleUv::Own(r) => format!("gm_sample_at({}, {})", texture(*t), v(*r)),
            }
        }
        Op::Triplanar {
            texture: t,
            position,
            normal,
            scale,
            sharpness,
        } => format!(
            "gm_triplanar({}, {}, {}, {}, {})",
            texture(*t),
            v(*position),
            v(*normal),
            v(*scale),
            v(*sharpness)
        ),
        Op::WorldAligned {
            texture: t,
            position,
            scale,
        } => format!(
            "gm_world_aligned({}, {}, {})",
            texture(*t),
            v(*position),
            v(*scale)
        ),
        Op::Parallax {
            texture: t,
            uv,
            scale,
        } => format!(
            "gm_parallax({}, {}, c.view_tangent, {})",
            texture(*t),
            v(*uv),
            v(*scale)
        ),
        Op::DetailNormal {
            texture: t,
            normal,
            uv,
            scale,
            strength,
        } => format!(
            "gm_detail_normal({}, {}, {}, {}, {})",
            texture(*t),
            v(*normal),
            v(*uv),
            v(*scale),
            v(*strength)
        ),
        Op::Noise {
            position,
            scale,
            octaves,
        } => format!("gm_noise({} * {}, {octaves}u)", v(*position), v(*scale)),
        Op::SceneColor { offset } => format!("gm_scene_color(c, {})", v(*offset)),
        Op::DepthFade { distance } => format!("gm_depth_fade(c, {})", v(*distance)),
        Op::Wetness => "gm_wetness(c)".to_owned(),
        Op::Irradiance => "gm_irradiance(c)".to_owned(),
        Op::Custom { index, args } => {
            let args: Vec<String> = args.iter().map(|a| v(*a)).collect();
            format!("gm_custom_{index}({})", args.join(", "))
        }
    }
}

/// The `let`s `roots` need, one a line.
fn body(program: &Program, roots: &[Ref], out: &mut String) {
    for r in program.reached_from(roots) {
        let width = program.instructions[r as usize].width;
        let _ = writeln!(
            out,
            "    let v{r}: {} = {};",
            type_name(width),
            expression(program, r)
        );
    }
}

/// An output's value at a width.
fn at_width(program: &Program, r: Ref, width: u8) -> String {
    let from = program.instructions[r as usize].width;
    if from == width {
        return v(r);
    }
    if from == 1 {
        return match width {
            1 => v(r),
            _ => format!("{}({})", type_name(width), v(r)),
        };
    }
    if from > width {
        let names: String = LANES[..width as usize].concat();
        return format!("{}.{names}", v(r));
    }
    let mut parts: Vec<String> = (0..from as usize)
        .map(|l| format!("{}.{}", v(r), LANES[l]))
        .collect();
    for lane in from..width {
        parts.push(if lane == 3 { "1.0f" } else { "0.0f" }.to_owned());
    }
    format!("{}({})", type_name(width), parts.join(", "))
}

fn output(program: &Program, name: &str) -> Ref {
    program
        .output(name)
        .unwrap_or_else(|| panic!("the program has no output `{name}`"))
}

/// The generated part of a module: everything after the library.
pub fn generate(program: &Program) -> String {
    let mut out = String::new();
    out.push_str("// ----- generated from a material graph (ackee_material) -----\n");
    for (index, function) in program.custom.iter().enumerate() {
        let params: Vec<String> = function
            .inputs
            .iter()
            .map(|(name, width)| format!("{name}: {}", type_name(*width)))
            .collect();
        let _ = writeln!(
            out,
            "fn gm_custom_{index}({}) -> {} {{\n{}\n}}\n",
            params.join(", "),
            type_name(function.output),
            function.code
        );
    }
    match program.domain {
        MaterialDomain::Surface => surface(program, &mut out),
        MaterialDomain::Decal => {
            let fields = [
                ("base_color", "BaseColor", 3),
                ("opacity", "Opacity", 1),
                ("normal", "Normal", 3),
                ("roughness", "Roughness", 1),
                ("metallic", "Metallic", 1),
                ("emissive", "Emissive", 3),
            ];
            structure(program, "graph_decal", "DecalInputs", &fields, &mut out);
        }
        MaterialDomain::LightFunction => {
            single(
                program,
                "graph_light_function(c: GraphContext)",
                &["Color"],
                3,
                &mut out,
            );
        }
        MaterialDomain::FogDensity => {
            let roots = [output(program, "Albedo"), output(program, "Density")];
            out.push_str("fn graph_fog_density(c: GraphContext) -> vec4<f32> {\n");
            body(program, &roots, &mut out);
            let _ = writeln!(
                out,
                "    return vec4<f32>({}, max({}, 0.0f));\n}}",
                at_width(program, roots[0], 3),
                at_width(program, roots[1], 1)
            );
        }
        MaterialDomain::PostProcess => {
            let color = output(program, "Color");
            let opacity = output(program, "Opacity");
            out.push_str(
                "fn graph_post_process(c: GraphContext, scene: vec3<f32>) -> vec4<f32> {\n",
            );
            body(program, &[color, opacity], &mut out);
            // An unwired Color keeps the scene's.
            let color = if program.is_wired("Color") {
                at_width(program, color, 3)
            } else {
                "scene".to_owned()
            };
            let _ = writeln!(
                out,
                "    return vec4<f32>({color}, saturate({}));\n}}",
                at_width(program, opacity, 1)
            );
        }
        MaterialDomain::Ui => {
            let color = output(program, "Color");
            let opacity = output(program, "Opacity");
            out.push_str("fn graph_ui(c: GraphContext) -> vec4<f32> {\n");
            body(program, &[color, opacity], &mut out);
            let _ = writeln!(
                out,
                "    return vec4<f32>({}, {});\n}}",
                at_width(program, color, 3),
                at_width(program, opacity, 1)
            );
        }
        MaterialDomain::Function => {
            for (index, (_, r)) in program.outputs.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "fn graph_function_{index}(c: GraphContext) -> vec4<f32> {{"
                );
                body(program, &[*r], &mut out);
                let _ = writeln!(out, "    return {};\n}}", at_width(program, *r, 4));
            }
        }
    }
    out
}

fn single(program: &Program, signature: &str, outputs: &[&str], width: u8, out: &mut String) {
    let r = output(program, outputs[0]);
    let _ = writeln!(out, "fn {signature} -> {} {{", type_name(width));
    body(program, &[r], out);
    let _ = writeln!(out, "    return {};\n}}", at_width(program, r, width));
}

fn structure(
    program: &Program,
    function: &str,
    ty: &str,
    fields: &[(&str, &str, u8)],
    out: &mut String,
) {
    let roots: Vec<Ref> = fields
        .iter()
        .map(|(_, pin, _)| output(program, pin))
        .collect();
    let _ = writeln!(out, "fn {function}(c: GraphContext) -> {ty} {{");
    body(program, &roots, out);
    let _ = writeln!(out, "    var s: {ty};");
    for ((field, _, width), r) in fields.iter().zip(&roots) {
        let _ = writeln!(out, "    s.{field} = {};", at_width(program, *r, *width));
    }
    out.push_str("    return s;\n}\n");
}

fn surface(program: &Program, out: &mut String) {
    let flag = |name: &str, on: bool, out: &mut String| {
        let _ = writeln!(out, "const {name}: bool = {on};");
    };
    flag("GRAPH_HAS_NORMAL", program.is_wired("Normal"), out);
    flag(
        "GRAPH_HAS_CLEAR_COAT",
        program.is_wired("ClearCoat") || program.is_wired("ClearCoatRoughness"),
        out,
    );
    flag("GRAPH_HAS_ANISOTROPY", program.is_wired("Anisotropy"), out);
    flag(
        "GRAPH_HAS_SUBSURFACE",
        program.is_wired("SubsurfaceColor"),
        out,
    );
    flag(
        "GRAPH_HAS_OFFSET",
        program.is_wired("WorldPositionOffset"),
        out,
    );
    flag("GRAPH_MASKED", program.settings.blend == Blend::Masked, out);
    flag(
        "GRAPH_TRANSLUCENT",
        program.settings.blend == Blend::Translucent,
        out,
    );
    flag("GRAPH_UNLIT", program.settings.unlit, out);
    let _ = writeln!(
        out,
        "const GRAPH_MAX_OFFSET: f32 = {};",
        float(MAX_WORLD_OFFSET)
    );
    let fields = [
        ("base_color", "BaseColor", 3),
        ("metallic", "Metallic", 1),
        ("roughness", "Roughness", 1),
        ("normal", "Normal", 3),
        ("occlusion", "Occlusion", 1),
        ("emissive", "Emissive", 3),
        ("opacity", "Opacity", 1),
        ("opacity_mask", "OpacityMask", 1),
        ("subsurface_color", "SubsurfaceColor", 3),
        ("clear_coat", "ClearCoat", 1),
        ("clear_coat_roughness", "ClearCoatRoughness", 1),
        ("anisotropy", "Anisotropy", 1),
    ];
    // The offset is the vertex stage's, and is left out of the fragment stage's function.
    structure(program, "graph_surface", "SurfaceInputs", &fields, out);
    let mask = output(program, "OpacityMask");
    let _ = writeln!(out, "fn graph_opacity_mask(c: GraphContext) -> f32 {{");
    body(program, &[mask], out);
    let _ = writeln!(out, "    return {};\n}}", at_width(program, mask, 1));
    let offset = output(program, "WorldPositionOffset");
    let _ = writeln!(
        out,
        "fn graph_world_offset(c: GraphContext) -> vec3<f32> {{"
    );
    body(program, &[offset], out);
    let _ = writeln!(
        out,
        "    return gm_bound_offset({}, GRAPH_MAX_OFFSET);\n}}",
        at_width(program, offset, 3)
    );
}

/// The inputs a function of the generated module reads, for a pass deciding what it must fill.
pub fn inputs_used(program: &Program, roots: &[Ref]) -> Vec<Input> {
    let mut used: Vec<Input> = program
        .reached_from(roots)
        .into_iter()
        .filter_map(|r| match program.instructions[r as usize].op {
            Op::Input(input) => Some(input),
            Op::Parallax { .. } => Some(Input::ViewTangent),
            _ => None,
        })
        .collect();
    used.sort();
    used.dedup();
    used
}

/// Whether anything an output reaches samples with derivatives (and so must run in a fragment
/// stage).
pub fn needs_derivatives(program: &Program, roots: &[Ref]) -> bool {
    program.reached_from(roots).into_iter().any(|r| {
        let op = &program.instructions[r as usize].op;
        matches!(
            op,
            Op::Sample { .. }
                | Op::Triplanar { .. }
                | Op::WorldAligned { .. }
                | Op::Parallax { .. }
                | Op::DetailNormal { .. }
        )
    })
}
