//! The project's graphics switches, through the editor: set, they are in `ackee.toml` under
//! `[graphics]` with the rest of the file as it was, and an editor opened on the project
//! again has them.

use std::path::PathBuf;

use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::World;
use ackee_project::graphics::GraphicsSection;

fn project(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("ackee.toml"),
        "# The game.\n[project]\nname = \"switches\"\nlanguage = \"rust\"\n\n\
         [window]\nwidth = 1280\nheight = 720\n",
    )
    .unwrap();
    dir
}

fn open(dir: &std::path::Path) -> Editor {
    Editor::new(
        World::new(),
        EditorOptions {
            project: Some(dir.to_path_buf()),
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn the_switches_are_saved_with_the_project_and_read_back() {
    let dir = project("graphics_switches");
    let mut editor = open(&dir);
    assert!(editor.graphics().is_empty(), "a project sets none to begin");

    let chosen = GraphicsSection::parse_arg("balanced,dynamic_gi=on").unwrap();
    editor.set_graphics(chosen.clone()).unwrap();
    assert_eq!(editor.graphics(), &chosen);
    let text = std::fs::read_to_string(dir.join("ackee.toml")).unwrap();
    assert!(text.starts_with("# The game.\n"), "{text}");
    assert!(text.contains("[graphics]"), "{text}");
    assert!(text.contains("anti_aliasing = \"taa\""), "{text}");
    assert!(text.contains("dynamic_gi = true"), "{text}");
    assert!(text.contains("ray_traced_reflections = false"), "{text}");
    assert!(text.contains("width = 1280"), "the rest is kept: {text}");

    // Opened again, the project has them.
    drop(editor);
    let mut editor = open(&dir);
    assert_eq!(editor.graphics(), &chosen);

    // One switch handed back to the scenes leaves the file; all of them, and the table goes.
    let mut fewer = chosen.clone();
    fewer.set("dynamic_gi", None).unwrap();
    editor.set_graphics(fewer).unwrap();
    let text = std::fs::read_to_string(dir.join("ackee.toml")).unwrap();
    assert!(!text.contains("dynamic_gi"), "{text}");
    editor.set_graphics(GraphicsSection::default()).unwrap();
    let text = std::fs::read_to_string(dir.join("ackee.toml")).unwrap();
    assert!(!text.contains("[graphics]"), "{text}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn without_a_project_the_switches_last_the_session() {
    let mut editor = Editor::new(World::new(), EditorOptions::default()).unwrap();
    let chosen = GraphicsSection::parse_arg("performance").unwrap();
    editor.set_graphics(chosen.clone()).unwrap();
    assert_eq!(editor.graphics(), &chosen);
}
