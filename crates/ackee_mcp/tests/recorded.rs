//! Replays the recorded sessions in `samples/assistant_sessions/`.
//!
//! Each file is a session an assistant could have had: the calls it made, in order, and what
//! it should get back. Replaying them keeps the fixtures honest — a tool that changes its
//! answer breaks the session that shows it off — and shows how the areas fit together.

mod support;

use serde_json::{Map, Value, json};
use support::{harness, ok, text};

/// Every session file, in name order.
fn sessions() -> Vec<(String, Value)> {
    let dir = support::root().join("samples/assistant_sessions");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|error| panic!("cannot read `{}`: {error}", dir.display()))
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    files
        .iter()
        .map(|path| {
            let text = std::fs::read_to_string(path).expect("the session reads");
            let value: Value = serde_json::from_str(&text)
                .unwrap_or_else(|error| panic!("`{}` is not JSON: {error}", path.display()));
            (
                path.file_name()
                    .expect("a file name")
                    .to_string_lossy()
                    .into_owned(),
                value,
            )
        })
        .collect()
}

/// Whether `actual` holds everything `expected` names. Anything else is ignored, so a
/// session says what matters about an answer rather than pinning all of it.
fn holds(actual: &Value, expected: &Value) -> Result<(), String> {
    match (actual, expected) {
        (Value::Object(actual), Value::Object(expected)) => {
            for (key, value) in expected {
                let found = actual
                    .get(key)
                    .ok_or_else(|| format!("no `{key}` in {}", Value::Object(actual.clone())))?;
                holds(found, value).map_err(|why| format!("`{key}`: {why}"))?;
            }
            Ok(())
        }
        (Value::Array(actual), Value::Array(expected)) => {
            if actual.len() != expected.len() {
                return Err(format!("{} entries, not {}", actual.len(), expected.len()));
            }
            for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
                holds(actual, expected).map_err(|why| format!("[{index}]: {why}"))?;
            }
            Ok(())
        }
        (actual, expected) if actual == expected => Ok(()),
        // A session may write 2.0 where the engine answers 2, and the other way round.
        (actual, expected) => match (actual.as_f64(), expected.as_f64()) {
            (Some(actual), Some(expected)) if (actual - expected).abs() < 1e-6 => Ok(()),
            _ => Err(format!("{actual}, not {expected}")),
        },
    }
}

/// Replaces `"$Label"` with the scene id of the entity with that label, so a session can
/// name entities the way a person would.
fn resolve(value: &Value, harness: &mut ackee_mcp::testing::Harness) -> Value {
    match value {
        Value::String(text) => match text.strip_prefix('$') {
            Some(label) => json!(id_of(harness, label)),
            None => value.clone(),
        },
        Value::Array(values) => {
            Value::Array(values.iter().map(|value| resolve(value, harness)).collect())
        }
        Value::Object(entries) => {
            let mut object = Map::new();
            for (key, value) in entries {
                object.insert(key.clone(), resolve(value, harness));
            }
            Value::Object(object)
        }
        other => other.clone(),
    }
}

fn id_of(harness: &mut ackee_mcp::testing::Harness, label: &str) -> i64 {
    let result = harness.call("scene.hierarchy", json!({ "limit": 1000 }));
    ok(&result)["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["label"] == label)
        .unwrap_or_else(|| panic!("no entity named `{label}`"))["id"]
        .as_i64()
        .expect("an id")
}

#[test]
fn every_recorded_session_replays() {
    let sessions = sessions();
    assert!(
        sessions.len() >= 4,
        "the sessions are there: {}",
        sessions.len()
    );

    for (file, session) in sessions {
        let name = session["name"].as_str().unwrap_or(&file);
        let (_dir, _shared, mut harness) = harness(&format!(
            "session_{}",
            file.trim_end_matches(".json").replace('-', "_")
        ));
        let steps = session["steps"]
            .as_array()
            .unwrap_or_else(|| panic!("`{file}` has no steps"));
        assert!(!steps.is_empty(), "`{file}` has steps");

        for (index, step) in steps.iter().enumerate() {
            let tool = step["call"]
                .as_str()
                .unwrap_or_else(|| panic!("`{file}` step {index} has no `call`"));
            let arguments = resolve(step.get("arguments").unwrap_or(&json!({})), &mut harness);
            let where_ = format!("`{file}` ({name}) step {index}, `{tool}`");
            let result = harness.call(tool, arguments);

            if let Some(wanted) = step.get("fails").and_then(Value::as_str) {
                assert_eq!(result["isError"], true, "{where_} was meant to fail");
                let message = text(&result);
                assert!(
                    message.contains(wanted),
                    "{where_}: `{wanted}` is not in `{message}`"
                );
                continue;
            }
            assert_eq!(
                result["isError"],
                false,
                "{where_} failed: {}",
                text(&result)
            );
            if let Some(expected) = step.get("expect") {
                let structured = &result["structuredContent"];
                if let Err(why) = holds(structured, expected) {
                    panic!("{where_}: {why}");
                }
            }
        }
    }
}

/// The README beside the sessions describes the shape they are written in.
#[test]
fn the_sessions_are_documented() {
    let readme = support::root().join("samples/assistant_sessions/README.md");
    let text = std::fs::read_to_string(&readme).expect("the README is there");
    for expected in ["`call`", "`expect`", "`fails`", "recorded.rs"] {
        assert!(text.contains(expected), "the README explains {expected}");
    }
}

/// A subset match is a subset match: the checker itself is worth a test.
#[test]
fn the_subset_check_is_a_subset_check() {
    let actual = json!({ "a": 1, "b": { "c": "x", "d": [1, 2] }, "e": true });
    assert!(holds(&actual, &json!({})).is_ok());
    assert!(holds(&actual, &json!({ "a": 1 })).is_ok());
    assert!(holds(&actual, &json!({ "b": { "c": "x" } })).is_ok());
    assert!(holds(&actual, &json!({ "b": { "d": [1, 2] } })).is_ok());
    // A number written either way.
    assert!(holds(&json!({ "a": 2 }), &json!({ "a": 2.0 })).is_ok());

    assert!(holds(&actual, &json!({ "a": 2 })).is_err());
    assert!(holds(&actual, &json!({ "z": 1 })).is_err());
    assert!(holds(&actual, &json!({ "b": { "d": [1] } })).is_err());
    let why = holds(&actual, &json!({ "b": { "c": "y" } })).expect_err("a mismatch");
    assert!(why.contains("`b`") && why.contains("`c`"), "{why}");
}
