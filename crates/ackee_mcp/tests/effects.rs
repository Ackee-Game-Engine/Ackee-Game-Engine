//! `effects.read`, `effects.edit`, `effects.convert`, `effects.preview` and
//! `effects.compile_module` (Phase 76): an effect read as its stacks, changed a module at a time,
//! converted from a particles file, previewed with the debugger's numbers, and custom modules
//! compiled.

mod support;

use ackee_mcp::desc::Permission;
use ackee_mcp::session::{Session, SessionOptions};
use ackee_mcp::testing::Harness;
use serde_json::json;
use support::{failed, ok};

fn harness(name: &str) -> (std::path::PathBuf, Harness) {
    let dir = support::project(name);
    let session = Session::open(SessionOptions {
        project: dir.clone(),
        ..SessionOptions::default()
    })
    .unwrap_or_else(|error| panic!("{error}"))
    .shared();
    let mut harness = Harness::sets(
        |server| ackee_mcp::tools::add_all(server, session.clone(), Some(support::logs())),
        Permission::ALL.to_vec(),
    );
    harness.initialize();
    (dir, harness)
}

const SPARKS: &str = "(rate: 0.0, burst: 30, max_particles: 30, lifetime: (0.4, 0.8), \
                      gravity: (0.0, -6.0, 0.0), size: (0.1, 0.02), emitting: true)";

#[test]
fn a_particles_file_converts_to_an_effect_that_runs_as_it_did() {
    let (dir, mut harness) = harness("effects_convert");
    std::fs::write(dir.join("assets/sparks.particles.ron"), SPARKS).unwrap();
    let result = harness.call("effects.convert", json!({ "path": "sparks.particles.ron" }));
    let out = ok(&result);
    assert_eq!(out["effect"], "sparks.fx.ron", "{out}");
    assert_eq!(out["identical"], true);
    assert_eq!(out["emitters"][0]["name"], "sparks");
    assert!(dir.join("assets/sparks.fx.ron").exists());
    // The stacks: the burst in the spawn stack, gravity in the update stack.
    let spawn = out["emitters"][0]["spawn"].as_array().unwrap();
    assert!(spawn.iter().any(|m| m["text"] == "Burst(30)"), "{out}");
    let update = &out["emitters"][0]["update"];
    assert_eq!(update[0]["text"], "Gravity((0.0,-6.0,0.0))");
    let message = failed(&harness.call("effects.convert", json!({ "path": "sparks.fx.ron" })));
    assert!(message.contains("particles.ron"), "{message}");
}

#[test]
fn an_effect_is_built_a_module_at_a_time() {
    let (dir, mut harness) = harness("effects_edit");
    let path = "fx/fire.fx.ron";
    std::fs::create_dir_all(dir.join("assets/fx")).unwrap();
    let call = |harness: &mut Harness, arguments: serde_json::Value| {
        let mut arguments = arguments;
        arguments["path"] = json!(path);
        harness.call("effects.edit", arguments)
    };
    ok(&call(
        &mut harness,
        json!({ "action": "add_emitter", "emitter": "flames" }),
    ));
    let result = call(
        &mut harness,
        json!({ "action": "add_module", "emitter": "flames", "module": "Gravity((0.0, 1.5, 0.0))" }),
    );
    assert_eq!(ok(&result)["at"], json!({ "stage": "update", "index": 0 }));
    let result = call(
        &mut harness,
        json!({ "action": "add_module", "emitter": "flames",
                "module": "Light((color: (1.0, 0.6, 0.2), intensity: 50.0, range: 2.0, max_lights: 4, fade_with_alpha: true))" }),
    );
    assert_eq!(ok(&result)["at"]["stage"], "render");
    let result = call(
        &mut harness,
        json!({ "action": "set_module", "emitter": "flames", "stage": "spawn", "index": 0,
                "module": "Rate(80.0)" }),
    );
    let out = ok(&result);
    assert_eq!(out["emitters"][0]["spawn"][0]["text"], "Rate(80.0)");
    assert_eq!(out["summary"]["max_lights"], 4);
    // A module in the wrong stack is refused, and nothing is written.
    let message = failed(&call(
        &mut harness,
        json!({ "action": "add_module", "emitter": "flames", "module": "Lit", "stage": "spawn" }),
    ));
    assert!(message.contains("render stack"), "{message}");
    let message = failed(&call(
        &mut harness,
        json!({ "action": "add_module", "emitter": "smoke", "module": "Lit" }),
    ));
    assert!(message.contains("no emitter `smoke`"), "{message}");
    // Read back from the file.
    let read = harness.call("effects.read", json!({ "path": path }));
    let out = ok(&read);
    assert_eq!(out["emitters"][0]["update"][0]["name"], "Gravity");
    assert!(out["problems"].as_array().unwrap().is_empty(), "{out}");
}

#[test]
fn an_effect_previews_exactly_with_its_budget_warnings() {
    let (dir, mut harness) = harness("effects_preview");
    std::fs::write(
        dir.join("assets/burst.fx.ron"),
        "(emitters: [(name: \"burst\", spawn: [Rate(200.0), Capacity(50), Lifetime((1.0, 1.0))], \
          render: [Size((0.1, 0.1))])], budget: (particles: Some(40)))",
    )
    .unwrap();
    let call = |harness: &mut Harness| {
        harness.call(
            "effects.preview",
            json!({ "path": "burst.fx.ron", "time": 0.5 }),
        )
    };
    let first = ok(&call(&mut harness)).clone();
    let second = ok(&call(&mut harness)).clone();
    assert_eq!(first["emitters"][0]["live"], 50, "{first}");
    assert_eq!(first["emitters"][0]["live"], second["emitters"][0]["live"]);
    assert_eq!(
        first["bounds"], second["bounds"],
        "a time always gives the same particles"
    );
    let warnings: Vec<String> = first["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap().to_owned())
        .collect();
    assert!(
        warnings.iter().any(|w| w.contains("at its capacity")),
        "{warnings:?}"
    );
    assert!(
        warnings.iter().any(|w| w.contains("past the budget of 40")),
        "{warnings:?}"
    );
}

#[test]
fn custom_modules_compile_or_say_why_not() {
    let (dir, mut harness) = harness("effects_modules");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/fire_smoke_assets/modules");
    std::fs::create_dir_all(dir.join("assets/modules")).unwrap();
    for file in ["drift.graph.ron", "embers.matgraph.ron"] {
        std::fs::copy(root.join(file), dir.join("assets/modules").join(file)).unwrap();
    }
    let cpu = harness.call(
        "effects.compile_module",
        json!({ "graph": "modules/drift.graph.ron" }),
    );
    assert_eq!(ok(&cpu)["ok"], true, "{}", ok(&cpu));
    let gpu = harness.call(
        "effects.compile_module",
        json!({ "graph": "modules/embers.matgraph.ron" }),
    );
    let out = ok(&gpu);
    assert_eq!(out["kind"], "gpu");
    assert_eq!(out["outputs"], json!(["Color", "Size", "Offset"]), "{out}");
    assert!(out["instructions"].as_u64().unwrap() > 0);
    let missing = harness.call(
        "effects.compile_module",
        json!({ "graph": "modules/drift.graph.ron", "function": "Spawn" }),
    );
    let out = ok(&missing);
    assert_eq!(out["ok"], false);
    assert!(
        out["error"]
            .as_str()
            .unwrap()
            .contains("no function `Spawn`"),
        "{out}"
    );
}
