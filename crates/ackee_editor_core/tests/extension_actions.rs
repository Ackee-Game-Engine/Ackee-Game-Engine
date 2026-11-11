//! Phase 84c: the actions an editor extension runs through the table's `run_action`
//! (`ackee_editor_core::extension_actions`), with the MCP tools' arguments and results. The
//! table entry itself, from a Rust and a C++ extension, is in `editor_extensions.rs`.

use std::path::PathBuf;

use ackee_editor_core::extension_actions::{ACTIONS, run_action};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::World;
use serde_json::{Value, json};

/// A project outside any repository: a scene with one entity and a sound.
fn editor(name: &str) -> (PathBuf, Editor) {
    let dir = std::env::temp_dir().join(format!(
        "ackee-extension-actions-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sounds")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(id: Some(1), name: Some("Crate"))])"#,
    )
    .unwrap();
    std::fs::write(dir.join("sounds/jump.wav"), b"RIFF").unwrap();
    let editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    (dir, editor)
}

fn error(result: &Value) -> &str {
    result["error"]
        .as_str()
        .unwrap_or_else(|| panic!("not refused: {result}"))
}

#[test]
fn an_extensions_actions_answer_as_the_mcp_tools_do() {
    let (dir, mut editor) = editor("answers");
    let mut group = None;
    assert_eq!(ACTIONS.len(), 10);

    // Refusals: an action there is not, arguments that are not an object, a path that leaves
    // the asset root, assets not named.
    let refused = run_action(&mut editor, &mut group, "batch.shuffle", &Value::Null);
    assert!(
        error(&refused).starts_with("`batch.shuffle` is not an action"),
        "{refused}"
    );
    let refused = run_action(&mut editor, &mut group, "batch.rename", &json!([1, 2]));
    assert_eq!(error(&refused), "the arguments are not a JSON object");
    let refused = run_action(
        &mut editor,
        &mut group,
        "batch.rename",
        &json!({ "paths": ["../outside.wav"], "prefix": "x" }),
    );
    assert!(error(&refused).contains("goes up a directory"), "{refused}");
    let refused = run_action(
        &mut editor,
        &mut group,
        "batch.rename",
        &json!({ "prefix": "x" }),
    );
    assert!(error(&refused).contains("name the assets"), "{refused}");
    let refused = run_action(
        &mut editor,
        &mut group,
        "batch.rename",
        &json!({ "paths": ["sounds/jump.wav"], "case": "title" }),
    );
    assert!(error(&refused).contains("`case`"), "{refused}");

    // A rename planned: what the MCP tool answers, and nothing moved.
    let plan = run_action(
        &mut editor,
        &mut group,
        "batch.rename",
        &json!({ "paths": ["sounds/jump.wav"], "prefix": "sfx_", "dry_run": true }),
    );
    assert_eq!(plan["dryRun"], true, "{plan}");
    assert_eq!(
        plan["changes"],
        json!([{ "path": "sounds/jump.wav", "to": "sounds/sfx_jump.wav" }]),
        "{plan}"
    );
    assert!(
        dir.join("sounds/jump.wav").exists(),
        "a dry run moves nothing"
    );

    // Source control: this project is under none.
    let refused = run_action(&mut editor, &mut group, "vcs.status", &json!({}));
    assert!(
        error(&refused).contains("neither Git nor Perforce"),
        "{refused}"
    );
    for action in ["vcs.locks", "vcs.lock", "vcs.unlock"] {
        let refused = run_action(
            &mut editor,
            &mut group,
            action,
            &json!({ "paths": ["level.ron"] }),
        );
        assert!(
            error(&refused).contains("neither Git nor Perforce"),
            "{action}: {refused}"
        );
    }
    let refused = run_action(&mut editor, &mut group, "vcs.checkout", &json!({}));
    assert!(error(&refused).contains("name the files"), "{refused}");

    // An undo group: one at a time, and ending one never begun is refused.
    let refused = run_action(&mut editor, &mut group, "history.end_group", &json!({}));
    assert!(
        error(&refused).contains("no undo group is open"),
        "{refused}"
    );
    let begun = run_action(&mut editor, &mut group, "history.begin_group", &json!({}));
    assert_eq!(begun, json!({ "open": true }));
    let refused = run_action(&mut editor, &mut group, "history.begin_group", &json!({}));
    assert!(error(&refused).contains("already open"), "{refused}");
    let done = run_action(
        &mut editor,
        &mut group,
        "batch.rename",
        &json!({ "paths": ["sounds/jump.wav"], "prefix": "sfx_" }),
    );
    assert!(done.get("error").is_none(), "{done}");
    assert!(dir.join("sounds/sfx_jump.wav").exists());
    let ended = run_action(
        &mut editor,
        &mut group,
        "history.end_group",
        &json!({ "label": "Tidy sounds" }),
    );
    assert_eq!(ended, json!({ "steps": 1, "undo": "Tidy sounds" }));
    assert!(group.is_none());
    editor.undo().unwrap();
    assert!(dir.join("sounds/jump.wav").exists(), "undone in one step");
    let _ = std::fs::remove_dir_all(&dir);
}
