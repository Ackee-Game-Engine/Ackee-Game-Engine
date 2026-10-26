//! The `console.*` tools (Phase 85b and 85c): console variables listed, set, refused and
//! reset, and console lines run in the session's console.

mod support;

use serde_json::json;
use support::{failed, harness, ok};

#[test]
fn console_variables_are_listed_set_checked_and_reset() {
    let (_dir, _session, mut harness) = harness("console_cvars");
    let result = harness.call("console.cvars", json!({ "prefix": "net." }));
    let listed = ok(&result);
    assert_eq!(listed["shipping"], false);
    let lag = listed["cvars"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "net.lag_ms")
        .expect("net.lag_ms is listed")
        .clone();
    assert_eq!(lag["value"], "0");
    assert_eq!(lag["source"], "default");
    assert_eq!(lag["scope"], "development");
    assert_eq!(lag["range"], "0..=5000");

    let rendering = ok(&harness.call("console.cvars", json!({ "prefix": "r." })))["cvars"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "r.mesh_shaders")
        .cloned()
        .unwrap();
    assert_eq!(rendering["environment"], json!(["ACKEE_MESH_SHADERS"]));

    let set = harness.call(
        "console.set",
        json!({ "name": "net.lag_ms", "value": "120" }),
    );
    assert_eq!(ok(&set)["value"], "120");
    assert_eq!(ok(&set)["source"], "console");
    let refused = harness.call(
        "console.set",
        json!({ "name": "net.lag_ms", "value": "9000" }),
    );
    assert!(failed(&refused).contains("0..=5000"), "{refused}");
    let unknown = harness.call("console.set", json!({ "name": "net.lag", "value": "1" }));
    assert!(
        failed(&unknown).contains("net.lag_ms"),
        "a near name: {unknown}"
    );
    let reset = harness.call(
        "console.set",
        json!({ "name": "net.lag_ms", "reset": true }),
    );
    assert_eq!(ok(&reset)["source"], "default");
}

#[test]
fn console_lines_run_and_print() {
    let (_dir, _session, mut harness) = harness("console_run");
    let result = harness.call(
        "console.run",
        json!({ "lines": ["a.max_voices 32", "stat net", "nonsense", "help trace.hitch"] }),
    );
    let ran = ok(&result);
    let lines = ran["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["output"], json!(["a.max_voices = 32 (console)"]));
    assert_eq!(lines[1]["output"], json!(["stat net on"]));
    assert_eq!(lines[2]["ok"], false);
    assert!(
        lines[3]["output"][0]
            .as_str()
            .unwrap()
            .starts_with("trace.hitch")
    );
    assert_eq!(ran["stats"], json!(["net"]));
    // The tools share the process's registry: what a line set, the listing shows.
    let listed = harness.call("console.cvars", json!({ "prefix": "a.max_voices" }));
    assert_eq!(ok(&listed)["cvars"][0]["value"], "32");
    harness.call(
        "console.set",
        json!({ "name": "a.max_voices", "reset": true }),
    );
}
