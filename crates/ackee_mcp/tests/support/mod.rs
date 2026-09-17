//! A scratch project for the session tests: the Phase 3 demo's assets, copied so a test can
//! edit them, with an `ackee.toml` beside them.
//!
//! Every test binary compiles this on its own, so not all of it is used by each.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use ackee_mcp::desc::Permission;
use ackee_mcp::session::{Session, SessionOptions, Shared};
use ackee_mcp::testing::Harness;
use ackee_mcp::tools::{
    assets::AssetTools, code::CodeTools, graph::GraphTools, project::ProjectTools, run::RunTools,
    scene::SceneTools, terrain::TerrainTools,
};
use serde_json::Value;

/// The log buffer the harness's `logs.*` tools read, so a test can put lines in it.
pub fn logs() -> ackee_core::log::LogBuffer {
    static LOGS: std::sync::OnceLock<ackee_core::log::LogBuffer> = std::sync::OnceLock::new();
    LOGS.get_or_init(|| ackee_core::log::LogBuffer::new(256))
        .clone()
}

pub fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A private copy of the demo assets with a project around them.
pub fn project(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/mcp").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    copy_dir(&root().join("samples/demo_assets"), &dir.join("assets"));
    // A source tree too, so the `code.*` tools have something to scaffold into. The project
    // is a Rust one; the C++ lists are there so a component can be scaffolded in either.
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("src/lib.rs"),
        "//! The demo's gameplay.

use ackee::prelude::*;

ackee::module!(\"assistant_demo\", []);
",
    )
    .unwrap();
    std::fs::write(
        dir.join("CMakeLists.txt"),
        "cmake_minimum_required(VERSION 3.28)
project(assistant_demo LANGUAGES CXX)

ackee_add_module(assistant_demo SOURCES)
",
    )
    .unwrap();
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
    session_with(name, Vec::new())
}

/// The same, with gameplay modules loaded so their components are reflected.
pub fn session_with(name: &str, modules: Vec<PathBuf>) -> (PathBuf, Shared) {
    let dir = project(name);
    let session = Session::open(SessionOptions {
        project: dir.clone(),
        modules,
        ..SessionOptions::default()
    })
    .unwrap_or_else(|error| panic!("{error}"));
    (dir, session.shared())
}

/// Builds the Phase 3 demo's Rust module, the way the editor's own tests do, so the
/// components the demo level names are reflected.
pub fn demo_module() -> PathBuf {
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let target = root().join("target/ackee-test-modules/demo_rust");
        let status = std::process::Command::new(env!("CARGO"))
            .args(["build", "-p", "demo_rust", "--target-dir"])
            .arg(&target)
            .current_dir(root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building demo_rust failed");
        target.join("debug").join(format!(
            "{}demo_rust{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ))
    })
    .clone()
}

/// A scripted client on a fresh copy of the demo, already through the handshake.
pub fn harness(name: &str) -> (PathBuf, Shared, Harness) {
    harness_with(name, Vec::new())
}

/// The same, with gameplay modules loaded.
pub fn harness_with(name: &str, modules: Vec<PathBuf>) -> (PathBuf, Shared, Harness) {
    let (dir, session) = session_with(name, modules);
    let mut harness = Harness::with_sets(
        vec![
            Box::new(ProjectTools::new(session.clone())),
            Box::new(AssetTools::new(session.clone())),
            Box::new(SceneTools::new(session.clone())),
            Box::new(TerrainTools::new(session.clone())),
            Box::new(CodeTools::new(session.clone())),
            Box::new(GraphTools::new(session.clone())),
            Box::new(RunTools::new(session.clone()).with_logs(Some(logs()))),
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
