//! Compiling material graphs (Phase 74): instances through their parents, static switches,
//! functions, domains, and the per-entity parameter block.

use std::collections::BTreeMap;

use ackee_graph::{GraphAsset, PropertyLiteral};
use ackee_material::template::{GraphBuilder, number, text, vector};
use ackee_material::{CompileOptions, EntityParameters, ParameterBlock, Tier};
use ackee_scene::format::{GraphParameter, MaterialDesc};

fn compile(asset: &GraphAsset, switches: &BTreeMap<String, bool>) -> ackee_material::Program {
    ackee_material::compile(
        asset,
        CompileOptions {
            tier: Tier::Full,
            switches,
            loader: &|p| Err(format!("no `{p}`")),
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

/// A surface: a tint parameter, a roughness parameter, and a static switch between two colours.
fn graph() -> GraphAsset {
    let mut g = GraphBuilder::new();
    let out = g.node("Surface", &[], &[]);
    let tint = g.node(
        "VectorParameter",
        &[],
        &[
            ("name", text("Tint")),
            ("default", vector(&[1.0, 0.0, 0.0, 1.0])),
        ],
    );
    let rough = g.node(
        "ScalarParameter",
        &[],
        &[("name", text("Rough")), ("default", number(0.3))],
    );
    let switch = g.node(
        "StaticSwitch",
        &[],
        &[
            ("name", text("Painted")),
            ("default", PropertyLiteral::Bool(true)),
        ],
    );
    let grey = g.node("Vector", &[], &[("value", vector(&[0.5, 0.5, 0.5, 1.0]))]);
    g.wire(tint, "RGB", switch, "True");
    g.wire(grey, "RGB", switch, "False");
    g.wire(switch, "Out", out, "BaseColor");
    g.wire(rough, "Out", out, "Roughness");
    g.asset()
}

#[test]
fn an_instance_chain_resolves_in_order() {
    let files: BTreeMap<&str, MaterialDesc> = BTreeMap::from([
        (
            "base.material.ron",
            MaterialDesc {
                parent: Some("m.matgraph.ron".into()),
                parameters: BTreeMap::from([
                    ("Tint".into(), GraphParameter::Vector([0.0, 1.0, 0.0, 1.0])),
                    ("Rough".into(), GraphParameter::Scalar(0.9)),
                ]),
                ..Default::default()
            },
        ),
        (
            "middle.material.ron",
            MaterialDesc {
                parent: Some("base.material.ron".into()),
                parameters: BTreeMap::from([("Rough".into(), GraphParameter::Scalar(0.6))]),
                ..Default::default()
            },
        ),
    ]);
    let instance = MaterialDesc {
        parent: Some("middle.material.ron".into()),
        parameters: BTreeMap::from([("Painted".into(), GraphParameter::Switch(false))]),
        ..Default::default()
    };
    let load = |path: &str| {
        files
            .get(path)
            .cloned()
            .ok_or_else(|| format!("no `{path}`"))
    };
    let resolved = ackee_material::resolve_instance(&instance, &load)
        .unwrap()
        .expect("an instance");
    assert_eq!(resolved.graph, "m.matgraph.ron");
    assert_eq!(resolved.chain, ["middle.material.ron", "base.material.ron"]);
    // The nearest file that sets a parameter wins.
    assert_eq!(resolved.parameters["Rough"], GraphParameter::Scalar(0.6));
    assert_eq!(
        resolved.parameters["Tint"],
        GraphParameter::Vector([0.0, 1.0, 0.0, 1.0])
    );
    // The switch picks its branch at compile: the tint is not in the program at all.
    let program = compile(&graph(), &resolved.switches());
    assert!(program.parameter("Tint").is_none());
    let block = ParameterBlock::new(&program, &resolved.parameters);
    let rough = program.parameter("Rough").unwrap();
    assert_eq!(block.values[rough][0], 0.6);
    // The instance names a parameter the switched graph no longer reads: a warning, not an error.
    assert!(
        block.warnings.iter().any(|w| w.contains("Tint")),
        "{:?}",
        block.warnings
    );
    // With the switch on, the tint is the instance's.
    let program = compile(&graph(), &BTreeMap::new());
    let block = ParameterBlock::new(&program, &resolved.parameters);
    assert_eq!(
        block.values[program.parameter("Tint").unwrap()],
        [0.0, 1.0, 0.0, 1.0]
    );

    // A template material is not an instance, and a loop of parents is refused.
    assert!(
        ackee_material::resolve_instance(&MaterialDesc::default(), &load)
            .unwrap()
            .is_none()
    );
    let looped = |path: &str| -> Result<MaterialDesc, String> {
        Ok(MaterialDesc {
            parent: Some(
                if path == "a.material.ron" {
                    "b.material.ron"
                } else {
                    "a.material.ron"
                }
                .into(),
            ),
            ..Default::default()
        })
    };
    let start = MaterialDesc {
        parent: Some("a.material.ron".into()),
        ..Default::default()
    };
    assert!(ackee_material::resolve_instance(&start, &looped).is_err());
}

#[test]
fn per_entity_parameters_go_over_the_instance_and_survive_the_wire() {
    let program = compile(&graph(), &BTreeMap::new());
    let base = ParameterBlock::new(&program, &BTreeMap::new());
    let mut entity = EntityParameters::default();
    entity.set("Rough", [0.25, 0.0, 0.0, 0.0]);
    entity.set("Tint", [0.1, 0.2, 0.3, 1.0]);
    entity.set("Missing", [9.0; 4]);
    let block = entity.apply(&program, &base);
    assert_eq!(block.values[program.parameter("Rough").unwrap()][0], 0.25);
    assert_eq!(
        block.values[program.parameter("Tint").unwrap()],
        [0.1, 0.2, 0.3, 1.0]
    );
    // What replication sends and a replay records comes back the same.
    let bytes = entity.to_bytes();
    assert_eq!(EntityParameters::from_bytes(&bytes), Some(entity.clone()));
    assert_eq!(
        EntityParameters::from_bytes(&bytes[..bytes.len() - 1]),
        None
    );
    // And through serde, as a saved game holds it.
    let ron = ron::to_string(&entity).unwrap();
    assert_eq!(ron::from_str::<EntityParameters>(&ron).unwrap(), entity);
}

#[test]
fn functions_nest_and_may_not_place_themselves() {
    let mut f = GraphBuilder::new();
    let input = f.node(
        "FunctionInput",
        &[("Preview", number(2.0))],
        &[("name", text("X"))],
    );
    let doubled = f.node("Multiply", &[("B", number(2.0))], &[]);
    f.wire(input, "Out", doubled, "A");
    let out = f.node("FunctionOutput", &[], &[("name", text("Y"))]);
    f.wire(doubled, "Out", out, "In");
    let double = f.asset();
    // A function that places itself.
    let mut r = GraphBuilder::new();
    let call = r.node(
        "Function",
        &[],
        &[("graph", text("self.matgraph.ron")), ("outputs", text("Y"))],
    );
    let out = r.node("FunctionOutput", &[], &[("name", text("Y"))]);
    r.wire(call, "Y", out, "In");
    let recursive = r.asset();
    let loader = |path: &str| match path {
        "double.matgraph.ron" => Ok(double.clone()),
        "self.matgraph.ron" => Ok(recursive.clone()),
        other => Err(format!("no `{other}`")),
    };
    let mut g = GraphBuilder::new();
    let a = g.node(
        "Function",
        &[],
        &[
            ("graph", text("double.matgraph.ron")),
            ("inputs", text("X")),
            ("outputs", text("Y")),
        ],
    );
    let b = g.node(
        "Function",
        &[],
        &[
            ("graph", text("double.matgraph.ron")),
            ("inputs", text("X")),
            ("outputs", text("Y")),
        ],
    );
    g.wire(a, "Y", b, "X");
    let out = g.node("FunctionOutput", &[], &[("name", text("Out"))]);
    g.wire(b, "Y", out, "In");
    let switches = BTreeMap::new();
    let options = CompileOptions {
        tier: Tier::Full,
        switches: &switches,
        loader: &loader,
    };
    let program = ackee_material::compile(&g.asset(), options).unwrap();
    // Two doublings of the function input's preview value 2.
    let value =
        ackee_material::eval::output(&program, "Out", &Default::default(), &Default::default())
            .unwrap();
    assert_eq!(value.v[0], 8.0);
    let error = ackee_material::compile(&recursive, options).unwrap_err();
    assert!(error.message.contains("places itself"), "{error}");
}

#[test]
fn a_node_is_refused_where_its_domain_has_no_use_for_it() {
    let mut g = GraphBuilder::new();
    let out = g.node("PostProcess", &[], &[]);
    let normal = g.node("VertexNormal", &[], &[]);
    g.wire(normal, "Out", out, "Color");
    let error = ackee_material::compile(
        &g.asset(),
        CompileOptions {
            tier: Tier::Full,
            switches: &BTreeMap::new(),
            loader: &|p| Err(format!("no `{p}`")),
        },
    )
    .unwrap_err();
    assert!(
        error.message.contains("no meaning in a post-process graph"),
        "{error}"
    );
}

#[test]
fn every_domain_compiles_validates_and_evaluates() {
    let domains = [
        ("Decal", "BaseColor"),
        ("LightFunction", "Color"),
        ("FogDensity", "Density"),
        ("PostProcess", "Color"),
        ("Ui", "Color"),
    ];
    for (key, pin) in domains {
        let mut g = GraphBuilder::new();
        let out = g.node(key, &[], &[]);
        let noise = g.node("Noise", &[("Position", vector(&[0.3, 1.7, 2.2]))], &[]);
        g.wire(noise, "Out", out, pin);
        let switches = BTreeMap::new();
        for tier in [Tier::Full, Tier::Downlevel] {
            let compiled = ackee_material::compile_material(
                &g.asset(),
                CompileOptions {
                    tier,
                    switches: &switches,
                    loader: &|p| Err(format!("no `{p}`")),
                },
            )
            .unwrap_or_else(|e| panic!("{key} on {tier:?}: {e}"));
            assert!(compiled.instructions > 0, "{key}");
            let value = ackee_material::eval::output(
                &compiled.program,
                pin,
                &Default::default(),
                &Default::default(),
            )
            .unwrap();
            let expected = ackee_material::eval::noise([0.3, 1.7, 2.2], 1);
            assert_eq!(value.v[0], expected, "{key}");
        }
    }
    // A post-process graph is a 63c effect's source; one that samples a texture is refused.
    let mut g = GraphBuilder::new();
    let out = g.node("PostProcess", &[], &[]);
    let scene = g.node("SceneColor", &[], &[]);
    let invert = g.node("OneMinus", &[], &[]);
    g.wire(scene, "RGB", invert, "X");
    g.wire(invert, "Out", out, "Color");
    let program = compile(&g.asset(), &BTreeMap::new());
    let source = ackee_material::domains::post_effect_source(&program, &[]).unwrap();
    assert!(source.contains("fn effect(input: PostInput)"));
    let sample = g.node("TextureSample", &[], &[("texture", text("t"))]);
    g.wire(sample, "R", out, "Opacity");
    let program = compile(&g.asset(), &BTreeMap::new());
    assert!(ackee_material::domains::post_effect_source(&program, &[]).is_err());
}
