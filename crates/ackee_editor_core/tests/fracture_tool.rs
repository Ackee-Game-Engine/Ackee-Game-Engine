//! Phase 62a: the editor's fracture tool. A wall with a box collider is fractured: the tool
//! writes a fracture asset beside the scene, breaks it once to say what it makes (pieces whose
//! volumes add up to the wall's), makes the wall an anchored destructible with it in one
//! undoable edit, and the same seed gives the same asset again.

use std::path::PathBuf;

use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::scene::destruction::{FractureSettings, Pattern};

const LEVEL: &str = r#"(entities: [
    (name: Some("Wall"), transform: (translation: (0.0, 1.5, 0.0)), mesh: Some(Cube),
     rigid_body: Some((kind: Fixed)),
     collider: Some((shape: Cuboid(half_extents: (2.0, 1.5, 0.15))))),
])"#;

fn dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/fracture_tool");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    dir
}

fn wall(editor: &Editor) -> Entity {
    editor
        .hierarchy()
        .iter()
        .find(|row| row.label == "Wall")
        .map(|row| row.entity)
        .expect("the wall")
}

#[test]
fn the_fracture_tool_makes_a_wall_destructible() {
    let dir = dir();
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let entity = wall(&editor);
    let settings = FractureSettings {
        pattern: Pattern::Voronoi { pieces: 12 },
        seed: 4,
        ..Default::default()
    };
    let preview = editor.fracture(entity, settings.clone()).unwrap();
    assert_eq!(preview.asset, "fractures/wall.fracture.ron");
    assert_eq!(preview.pieces, 12);
    assert!(preview.connections > 11);
    assert!((preview.pieces_volume - preview.volume).abs() < preview.volume * 1e-4);
    let written = std::fs::read_to_string(dir.join(&preview.asset)).unwrap();
    let section = editor
        .description(wall(&editor))
        .unwrap()
        .destructible
        .unwrap();
    assert_eq!(section.fracture, preview.asset);
    assert!(section.anchored, "a fixed body stands as an anchored wall");
    // One undo takes it back.
    editor.undo().unwrap();
    assert!(
        editor
            .description(wall(&editor))
            .unwrap()
            .destructible
            .is_none()
    );
    // The same seed writes the same asset.
    editor.fracture(wall(&editor), settings).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join(&preview.asset)).unwrap(),
        written
    );
}
