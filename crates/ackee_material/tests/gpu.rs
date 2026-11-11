//! Every material node, on the GPU and on the CPU (74b and 74e): each node's generated WGSL
//! run at 48 sample points in a fragment shader against the CPU evaluator at the same points,
//! on both tiers.
//!
//! The tolerance is stated per node class and is relative above one (`tolerance × (1 +
//! |cpu|)`):
//! - arithmetic, inputs, parameters and noise: 2e-4, which is the GPU's own rounding of its
//!   transcendental functions and fused multiply-adds;
//! - anything that samples a texture: 8e-3, which is what the filtering hardware's 8-bit
//!   bilinear weights, and its own sRGB decode ahead of the filter, leave between two answers
//!   over 8-bit texels (measured worst: 6.4e-3, on an sRGB texture);
//! - a normal unpacked from a texture: 1.6e-2, the texture's, doubled by the unpacking from 0..1
//!   to -1..1.
//!
//! Skips (passes with a message) without a GPU adapter, unless `ACKEE_REQUIRE_GPU=1`.

mod support;

use ackee_graph::{GraphAsset, PropertyLiteral};
use ackee_material::template::{GraphBuilder, number, text, vector};
use ackee_material::{Bindings, Tier};
use support::*;

const ARITHMETIC: f32 = 2e-4;
const TEXTURED: f32 = 8e-3;
const UNPACKED: f32 = 1.6e-2;

/// Where a test node's input comes from: a node of the context, or a value set on the pin.
#[derive(Clone)]
enum Src {
    Node(&'static str, &'static str),
    Value(PropertyLiteral),
}

use Src::{Node as N, Value as V};

/// A function graph: `key` with its inputs wired as `pins` say, its output `out` the
/// function's.
fn unit(
    key: &str,
    pins: &[(&str, Src)],
    settings: &[(&str, PropertyLiteral)],
    out: &str,
) -> GraphAsset {
    let mut g = GraphBuilder::new();
    let mut values = Vec::new();
    for (pin, src) in pins {
        if let V(v) = src {
            values.push((*pin, v.clone()));
        }
    }
    let node = g.node(key, &values, settings);
    for (pin, src) in pins {
        if let N(source, output) = src {
            let from = g.node(source, &[], &[]);
            g.wire(from, output, node, pin);
        }
    }
    let output = g.node("FunctionOutput", &[], &[("name", text("Out"))]);
    g.wire(node, out, output, "In");
    g.asset()
}

struct Case {
    name: &'static str,
    graph: GraphAsset,
    tolerance: f32,
    bindings: fn(&mut Bindings),
}

fn nothing(_: &mut Bindings) {}

fn cases() -> Vec<Case> {
    let wp = || N("WorldPosition", "Out");
    let uv = || N("TexCoord", "UV");
    let vc = || N("VertexColor", "RGBA");
    let vn = || N("VertexNormal", "Out");
    let tm = || N("Time", "Seconds");
    let mut out = Vec::new();
    let mut add = |name: &'static str, graph: GraphAsset, tolerance: f32| {
        out.push(Case {
            name,
            graph,
            tolerance,
            bindings: nothing,
        });
    };
    for (name, out_pin) in [
        ("TexCoord", "UV"),
        ("WorldPosition", "Out"),
        ("VertexNormal", "Out"),
        ("ViewDirection", "Out"),
        ("CameraPosition", "Out"),
        ("VertexColor", "RGBA"),
        ("PaintWeights", "Weights"),
        ("Time", "Seconds"),
        ("ScreenPosition", "UV"),
        ("PixelDepth", "Out"),
    ] {
        add(name, unit(name, &[], &[], out_pin), ARITHMETIC);
    }
    add(
        "TexCoord channel 1",
        unit("TexCoord", &[], &[("channel", number(1.0))], "UV"),
        ARITHMETIC,
    );
    for name in [
        "Saturate",
        "OneMinus",
        "Abs",
        "Floor",
        "Frac",
        "Sin",
        "Cos",
        "Normalize",
        "Length",
    ] {
        add(name, unit(name, &[("X", wp())], &[], "Out"), ARITHMETIC);
    }
    add("Sqrt", unit("Sqrt", &[("X", vc())], &[], "Out"), ARITHMETIC);
    for name in ["Add", "Subtract", "Multiply", "Divide", "Min", "Max"] {
        add(
            name,
            unit(name, &[("A", wp()), ("B", vc())], &[], "Out"),
            ARITHMETIC,
        );
    }
    add(
        "Multiply by a scalar",
        unit("Multiply", &[("A", wp()), ("B", tm())], &[], "Out"),
        ARITHMETIC,
    );
    add(
        "Power",
        unit("Power", &[("Base", vc()), ("Exponent", uv())], &[], "Out"),
        ARITHMETIC,
    );
    add(
        "Lerp",
        unit(
            "Lerp",
            &[("A", wp()), ("B", vc()), ("Alpha", uv())],
            &[],
            "Out",
        ),
        ARITHMETIC,
    );
    add(
        "Clamp",
        unit(
            "Clamp",
            &[("X", wp()), ("Min", V(number(-1.0))), ("Max", vc())],
            &[],
            "Out",
        ),
        ARITHMETIC,
    );
    add(
        "SmoothStep",
        unit(
            "SmoothStep",
            &[
                ("Min", V(number(0.2))),
                ("Max", V(number(0.8))),
                ("X", uv()),
            ],
            &[],
            "Out",
        ),
        ARITHMETIC,
    );
    add(
        "Step",
        unit("Step", &[("Edge", V(number(0.5))), ("X", uv())], &[], "Out"),
        ARITHMETIC,
    );
    add(
        "If",
        unit(
            "If",
            &[
                ("A", tm()),
                ("B", V(number(1.55))),
                ("AGreater", wp()),
                ("Otherwise", vc()),
            ],
            &[],
            "Out",
        ),
        ARITHMETIC,
    );
    for name in ["Dot", "Distance", "Cross"] {
        add(
            name,
            unit(name, &[("A", wp()), ("B", vn())], &[], "Out"),
            ARITHMETIC,
        );
    }
    add(
        "Combine",
        unit(
            "Combine",
            &[
                ("R", tm()),
                ("G", V(number(0.25))),
                ("B", V(number(-2.0))),
                ("A", V(number(3.0))),
            ],
            &[],
            "RGBA",
        ),
        ARITHMETIC,
    );
    add(
        "Split",
        unit("Split", &[("In", vc())], &[], "B"),
        ARITHMETIC,
    );
    add(
        "Scalar",
        unit("Scalar", &[], &[("value", number(0.375))], "Out"),
        ARITHMETIC,
    );
    add(
        "Vector",
        unit(
            "Vector",
            &[],
            &[("value", vector(&[0.1, -0.2, 0.3, 0.4]))],
            "RGBA",
        ),
        ARITHMETIC,
    );
    add(
        "ScalarParameter",
        unit(
            "ScalarParameter",
            &[],
            &[("name", text("Amount")), ("default", number(0.7))],
            "Out",
        ),
        ARITHMETIC,
    );
    add(
        "VectorParameter",
        unit(
            "VectorParameter",
            &[],
            &[
                ("name", text("Tint")),
                ("default", vector(&[0.9, 0.5, 0.25, 1.0])),
            ],
            "RGB",
        ),
        ARITHMETIC,
    );
    add(
        "StaticSwitch",
        unit(
            "StaticSwitch",
            &[("True", wp()), ("False", vc())],
            &[
                ("name", text("Use")),
                ("default", PropertyLiteral::Bool(true)),
            ],
            "Out",
        ),
        ARITHMETIC,
    );
    add(
        "Noise",
        unit(
            "Noise",
            &[("Position", wp()), ("Scale", V(number(1.7)))],
            &[],
            "Out",
        ),
        ARITHMETIC,
    );
    add(
        "Noise, three octaves",
        unit(
            "Noise",
            &[("Position", wp()), ("Scale", V(number(0.9)))],
            &[("octaves", number(3.0))],
            "Out",
        ),
        ARITHMETIC,
    );
    add("Panner", unit("Panner", &[], &[], "UV"), ARITHMETIC);
    add(
        "Fresnel",
        unit("Fresnel", &[("Exponent", V(number(3.0)))], &[], "Out"),
        ARITHMETIC,
    );
    add(
        "Preview",
        unit("Preview", &[("In", wp())], &[], "Out"),
        ARITHMETIC,
    );
    let tex = |name: &str| {
        vec![
            ("texture", text(name)),
            ("srgb", PropertyLiteral::Bool(false)),
        ]
    };
    add(
        "TextureSample",
        unit("TextureSample", &[], &tex("albedo"), "RGBA"),
        TEXTURED,
    );
    add(
        "TextureSample, sRGB, UV set 1",
        unit(
            "TextureSample",
            &[],
            &[
                ("texture", text("albedo")),
                ("srgb", PropertyLiteral::Bool(true)),
                ("channel", number(1.0)),
            ],
            "RGB",
        ),
        TEXTURED,
    );
    add(
        "TextureSample at a panned UV",
        unit(
            "TextureSample",
            &[("UV", N("Panner", "UV"))],
            &tex("albedo"),
            "RGBA",
        ),
        TEXTURED,
    );
    add(
        "TriplanarSample",
        unit(
            "TriplanarSample",
            &[("Scale", V(number(0.4)))],
            &tex("rock"),
            "RGBA",
        ),
        TEXTURED,
    );
    add(
        "WorldAlignedSample",
        unit(
            "WorldAlignedSample",
            &[("Scale", V(number(0.3)))],
            &tex("moss"),
            "RGBA",
        ),
        TEXTURED,
    );
    add(
        "NormalMap",
        unit(
            "NormalMap",
            &[
                ("Sample", N("VertexColor", "RGBA")),
                ("Strength", V(number(0.8))),
            ],
            &[],
            "Normal",
        ),
        ARITHMETIC,
    );
    add(
        "ParallaxUV",
        unit(
            "ParallaxUV",
            &[("Scale", V(number(0.04)))],
            &tex("height"),
            "UV",
        ),
        TEXTURED,
    );
    add(
        "DetailNormal",
        unit(
            "DetailNormal",
            &[("Strength", V(number(0.6))), ("Scale", V(number(3.0)))],
            &tex("detail_normal"),
            "Normal",
        ),
        UNPACKED,
    );
    out.push(Case {
        name: "GlobalParameter",
        graph: unit("GlobalParameter", &[], &[("name", text("wetness"))], "RGBA"),
        tolerance: ARITHMETIC,
        bindings: |b| b.globals = vec![[0.25, 0.5, 0.75, 1.5]],
    });
    out.push(Case {
        name: "SceneColor",
        graph: unit("SceneColor", &[], &[], "RGB"),
        tolerance: ARITHMETIC,
        bindings: |b| b.scene_color = [0.2, 0.4, 0.6],
    });
    out.push(Case {
        name: "DepthFade",
        graph: unit("DepthFade", &[("FadeDistance", V(number(2.0)))], &[], "Out"),
        tolerance: ARITHMETIC,
        bindings: |b| b.depth_behind = 0.75,
    });
    out.push(Case {
        name: "DynamicIrradiance",
        graph: unit("DynamicIrradiance", &[], &[], "RGB"),
        tolerance: ARITHMETIC,
        bindings: |b| b.irradiance = [0.3, 0.2, 0.1],
    });
    out.push(Case {
        name: "Wetness",
        graph: unit("Wetness", &[], &[], "Out"),
        tolerance: ARITHMETIC,
        bindings: |b| b.wetness = 0.4,
    });
    out
}

/// Every node the table has is covered by a case here or by the function, layer and custom
/// tests below.
#[test]
fn every_node_has_a_case() {
    let cases = cases();
    let covered: std::collections::BTreeSet<String> = cases
        .iter()
        .flat_map(|c| c.graph.event_graphs[0].nodes.iter().map(|n| n.key.clone()))
        .collect();
    let elsewhere = [
        "material.Surface",
        "material.Decal",
        "material.LightFunction",
        "material.FogDensity",
        "material.PostProcess",
        "material.Ui",
        "material.FunctionInput",
        "material.Function",
        "material.LayerBlend",
        "material.Custom",
    ];
    for node in ackee_graph::material_nodes() {
        assert!(
            covered.contains(node.key) || elsewhere.contains(&node.key),
            "{} has no GPU case",
            node.key
        );
    }
}

fn check(
    gpu: &Gpu,
    name: &str,
    compiled: &ackee_material::CompiledMaterial,
    tolerance: f32,
    tweak: fn(&mut Bindings),
    field: Field,
) -> f32 {
    let (mut bindings, textures) = textured(&compiled.program);
    tweak(&mut bindings);
    let generated = ackee_material::wgsl::generate(&compiled.program);
    let on_gpu = gpu.run(&compiled.program, &generated, &bindings, &textures, field);
    let on_cpu = cpu(&compiled.program, &bindings, field);
    compare(&on_gpu, &on_cpu, tolerance)
        .unwrap_or_else(|e| panic!("{name} on {:?}: {e}", compiled.program.tier))
}

#[test]
fn every_node_on_the_gpu_matches_the_cpu_on_both_tiers() {
    let _guard = gpu_lock();
    let Some(gpu) = Gpu::new() else {
        return;
    };
    let mut report = Vec::new();
    for tier in [Tier::Full, Tier::Downlevel] {
        for case in cases() {
            let switches = Default::default();
            let compiled = ackee_material::compile_material(
                &case.graph,
                ackee_material::CompileOptions {
                    tier,
                    switches: &switches,
                    loader: &|p| Err(format!("no `{p}`")),
                },
            );
            let compiled = match compiled {
                Ok(compiled) => compiled,
                Err(e) if tier == Tier::Downlevel => {
                    // The Full tier's nodes are refused here with their reason; that is
                    // tested below. Everything else builds on both tiers.
                    assert!(
                        e.message.contains("Downlevel tier cannot build"),
                        "{}: {e}",
                        case.name
                    );
                    continue;
                }
                Err(e) => panic!("{}: {e}", case.name),
            };
            let worst = check(&gpu, case.name, &compiled, case.tolerance, case.bindings, 0);
            report.push(format!("{:?} {}: {worst:e}", tier, case.name));
        }
    }
    println!("{}", report.join("\n"));
}

#[test]
fn the_downlevel_tier_refuses_the_full_tiers_nodes_with_a_reason() {
    for (key, pin) in [
        ("SceneColor", "RGB"),
        ("DepthFade", "Out"),
        ("DynamicIrradiance", "RGB"),
    ] {
        let graph = unit(key, &[], &[], pin);
        let switches = Default::default();
        let options = |tier| ackee_material::CompileOptions {
            tier,
            switches: &switches,
            loader: &|p| Err(format!("no `{p}`")),
        };
        assert!(ackee_material::compile(&graph, options(Tier::Full)).is_ok());
        let error = ackee_material::compile(&graph, options(Tier::Downlevel)).unwrap_err();
        assert!(
            error.message.contains("Downlevel tier cannot build"),
            "{error}"
        );
        let why = ackee_graph::material_node(&format!("material.{key}"))
            .and_then(|n| n.full_only)
            .unwrap();
        assert!(error.message.contains(why), "the reason is given: {error}");
    }
}

#[test]
fn the_downlevel_tier_holds_a_graph_to_its_texture_budget() {
    // Eight textures: within the Full tier's ten slots, one past the Downlevel tier's seven.
    let mut g = GraphBuilder::new();
    let out = g.node("FunctionOutput", &[], &[("name", text("Out"))]);
    let mut sum = None;
    for i in 0..8 {
        let sample = g.node("TextureSample", &[], &[("texture", text(&format!("t{i}")))]);
        sum = Some(match sum {
            None => sample,
            Some(previous) => {
                let add = g.node("Add", &[], &[]);
                g.wire(previous, if i == 1 { "RGBA" } else { "Out" }, add, "A");
                g.wire(sample, "RGBA", add, "B");
                add
            }
        });
    }
    g.wire(sum.unwrap(), "Out", out, "In");
    let graph = g.asset();
    let switches = Default::default();
    let options = |tier| ackee_material::CompileOptions {
        tier,
        switches: &switches,
        loader: &|p| Err(format!("no `{p}`")),
    };
    let full = ackee_material::compile(&graph, options(Tier::Full)).unwrap();
    assert_eq!(full.textures.len(), 8);
    let error = ackee_material::compile(&graph, options(Tier::Downlevel)).unwrap_err();
    assert!(error.message.contains("7 of its 16"), "{error}");
    // And the same graph with seven builds on both, each texture in its own slot.
    let _guard = gpu_lock();
    let Some(gpu) = Gpu::new() else {
        return;
    };
    let mut g = GraphBuilder::new();
    let out = g.node("FunctionOutput", &[], &[("name", text("Out"))]);
    let mut sum = None;
    for i in 0..7 {
        let sample = g.node("TextureSample", &[], &[("texture", text(&format!("t{i}")))]);
        let scaled = g.node("Multiply", &[("B", number(0.1 * (i + 1) as f32))], &[]);
        g.wire(sample, "RGBA", scaled, "A");
        sum = Some(match sum {
            None => scaled,
            Some(previous) => {
                let add = g.node("Add", &[], &[]);
                g.wire(previous, "Out", add, "A");
                g.wire(scaled, "Out", add, "B");
                add
            }
        });
    }
    g.wire(sum.unwrap(), "Out", out, "In");
    let graph = g.asset();
    for tier in [Tier::Full, Tier::Downlevel] {
        let compiled = compile_for(&graph, tier);
        assert_eq!(compiled.program.textures.len(), 7);
        check(&gpu, "seven textures", &compiled, TEXTURED, nothing, 0);
    }
}

/// A function graph: `Tint` × `Amount`, with Amount 0.5 unless wired.
fn tint_function() -> GraphAsset {
    let mut g = GraphBuilder::new();
    let tint = g.node(
        "FunctionInput",
        &[("Preview", vector(&[1.0, 1.0, 1.0]))],
        &[("name", text("Tint"))],
    );
    let amount = g.node(
        "FunctionInput",
        &[("Preview", number(0.5))],
        &[("name", text("Amount"))],
    );
    let product = g.node("Multiply", &[], &[]);
    g.wire(tint, "Out", product, "A");
    g.wire(amount, "Out", product, "B");
    let out = g.node("FunctionOutput", &[], &[("name", text("Result"))]);
    g.wire(product, "Out", out, "In");
    g.asset()
}

/// A layer: a colour, a roughness and a normal tilted by position.
fn layer(colour: [f32; 3], roughness: f32) -> GraphAsset {
    let mut g = GraphBuilder::new();
    let c = g.node(
        "Vector",
        &[],
        &[("value", vector(&[colour[0], colour[1], colour[2], 1.0]))],
    );
    let base = g.node("FunctionOutput", &[], &[("name", text("BaseColor"))]);
    g.wire(c, "RGB", base, "In");
    let r = g.node("Scalar", &[], &[("value", number(roughness))]);
    let rough = g.node("FunctionOutput", &[], &[("name", text("Roughness"))]);
    g.wire(r, "Out", rough, "In");
    let n = g.node("NormalMap", &[], &[]);
    let vc = g.node("VertexColor", &[], &[]);
    g.wire(vc, "RGBA", n, "Sample");
    let normal = g.node("FunctionOutput", &[], &[("name", text("Normal"))]);
    g.wire(n, "Normal", normal, "In");
    g.asset()
}

fn library(path: &str) -> Result<GraphAsset, String> {
    match path {
        "functions/tint.matgraph.ron" => Ok(tint_function()),
        "layers/rust.matgraph.ron" => Ok(layer([0.45, 0.2, 0.08], 0.8)),
        "layers/moss.matgraph.ron" => Ok(layer([0.2, 0.4, 0.1], 0.95)),
        "layers/paint.matgraph.ron" => Ok(layer([0.7, 0.7, 0.72], 0.35)),
        other => Err(format!("no `{other}`")),
    }
}

#[test]
fn functions_layers_and_custom_nodes_match_on_both_tiers() {
    let _guard = gpu_lock();
    let gpu = Gpu::new();
    // A function, wired and unwired.
    let mut g = GraphBuilder::new();
    let f = g.node(
        "Function",
        &[],
        &[
            ("graph", text("functions/tint.matgraph.ron")),
            (
                "inputs",
                PropertyLiteral::List(vec![text("Tint"), text("Amount")]),
            ),
            ("outputs", PropertyLiteral::List(vec![text("Result")])),
        ],
    );
    let wp = g.node("WorldPosition", &[], &[]);
    g.wire(wp, "Out", f, "Tint");
    let out = g.node("FunctionOutput", &[], &[("name", text("Out"))]);
    g.wire(f, "Result", out, "In");
    let function = g.asset();
    // Three layers blended by the paint weights.
    let mut g = GraphBuilder::new();
    let blend = g.node(
        "LayerBlend",
        &[],
        &[(
            "layers",
            PropertyLiteral::List(vec![
                text("layers/paint.matgraph.ron"),
                text("layers/rust.matgraph.ron"),
                text("layers/moss.matgraph.ron"),
            ]),
        )],
    );
    let paint = g.node("PaintWeights", &[], &[]);
    g.wire(paint, "R", blend, "Mask1");
    g.wire(paint, "G", blend, "Mask2");
    let out = g.node("FunctionOutput", &[], &[("name", text("Out"))]);
    g.wire(blend, "BaseColor", out, "In");
    let layers = g.asset();
    let mut g = GraphBuilder::new();
    let blend = g.node(
        "LayerBlend",
        &[],
        &[(
            "layers",
            PropertyLiteral::List(vec![
                text("layers/paint.matgraph.ron"),
                text("layers/rust.matgraph.ron"),
            ]),
        )],
    );
    let paint = g.node("PaintWeights", &[], &[]);
    g.wire(paint, "B", blend, "Mask1");
    let out = g.node("FunctionOutput", &[], &[("name", text("Out"))]);
    g.wire(blend, "Normal", out, "In");
    let layer_normals = g.asset();
    // A custom node with locals, a branch and a loop.
    let mut g = GraphBuilder::new();
    let custom = g.node(
        "Custom",
        &[],
        &[
            ("inputs", text("p:vec3, t:f32")),
            ("output", text("vec4")),
            (
                "code",
                text(
                    "var acc = vec3<f32>(0.0);
    for (var i = 0; i < 3; i++) {
        acc += sin(p * f32(i + 1) + t);
    }
    if t > 1.4 {
        acc = acc * 0.5;
    }
    let k = clamp(dot(acc, acc), 0.0, 4.0);
    return vec4<f32>(acc, k);",
                ),
            ),
        ],
    );
    let wp = g.node("WorldPosition", &[], &[]);
    let tm = g.node("Time", &[], &[]);
    g.wire(wp, "Out", custom, "p");
    g.wire(tm, "Seconds", custom, "t");
    let out = g.node("FunctionOutput", &[], &[("name", text("Out"))]);
    g.wire(custom, "Out", out, "In");
    let custom = g.asset();
    for tier in [Tier::Full, Tier::Downlevel] {
        for (name, graph) in [
            ("function", &function),
            ("layer blend", &layers),
            ("layer normals", &layer_normals),
            ("custom", &custom),
        ] {
            let compiled = compile_with(graph, tier, &library);
            // The CPU answers, whatever the GPU: the custom node runs through naga's IR.
            let (bindings, _) = textured(&compiled.program);
            let answers = cpu(&compiled.program, &bindings, 0);
            assert!(answers.iter().flatten().all(|x| x.is_finite()), "{name}");
            if let Some(gpu) = &gpu {
                check(gpu, name, &compiled, ARITHMETIC, nothing, 0);
            }
        }
    }
}

#[test]
fn a_custom_node_sees_its_inputs_and_nothing_else() {
    let custom = |code: &str| ackee_material::program::CustomFunction {
        code: code.to_owned(),
        inputs: vec![("x".to_owned(), 1)],
        output: 1,
    };
    assert!(ackee_material::custom::validate(&custom("return x * 2.0;")).is_ok());
    // A binding smuggled after the body is a second declaration, and refused.
    let smuggled = custom(
        "return x;\n}\n@group(1) @binding(0) var<uniform> stolen: vec4<f32>;\nfn other() -> f32 {\nreturn stolen.x;",
    );
    let error = ackee_material::custom::validate(&smuggled).unwrap_err();
    assert!(error.contains("reads no bindings"), "{error}");
    // Not WGSL at all.
    assert!(ackee_material::custom::validate(&custom("return x +;")).is_err());
    // And an engine global it cannot see.
    assert!(ackee_material::custom::validate(&custom("return frame.time;")).is_err());
}
