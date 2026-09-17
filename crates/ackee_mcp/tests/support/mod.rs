//! A scratch project for the session tests: the Phase 3 demo's assets, copied so a test can
//! edit them, with an `ackee.toml` beside them.

use std::path::{Path, PathBuf};

use ackee_mcp::desc::Permission;
use ackee_mcp::session::{Session, SessionOptions, Shared};
use ackee_mcp::testing::Harness;
use ackee_mcp::tools::{assets::AssetTools, project::ProjectTools};
use serde_json::Value;

pub fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A private copy of the demo assets with a project around them.
pub fn project(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/mcp").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    copy_dir(&root().join("samples/demo_assets"), &dir.join("assets"));
    std::fs::write(
        dir.join("ackee.toml"),
        "# The demo, with a project of its own.\n\
         [project]\n\
         name = \"assistant_demo\"\n\
         language = \"rust\"\n\
         \n\
         [game]\n\
         scene = \"assets/level.ron\"\n\
         input = \"assets/input.ron\"\n",
    )
    .unwrap();
    dir
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != "saves" {
                copy_dir(&entry.path(), &target);
            }
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A session on a fresh copy of the demo.
pub fn session(name: &str) -> (PathBuf, Shared) {
    let dir = project(name);
    let session = Session::open(SessionOptions {
        project: dir.clone(),
        ..SessionOptions::default()
    })
    .unwrap_or_else(|error| panic!("{error}"));
    (dir, session.shared())
}

/// A scripted client on a fresh copy of the demo, already through the handshake.
pub fn harness(name: &str) -> (PathBuf, Shared, Harness) {
    let (dir, session) = session(name);
    let mut harness = Harness::with_sets(
        vec![
            Box::new(ProjectTools::new(session.clone())),
            Box::new(AssetTools::new(session.clone())),
        ],
        Permission::ALL.to_vec(),
    );
    harness.initialize();
    (dir, session, harness)
}

/// The structured content of a call that was meant to succeed.
pub fn ok(result: &Value) -> &Value {
    assert_eq!(
        result["isError"],
        false,
        "the call failed: {}",
        text(result)
    );
    &result["structuredContent"]
}

/// The message of a call that was meant to fail.
pub fn failed(result: &Value) -> String {
    assert_eq!(result["isError"], true, "the call did not fail: {result}");
    text(result)
}

pub fn text(result: &Value) -> String {
    result
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}
