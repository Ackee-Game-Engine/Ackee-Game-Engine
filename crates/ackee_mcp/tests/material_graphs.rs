//! The `material.*` tools (Phase 74): a material graph built node by node, compiled for both
//! tiers and previewed.

mod support;

use serde_json::json;
use support::{failed, harness, ok};

fn node(result: &serde_json::Value) -> u64 {
    ok(result)["node"].as_u64().expect("a node id")
}

#[test]
fn a_dissolve_is_built_compiled_and_previewed() {
    let (dir, _session, mut harness) = harness("material_graphs");
    let created = harness.call(
        "graph.create",
        json!({ "path": "materials/Dissolve.matgraph.ron", "kind": "material" }),
    );
    assert_eq!(ok(&created)["kind"], "material");
    // A new material starts with its Surface node, id 1.
    let surface = 1;
    let noise = node(&harness.call(
        "material.add_node",
        json!({ "key": "Noise", "pos": [0.0, 200.0], "settings": { "octaves": 2.0 } }),
    ));
    let amount = node(&harness.call(
        "material.add_node",
        json!({
            "key": "material.ScalarParameter",
            "settings": { "name": "Amount", "default": 0.5 },
        }),
    ));
    let subtract = node(&harness.call("material.add_node", json!({ "key": "Subtract" })));
    let shift = node(&harness.call("material.add_node", json!({ "key": "Add" })));
    let colour = node(&harness.call(
        "material.add_node",
        json!({ "key": "VectorParameter", "settings": { "name": "Color" } }),
    ));
    for (a, b) in [
        ((noise, "Out"), (subtract, "A")),
        ((amount, "Out"), (subtract, "B")),
        ((subtract, "Out"), (shift, "A")),
        ((shift, "Out"), (surface, "OpacityMask")),
        // A vector into a vector of another width wires: the compiler keeps what it needs.
        ((colour, "RGBA"), (surface, "BaseColor")),
    ] {
        ok(&harness.call(
            "material.connect",
            json!({
                "a": { "node": a.0, "pin": a.1 },
                "b": { "node": b.0, "pin": b.1 },
            }),
        ));
    }
    ok(&harness.call(
        "graph.set_pin_value",
        json!({ "pin": { "node": shift, "pin": "B" }, "value": 0.5 }),
    ));
    ok(&harness.call(
        "graph.set_setting",
        json!({ "node": surface, "setting": "blend", "value": "Masked" }),
    ));

    // Both tiers compile it, with its parameters and the naga estimate.
    let compiled = harness.call("material.compile", json!({ "wgsl": true }));
    let compiled = ok(&compiled);
    for tier in ["full", "downlevel"] {
        assert_eq!(compiled[tier]["ok"], true, "{tier}: {}", compiled[tier]);
        assert_eq!(compiled[tier]["domain"], "surface");
        assert!(compiled[tier]["instructions"].as_u64().unwrap() > 0);
        let names: Vec<&str> = compiled[tier]["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Color", "Amount"], "{tier}");
    }
    assert!(
        compiled["full"]["wgsl"]
            .as_str()
            .unwrap()
            .contains("fn graph_surface"),
    );

    // The preview: the sphere, with its mask cutting part of it away; and the noise's value.
    let preview = harness.call(
        "material.preview",
        json!({ "mesh": "sphere", "size": 48, "out": "preview.png" }),
    );
    let preview = ok(&preview);
    let covered = preview["covered"].as_u64().unwrap();
    let cut = preview["cut"].as_u64().unwrap();
    assert!(covered > 500, "{preview}");
    assert!(cut > covered / 10 && cut < covered * 9 / 10, "{preview}");
    assert!(dir.join("preview.png").exists());
    for mesh in ["cube", "plane"] {
        let preview = harness.call("material.preview", json!({ "mesh": mesh, "size": 32 }));
        assert!(ok(&preview)["covered"].as_u64().unwrap() > 100, "{mesh}");
    }
    let value = harness.call(
        "material.preview",
        json!({ "node": noise, "pin": "Out", "time": 1.0, "size": 32 }),
    );
    let mean = ok(&value)["mean"].as_array().unwrap()[0].as_f64().unwrap();
    assert!(mean > 0.05 && mean < 0.95, "noise shows as grey: {mean}");

    // A node only the Full tier has: the Downlevel tier refuses it and says why.
    let scene = node(&harness.call("material.add_node", json!({ "key": "SceneColor" })));
    ok(&harness.call(
        "material.connect",
        json!({
            "a": { "node": scene, "pin": "RGB" },
            "b": { "node": surface, "pin": "Emissive" },
        }),
    ));
    let compiled = harness.call("material.compile", json!({}));
    let compiled = ok(&compiled);
    assert_eq!(compiled["full"]["ok"], true);
    assert_eq!(compiled["downlevel"]["ok"], false);
    let error = compiled["downlevel"]["error"].as_str().unwrap();
    assert!(error.contains("Downlevel tier cannot build"), "{error}");
    assert_eq!(compiled["downlevel"]["node"], scene);

    // What is saved loads as a material graph.
    ok(&harness.call("graph.save", json!({})));
    let text = std::fs::read_to_string(dir.join("materials/Dissolve.matgraph.ron")).unwrap();
    let asset = ackee_engine::graph::GraphAsset::parse(&text, std::path::Path::new("d"))
        .unwrap_or_else(|e| panic!("{e}\n{text}"));
    assert!(asset.is_material());
}

#[test]
fn material_tools_refuse_other_graphs_and_unknown_nodes() {
    let (_dir, _session, mut harness) = harness("material_refusals");
    ok(&harness.call("graph.create", json!({ "path": "graphs/Door.graph.ron" })));
    let message = failed(&harness.call("material.add_node", json!({ "key": "Noise" })));
    assert!(message.contains("not a material graph"), "{message}");
    ok(&harness.call(
        "graph.create",
        json!({ "path": "materials/M.matgraph.ron", "kind": "material" }),
    ));
    let message = failed(&harness.call("material.add_node", json!({ "key": "Teapot" })));
    assert!(message.contains("no material node"), "{message}");
}
