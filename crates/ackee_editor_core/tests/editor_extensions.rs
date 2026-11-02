//! Phase 47e: an editor extension's panel and inspector appear, edit the scene as one undo
//! step each, survive a hot reload and are gone when the library is removed. The extension is
//! `samples/level_tools_extension` in Rust and `samples/level_tools_extension_cpp` in C++
//! (through `<ackee/editor.hpp>` and the C header `<ackee/editor_api.h>`), each built here in
//! two variants that differ in their panel's heading. Both do the same, widget for widget.
//!
//! The C++ half is skipped when CMake is unavailable, unless `ACKEE_REQUIRE_CPP=1`.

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

/// The C++ sample built with `-DACKEE_EXTENSION_VARIANT=<variant>`, or `None` without CMake.
fn build_cpp(variant: &str) -> Option<PathBuf> {
    if Command::new("cmake").arg("--version").output().is_err() {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_CPP").is_none(),
            "ACKEE_REQUIRE_CPP=1, but cmake was not found"
        );
        eprintln!("skipping the C++ extension: cmake not found");
        return None;
    }
    let source = root().join("samples/level_tools_extension_cpp");
    let build = root()
        .join("target/ackee-test-modules/editor_extension_cpp")
        .join(variant);
    let run = |command: &mut Command, what: &str| {
        let output = command.output().expect("cmake runs");
        assert!(
            output.status.success(),
            "{what} failed:
{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run(
        Command::new("cmake")
            .arg("-S")
            .arg(&source)
            .arg("-B")
            .arg(&build)
            .arg(format!("-DACKEE_EXTENSION_VARIANT={variant}"))
            .arg("-DCMAKE_BUILD_TYPE=Debug"),
        "configuring the C++ extension",
    );
    run(
        Command::new("cmake")
            .arg("--build")
            .arg(&build)
            .args(["--config", "Debug"]),
        "building the C++ extension",
    );
    Some(build.join("bin").join(format!(
        "level_tools_extension_cpp{}",
        std::env::consts::DLL_SUFFIX
    )))
}

fn project() -> PathBuf {
    project_named("extensions")
}

fn project_named(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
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
    exercise(&first, &second, project());
}

/// The C++ sample, through the C header: the same panel, inspector, gizmo and menu item as the
/// Rust one, widget for widget and line for line, and the same reload and removal.
#[test]
fn a_cpp_extension_does_what_the_rust_one_does() {
    let (Some(first), Some(second)) = (build_cpp("first"), build_cpp("second")) else {
        return;
    };
    let rust = snapshot(&build("first"), project_named("extensions_rust_twin"));
    let cpp = snapshot(&first, project_named("extensions_cpp_twin"));
    assert_eq!(cpp.0, rust.0, "the panels differ");
    assert_eq!(cpp.1, rust.1, "the inspectors differ");
    assert_eq!(cpp.2.len(), rust.2.len(), "the gizmos differ");
    for (c, r) in cpp.2.iter().zip(&rust.2) {
        for (a, b) in c.from.iter().chain(&c.to).zip(r.from.iter().chain(&r.to)) {
            assert!((a - b).abs() < 1e-4, "{c:?} against {r:?}");
        }
        assert_eq!(c.rgba, r.rgba);
    }
    exercise(&first, &second, project_named("extensions_cpp"));
}

/// What an extension shows for the spawner, selected: its panel, its inspector and its gizmo.
fn snapshot(
    library: &Path,
    dir: PathBuf,
) -> (
    Vec<Widget>,
    Vec<Widget>,
    Vec<ackee_editor_core::extensions::GizmoLine>,
) {
    let installed = dir.join(library_name("level_tools"));
    std::fs::copy(library, &installed).unwrap();
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    editor.load_extension(&installed).unwrap();
    editor.select(Some(find(&editor, "Spawner")));
    let panel = editor.extension_panel("Level Tools").unwrap();
    let inspector = editor
        .extension_inspectors(find(&editor, "Spawner"))
        .remove(0)
        .2;
    let gizmos = editor.extension_gizmos();
    (panel, inspector, gizmos)
}

fn exercise(first: &Path, second: &Path, dir: PathBuf) {
    let library = dir.join(library_name("level_tools"));
    install(first, &library);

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
    assert_eq!(
        editor.extension_menu_items(),
        ["Level/Reset spawner", "Level/Grow spawner"]
    );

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

    // The editor's actions (Phase 84c, `run_action`): the count and the radius grown as one
    // undo step, what the editor answered logged, an action it has not got refused.
    assert!(editor.run_extension_menu_item("Level/Grow spawner"));
    assert_eq!(count(&editor), 10.0);
    let log = editor.take_extension_log();
    assert_eq!(log.len(), 3, "{log:?}");
    assert_eq!(log[0], r#"{"open":true}"#);
    // The history already keeps edits to one component in a row as one step.
    assert_eq!(log[1], r#"{"steps":1,"undo":"Grow spawner"}"#);
    assert!(
        log[2].starts_with(r#"{"error":"`batch.shuffle` is not an action"#),
        "{log:?}"
    );
    editor.undo().unwrap();
    assert_eq!(count(&editor), 1.0, "one undo takes both back");

    // A new build reloads in place: the panel is still there, with the new heading.
    install(second, &library);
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
