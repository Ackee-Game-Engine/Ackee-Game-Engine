//! Phase 63b: the editor's VAT tool. An entity is made a crowd of the playground's robot: the
//! tool writes a VAT source beside the scene, bakes it once to say what it makes (every vertex
//! at every frame of the clips asked for), and gives the entity a crowd section in one
//! undoable edit. A clip the model does not have is refused, and nothing is left behind.

use std::path::PathBuf;

use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::scene::render_extras::VatClipDesc;

const LEVEL: &str = r#"(entities: [
    (name: Some("Spectators"), transform: (translation: (0.0, 0.0, -4.0))),
])"#;

fn dir() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = root.join("target/ackee-test-scratch/vat_tool");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    std::fs::copy(
        root.join("samples/ragdoll_playground_assets/models/robot.gltf"),
        dir.join("models/robot.gltf"),
    )
    .unwrap();
    dir
}

fn spectators(editor: &Editor) -> Entity {
    editor
        .hierarchy()
        .iter()
        .find(|row| row.label == "Spectators")
        .map(|row| row.entity)
        .expect("the spectators")
}

#[test]
fn the_vat_tool_makes_an_entity_a_crowd() {
    let dir = dir();
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let clips = vec![
        VatClipDesc {
            name: "Wave".into(),
            fps: 20.0,
        },
        VatClipDesc {
            name: "Idle".into(),
            fps: 10.0,
        },
    ];
    let preview = editor
        .bake_vat(spectators(&editor), "models/robot.gltf", clips)
        .unwrap();
    assert_eq!(preview.asset, "crowds/spectators.vat.ron");
    assert_eq!(preview.vertices, 432);
    assert_eq!(
        preview
            .clips
            .iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>(),
        ["Wave", "Idle"]
    );
    let frames: u32 = preview.clips.iter().map(|(_, f)| f).sum();
    assert_eq!(frames, preview.frames);
    assert_eq!(
        u64::from(preview.texture.0) * u64::from(preview.texture.1),
        (u64::from(preview.vertices) * u64::from(preview.frames)).div_ceil(4096) * 4096
    );
    assert!(dir.join(&preview.asset).exists());
    let section = editor
        .description(spectators(&editor))
        .unwrap()
        .vat_crowd
        .unwrap();
    assert_eq!(section.vat, preview.asset);
    assert_eq!(section.instances.len(), 1, "one member to start with");
    // One undo takes it back.
    editor.undo().unwrap();
    assert!(
        editor
            .description(spectators(&editor))
            .unwrap()
            .vat_crowd
            .is_none()
    );
    // A clip the robot does not have is refused, and its source is not left behind.
    let error = editor
        .bake_vat(
            spectators(&editor),
            "models/robot.gltf",
            vec![VatClipDesc {
                name: "Moonwalk".into(),
                fps: 30.0,
            }],
        )
        .unwrap_err();
    assert!(error.contains("Moonwalk"), "{error}");
    assert!(!dir.join("crowds/spectators.vat.ron").exists());
}
