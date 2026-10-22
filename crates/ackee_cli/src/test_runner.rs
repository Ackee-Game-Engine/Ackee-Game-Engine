//! `ackee test` (Phase 44d): the tests a project's modules contain, each run headless in a
//! process of its own, several at once, and reported one line a test.
//!
//! The parent builds the module once, lists the tests (`ackee_engine::testing::list_tests`) and
//! starts `ackee test <dir> --one <name> --save-dir <dir>` for each, up to `--jobs` at a time. A
//! child runs its test and prints one machine-readable line, `ACKEE_TEST <json>`, which the
//! parent reads; anything else a child prints (the engine's log) is kept and shown for failures
//! only. Each test saves in `<project>/target/ackee-test/<run>/<test>/`, so tests running side by
//! side never read each other's save slots.

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_engine::testing::{TestResult, TestSetup, list_tests, run_test};
use ackee_project::Project;

use crate::builder;

/// The marker a child's result line starts with.
const MARKER: &str = "ACKEE_TEST ";

/// What every test of the project runs with, the module built for it.
pub fn setup(project: &Project, module: Option<PathBuf>) -> Result<TestSetup, String> {
    let scene = project.scene_path().ok_or_else(|| {
        format!(
            "`{}` has no [game] scene, so its tests have no asset directory",
            project.manifest_path().display()
        )
    })?;
    let asset_root = ackee_project::normalize(&scene)
        .map_err(|e| format!("scene `{}`: {e}", scene.display()))?
        .parent()
        .ok_or("the scene has no directory")?
        .to_owned();
    let layers = &project.manifest.physics.layers;
    Ok(TestSetup {
        modules: module.into_iter().collect(),
        graphs: project.graph_modules(),
        asset_root,
        input_map: project.input_path(),
        physics_layers: ackee_engine::physics::CollisionLayers::new(&layers.names, &layers.ignore)
            .map_err(|e| format!("invalid [physics.layers]: {e}"))?,
    })
}

/// The JSON a child prints for its result, on one line: whatever a failing test's message
/// holds (quotes, back slashes, control characters, any Unicode) is escaped as JSON escapes it.
pub fn result_json(result: &TestResult) -> String {
    let failure = match &result.failure {
        None => serde_json::Value::Null,
        Some((frame, message)) => serde_json::json!({ "frame": frame, "message": message }),
    };
    serde_json::json!({
        "name": result.name,
        "frames": result.frames,
        "failure": failure,
    })
    .to_string()
}

/// Reads a child's result line back.
pub fn parse_result(line: &str) -> Option<TestResult> {
    let json = line.strip_prefix(MARKER)?;
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let failure = match &value["failure"] {
        serde_json::Value::Null => None,
        failure => Some((
            failure["frame"].as_u64()?,
            failure["message"].as_str()?.to_owned(),
        )),
    };
    Some(TestResult {
        name: value["name"].as_str()?.to_owned(),
        frames: value["frames"].as_u64()?,
        failure,
        report: String::new(),
    })
}

/// `ackee test --one <name>`: runs one test in this process and prints its result line.
pub fn run_one(
    project: &Project,
    module: Option<PathBuf>,
    name: &str,
    save_dir: &Path,
) -> Result<bool, String> {
    let setup = setup(project, module)?;
    let tests = list_tests(&setup)?;
    let test = tests
        .iter()
        .find(|t| t.name == name)
        .ok_or_else(|| format!("no test named `{name}`"))?;
    let result = run_test(&setup, test, save_dir)?;
    println!("{MARKER}{}", result_json(&result));
    Ok(result.passed())
}

/// One test's outcome as the parent saw it.
#[derive(Debug)]
pub struct Outcome {
    pub result: Result<TestResult, String>,
    /// What the child printed besides its result line.
    pub output: String,
}

/// `ackee test`: every test whose name contains `filter`, `jobs` at a time. The outcomes, in
/// test order.
pub fn run_all(
    project: &Project,
    filter: Option<&str>,
    jobs: usize,
) -> Result<Vec<Outcome>, String> {
    let module = builder::build_profile(project, builder::Profile::Debug)?;
    let tests = list_tests(&setup(project, module.clone())?)?;
    let tests: Vec<_> = tests
        .into_iter()
        .filter(|t| filter.is_none_or(|f| t.name.contains(f)))
        .collect();
    let run_dir = project
        .dir
        .join("target")
        .join("ackee-test")
        .join(std::process::id().to_string());
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut outcomes: Vec<Option<Outcome>> = tests.iter().map(|_| None).collect();
    for batch in (0..tests.len()).collect::<Vec<_>>().chunks(jobs.max(1)) {
        let children: Vec<_> = batch
            .iter()
            .map(|&i| {
                let test = &tests[i];
                let mut command = Command::new(&exe);
                command
                    .arg("test")
                    .arg(&project.dir)
                    .args(["--one", &test.name, "--save-dir"])
                    .arg(run_dir.join(&test.name));
                if let Some(module) = &module {
                    command.arg("--module").arg(module);
                }
                let child = command
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn();
                (i, child)
            })
            .collect();
        // Started all, then waited for: the batch runs side by side.
        for (i, child) in children {
            let output = child.and_then(std::process::Child::wait_with_output);
            let outcome = match output {
                Err(error) => Outcome {
                    result: Err(format!("cannot run the test: {error}")),
                    output: String::new(),
                },
                Ok(output) => {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let result = stdout.lines().find_map(parse_result).ok_or_else(|| {
                        format!(
                            "test `{}` reported nothing (exit {:?})",
                            tests[i].name,
                            output.status.code()
                        )
                    });
                    Outcome {
                        result,
                        output: format!("{stdout}{stderr}"),
                    }
                }
            };
            outcomes[i] = Some(outcome);
        }
    }
    Ok(outcomes
        .into_iter()
        .map(|o| o.expect("every test ran"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_line_round_trips() {
        // Rust's `{:?}` escapes control characters as JSON cannot read (`\u{1b}`): the message
        // of a failing test must come back whole whatever it holds.
        let awkward = "the door is \"shut\"\\ it's\nnot \u{1b}[31mopen\u{1b}[0m \u{7f} \u{2028} caf\u{e9} \u{1f6aa}\t";
        for failure in [
            None,
            Some((42, "the door is \"shut\"".to_owned())),
            Some((7, awkward.to_owned())),
        ] {
            let result = TestResult {
                name: "opens_the_door".into(),
                frames: 42,
                failure,
                report: String::new(),
            };
            let line = format!("{MARKER}{}", result_json(&result));
            assert_eq!(line.lines().count(), 1, "one line: {line}");
            let back = parse_result(&line).unwrap();
            assert_eq!(back.name, result.name);
            assert_eq!(back.frames, 42);
            assert_eq!(back.failure, result.failure);
        }
        assert!(parse_result("loaded probe_rust").is_none());
    }
}
