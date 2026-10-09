//! Phase 47e: an editor extension's panel and inspector appear, edit the scene as one undo
//! step each, survive a hot reload and are gone when the library is removed. The extension is
//! `samples/level_tools_extension`, built here in two variants that differ in their panel's
//! heading.

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_editor_core::extensions::{Interaction, Widget};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::{Entity, World};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn library_name(stem: &str) -> String {
    format!(
        "{}{stem}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// The sample extension built with `ACKEE_EXTENSION_VARIANT=<variant>`.
fn build(variant: &str) -> PathBuf {
    let target = root()
        .join("target/ackee-test-modules/editor_extension")
        .join(variant);
    let status = Command::new(env!("CARGO"))
        .args(["build", "-p", "level_tools_extension", "--target-dir"])
        .arg(&target)
        .env("ACKEE_EXTENSION_VARIANT", variant)
        .current_dir(root())
        .status()
        .expect("cargo runs");
    assert!(status.success(), "building the sample extension failed");
    target
        .join("debug")
        .join(library_name("level_tools_extension"))
}

fn project() -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/editor/extensions");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
            (id: Some(1), name: Some("Camera"), camera: Some(())),
            (id: Some(2), name: Some("Spawner"), transform: (translation: (4.0, 0.0, 0.0)),
             components: [(type: "tools.Spawner", properties: {"count": 2, "radius": 3})]),
        ])"#,
    )
    .unwrap();
    dir
}

fn find(editor: &Editor, name: &str) -> Entity {
    editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == name)
        .unwrap_or_else(|| panic!("no entity named {name}"))
        .entity
}

fn count(editor: &Editor) -> f64 {
    let desc = editor.description(find(editor, "Spawner")).unwrap();
    let component = desc
        .components
        .iter()
        .find(|c| c.type_name == "tools.Spawner")
        .unwrap();
    match component.properties.get("count") {
        Some(ackee_engine::scene::format::PropertyLiteral::Number(n)) => *n,
        other => panic!("count is {other:?}"),
    }
}

fn button(widgets: &[Widget], text: &str) -> usize {
    widgets
        .iter()
        .position(|w| *w == Widget::Button(text.into()))
        .unwrap_or_else(|| panic!("no button {text} in {widgets:?}"))
}

/// Copies a build to where the editor loads it from, as a build writing it would.
fn install(build: &Path, to: &Path) {
    // A newer time than the copy before, whatever the file system's resolution.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::copy(build, to).unwrap();
}

#[test]
fn an_extensions_panel_and_inspector_appear_survive_a_reload_and_go_with_it() {
    let first = build("first");
    let second = build("second");
    let dir = project();
    let library = dir.join(library_name("level_tools"));
    install(&first, &library);

    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(editor.load_extension(&library).unwrap(), "level_tools");
    assert_eq!(editor.extension_panels(), ["Level Tools"]);
    assert_eq!(editor.extension_menu_items(), ["Level/Reset spawner"]);

    // The panel: with nothing selected it asks for a spawner; with one, it names it.
    let panel = editor.extension_panel("Level Tools").unwrap();
    assert_eq!(panel[0], Widget::Label("first".into()));
    assert!(panel.contains(&Widget::Label("Select a spawner".into())));
    editor.select(Some(find(&editor, "Spawner")));
    let panel = editor.extension_panel("Level Tools").unwrap();
    assert!(
        panel.contains(&Widget::Label("Selected: Spawner".into())),
        "{panel:?}"
    );

    // Its button doubles the count: one undo step.
    let double = button(&panel, "Double the count");
    editor.interact_extension(
        "panel:Level Tools",
        Interaction {
            clicked: vec![double],
            ..Default::default()
        },
    );
    editor.extension_panel("Level Tools").unwrap();
    assert_eq!(count(&editor), 4.0);
    editor.undo().unwrap();
    assert_eq!(count(&editor), 2.0);

    // The inspector, under the spawner's component.
    let spawner = find(&editor, "Spawner");
    let inspectors = editor.extension_inspectors(spawner);
    assert_eq!(inspectors.len(), 1);
    let (key, component, widgets) = &inspectors[0];
    assert_eq!(component, "tools.Spawner");
    assert_eq!(widgets[0], Widget::Label("Spawns 2".into()));
    let more = button(widgets, "One more");
    editor.interact_extension(
        key,
        Interaction {
            clicked: vec![more],
            ..Default::default()
        },
    );
    editor.extension_inspectors(spawner);
    assert_eq!(count(&editor), 3.0);

    // The gizmo: the spawn radius around the spawner, at its position.
    editor.select(Some(find(&editor, "Spawner")));
    let lines = editor.extension_gizmos();
    assert_eq!(lines.len(), 24);
    assert!((lines[0].from[0] - 7.0).abs() < 1e-4, "{:?}", lines[0]);

    // The menu item, and what it logged.
    assert!(editor.run_extension_menu_item("Level/Reset spawner"));
    assert_eq!(count(&editor), 1.0);
    assert_eq!(editor.take_extension_log(), ["spawner reset"]);

    // A new build reloads in place: the panel is still there, with the new heading.
    install(&second, &library);
    let report = editor.poll_extensions();
    assert_eq!(report, ["extension level_tools reloaded"]);
    assert_eq!(editor.extension_panels(), ["Level Tools"]);
    assert_eq!(
        editor.extension_panel("Level Tools").unwrap()[0],
        Widget::Label("second".into())
    );
    assert_eq!(
        editor.extension_inspectors(find(&editor, "Spawner")).len(),
        1
    );

    // The library removed: everything it registered goes with it.
    std::fs::remove_file(&library).unwrap();
    assert_eq!(editor.poll_extensions().len(), 1);
    assert!(editor.extensions().is_empty());
    assert!(editor.extension_panels().is_empty());
    assert!(editor.extension_panel("Level Tools").is_none());
    assert!(
        editor
            .extension_inspectors(find(&editor, "Spawner"))
            .is_empty()
    );
}
