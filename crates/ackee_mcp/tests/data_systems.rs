//! Phase 26 through the MCP server: a scripted session that puts a module's data component on
//! an entity, sets its field, sets a module resource's starting value, undoes it, and reads
//! the game's schedule with the module's systems in it.

mod support;

use std::path::PathBuf;

use serde_json::{Value, json};
use support::{failed, harness_with, ok, root};

fn data_module() -> PathBuf {
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let target = root().join("target/ackee-test-modules/data_a");
        let status = std::process::Command::new(env!("CARGO"))
            .args(["build", "-p", "data_rust", "--target-dir"])
            .arg(&target)
            .env("ACKEE_DATA_VARIANT", "a")
            .current_dir(root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building data_rust failed");
        target.join("debug").join(format!(
            "{}data_rust{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ))
    })
    .clone()
}

fn id_of(harness: &mut ackee_mcp::testing::Harness, label: &str) -> i64 {
    let result = harness.call("scene.hierarchy", json!({ "limit": 1000 }));
    ok(&result)["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["label"] == label)
        .unwrap_or_else(|| panic!("no {label}"))["id"]
        .as_i64()
        .unwrap()
}

/// The module's `Tally` in a `scene.resources` listing.
fn tally_of(listing: &Value) -> Value {
    listing["resources"]
        .as_array()
        .and_then(|all| all.iter().find(|r| r["name"] == "data_rust.Tally"))
        .cloned()
        .unwrap_or_else(|| panic!("no Tally: {listing}"))
}

#[test]
fn a_scripted_session_edits_data_and_resources_and_reads_the_schedule() {
    let (_dir, _session, mut harness) = harness_with("data_systems", vec![data_module()]);

    // A data component goes on an entity like a behaviour does, with its defaults, and its
    // fields are reflected by name.
    let platform = id_of(&mut harness, "Platform");
    let result = harness.call(
        "scene.add_component",
        json!({ "entity": platform, "type": "data_rust.Health" }),
    );
    let component = ok(&result).clone();
    let hp = component["properties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "hp")
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(hp["value"].as_f64(), Some(100.0), "{component}");
    let result = harness.call(
        "scene.set_property",
        json!({ "entity": platform, "component": "data_rust.Health", "property": "hp", "value": 12.5 }),
    );
    assert_eq!(ok(&result)["value"].as_f64(), Some(12.5), "{result}");

    // The module's resource, with its fields; the scene starts it at a value of its own.
    let result = harness.call("scene.resources", json!({}));
    let listing = ok(&result).clone();
    let tally = tally_of(&listing);
    let fields: Vec<&str> = tally["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["name"].as_str())
        .collect();
    assert_eq!(fields, ["changed", "spawned", "capped"]);
    let result = harness.call(
        "scene.set_resource",
        json!({ "resource": "data_rust.Tally", "field": "spawned", "value": 9 }),
    );
    assert_eq!(ok(&result)["spawned"].as_f64(), Some(9.0), "{result}");
    let result = harness.call("scene.resources", json!({}));
    let tally = tally_of(ok(&result));
    assert_eq!(tally["scene"]["spawned"].as_f64(), Some(9.0));
    assert_eq!(
        tally["fields"][1]["value"].as_f64(),
        Some(9.0),
        "the live value follows the scene's"
    );
    // Undone like any edit.
    let result = harness.call("scene.undo", json!({}));
    ok(&result);
    let result = harness.call("scene.resources", json!({}));
    assert!(tally_of(ok(&result))["scene"].get("spawned").is_none());
    // A resource or a field nobody declares is refused.
    let result = harness.call(
        "scene.set_resource",
        json!({ "resource": "data_rust.Nope", "field": "x", "value": 1 }),
    );
    assert!(failed(&result).contains("no module declares"), "{result}");

    // The schedule: the engine's systems and the module's, with their layers.
    let result = harness.call("scene.schedule", json!({}));
    let schedule = ok(&result).clone();
    let text = schedule["text"].as_str().unwrap();
    assert!(
        text.contains("data_rust.decay [write Health, parallel]"),
        "{text}"
    );
    assert!(text.contains("physics"), "the engine's systems too");
    let modules = schedule["modules"].as_array().unwrap();
    let decay = modules
        .iter()
        .find(|m| m["label"] == "data_rust.decay")
        .unwrap();
    assert_eq!(decay["stage"], "Update");
    assert_eq!(decay["parallel"], true);
    assert!(
        decay["layer"].is_number() && decay["layers"].is_number(),
        "{decay}"
    );
}
