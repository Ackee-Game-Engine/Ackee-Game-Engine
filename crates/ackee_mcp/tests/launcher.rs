//! The `launcher.*` tools (Phase 93a): the Ackee Launcher's lists of projects and engines,
//! read and never changed.

mod support;

use std::path::{Path, PathBuf};

use ackee_launcher_core::{Registry, stored_path};
use ackee_mcp::tools::launcher::{engines_json, projects_json};
use serde_json::{Value, json};
use support::{harness, ok};

fn scratch(name: &str) -> PathBuf {
    let dir = support::root()
        .join("target/ackee-test-scratch/mcp-launcher")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn project(dir: &Path, manifest: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("ackee.toml"), manifest).unwrap();
}

/// The tools answer through the server like any other, with the shapes the book describes.
/// Whatever the test run's own lists hold, both are lists.
#[test]
fn the_tools_are_served_and_only_read() {
    let (_dir, _session, mut harness) = harness("launcher_served");
    let projects = harness.call("launcher.projects", json!({}));
    assert!(ok(&projects)["projects"].is_array(), "{projects}");
    let engines = harness.call("launcher.engines", json!({}));
    assert!(ok(&engines)["engines"].is_array(), "{engines}");
    assert!(ok(&engines).get("default").is_some(), "{engines}");

    for tool in ackee_mcp::tools::launcher::TOOLS {
        assert!(tool.read_only, "{} changes nothing", tool.name);
        assert_eq!(tool.permission, ackee_mcp::desc::Permission::Read);
    }
}

#[test]
fn projects_are_reported_from_their_own_files() {
    let dir = scratch("projects");
    let registry = Registry::at(dir.join("user"));
    assert_eq!(projects_json(&registry).unwrap(), json!({ "projects": [] }));

    let engine = dir.join("engine");
    std::fs::create_dir_all(engine.join("sdk/rust/ackee")).unwrap();
    std::fs::create_dir_all(engine.join("sdk/cpp")).unwrap();
    std::fs::write(engine.join("sdk/rust/ackee/Cargo.toml"), "").unwrap();
    std::fs::write(engine.join("sdk/cpp/ackeeConfig.cmake"), "").unwrap();

    let game = dir.join("games/my_game");
    project(
        &game,
        "[project]\nname = \"my_game\"\nlanguage = \"rust\"\ntitle = \"My Game\"\n\
         description = \"About a launcher.\"\nengine = \"0.1.0\"\n",
    );
    std::fs::write(
        game.join("Cargo.toml"),
        "[dependencies]\nackee = { path = \"../../engine/sdk/rust/ackee\" }\n",
    )
    .unwrap();
    std::fs::write(game.join("thumbnail.png"), "").unwrap();
    let broken = dir.join("games/broken");
    project(&broken, "[project\n");
    let gone = dir.join("games/gone");

    registry
        .update_projects(|list| {
            list.record(&stored_path(&game), 300);
            list.record(&stored_path(&broken), 200);
            list.record(&stored_path(&gone), 100);
            list.pin(&stored_path(&gone), true);
        })
        .unwrap();
    let engine_id = registry
        .update_engines(|list| {
            list.add(
                &stored_path(&engine),
                &stored_path(&engine.join("target/debug")),
                "Test engine",
            )
        })
        .unwrap();

    let report = projects_json(&registry).unwrap();
    let rows = report["projects"].as_array().unwrap();
    let names: Vec<&str> = rows
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["gone", "my_game", "broken"], "pinned, then recent");

    let row = &rows[1];
    assert_eq!(row["path"], stored_path(&game));
    assert_eq!(row["state"], "ok");
    assert_eq!(row["title"], "My Game");
    assert_eq!(row["description"], "About a launcher.");
    assert_eq!(row["language"], "rust");
    assert_eq!(row["engine_version"], "0.1.0");
    assert_eq!(row["engine_root"], stored_path(&engine));
    assert_eq!(row["engine"], engine_id.as_str());
    assert_eq!(row["thumbnail"], stored_path(&game.join("thumbnail.png")));
    assert_eq!(row["last_opened"], 300);
    assert_eq!(row["pinned"], false);
    assert!(row.get("error").is_none());

    assert_eq!(rows[0]["state"], "missing");
    assert_eq!(rows[0]["pinned"], true);
    assert_eq!(rows[0]["engine"], Value::Null);
    assert_eq!(rows[2]["state"], "unreadable");
    assert!(
        rows[2]["error"].as_str().unwrap().contains("invalid"),
        "{}",
        rows[2]
    );

    // Reporting changed nothing.
    assert_eq!(registry.projects().unwrap().projects.len(), 3);
}

#[test]
fn engines_are_reported_with_their_state_and_the_default() {
    let dir = scratch("engines");
    let registry = Registry::at(dir.join("user"));
    assert_eq!(
        engines_json(&registry).unwrap(),
        json!({ "default": null, "engines": [] })
    );

    let built = dir.join("built");
    std::fs::create_dir_all(built.join("sdk/rust/ackee")).unwrap();
    std::fs::create_dir_all(built.join("sdk/cpp")).unwrap();
    std::fs::create_dir_all(built.join("target/debug")).unwrap();
    std::fs::write(built.join("sdk/rust/ackee/Cargo.toml"), "").unwrap();
    std::fs::write(built.join("sdk/cpp/ackeeConfig.cmake"), "").unwrap();
    std::fs::write(
        built
            .join("target/debug")
            .join(ackee_launcher_core::engines::program_name("ackee")),
        "",
    )
    .unwrap();
    registry
        .update_engines(|list| {
            list.add(
                &stored_path(&built),
                &stored_path(&built.join("target/debug")),
                "",
            );
            list.add(
                &stored_path(&dir.join("gone")),
                &stored_path(&dir.join("gone/target/debug")),
                "Gone",
            );
        })
        .unwrap();

    let report = engines_json(&registry).unwrap();
    assert_eq!(report["default"], "built");
    let rows = report["engines"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["id"], "built");
    assert_eq!(rows[0]["state"], "ready");
    assert_eq!(rows[0]["default"], true);
    assert_eq!(rows[0]["root"], stored_path(&built));
    assert_eq!(rows[1]["id"], "gone");
    assert_eq!(rows[1]["label"], "Gone");
    assert_eq!(rows[1]["state"], "missing");
    assert_eq!(rows[1]["default"], false);
}
