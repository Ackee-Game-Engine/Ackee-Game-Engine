//! Ragdoll authoring on the demo robot: the skeleton view, generating the asset file, editing
//! it with undo, gizmos, the sandbox preview, and saving.

use std::path::{Path, PathBuf};

use ackee_editor_core::gizmos::GizmoShape;
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::ragdoll::{RagdollAsset, RagdollShape};
use ackee_engine::scene::format::RagdollModeDesc;

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A private directory with the demo's robot model and a scene using it.
fn stage(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::copy(
        root().join("samples/demo_assets/models/robot.gltf"),
        dir.join("models/robot.gltf"),
    )
    .unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (name: Some("Robot"), transform: (translation: (0.0, 0.9, 0.0)), mesh: Some(Gltf("models/robot.gltf")), ragdoll: Some((mode: Dynamic))),
    (name: Some("Crate"), mesh: Some(Cube)),
])"#,
    )
    .unwrap();
    dir
}

fn open(dir: &Path) -> Editor {
    Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap()
}

fn find(editor: &Editor, name: &str) -> Entity {
    editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == name)
        .unwrap_or_else(|| panic!("no entity named {name}"))
        .entity
}

#[test]
fn skeleton_view_generation_editing_undo_and_save() {
    let dir = stage("ragdoll_authoring");
    let mut editor = open(&dir);
    // Edits that change more than a transform respawn the entity, so look it up each time.
    let robot = |editor: &Editor| find(editor, "Robot");
    let crate_entity = find(&editor, "Crate");

    // The skeleton, parents first, every joint with a generated bone.
    let joints = editor.skeleton_view(robot(&editor));
    assert_eq!(joints.len(), 11);
    assert_eq!(joints[0].name, "hips");
    assert_eq!(joints[0].depth, 0);
    let shin = joints.iter().find(|j| j.name == "shin.L").unwrap();
    assert_eq!(shin.depth, 2);
    assert!(joints.iter().all(|j| j.bone.is_some()));
    assert!(editor.skeleton_view(crate_entity).is_empty());
    assert!(editor.ragdoll_asset(crate_entity).is_err());
    assert_eq!(editor.ragdoll_asset_path(robot(&editor)), None);
    assert!(
        editor.edit_ragdoll(robot(&editor), "x", |_| {}).is_err(),
        "no file to edit yet"
    );

    // Generate: a file next to the model, named by the entity, one undo step.
    let path = editor.generate_ragdoll(robot(&editor)).unwrap();
    assert_eq!(path, PathBuf::from("models/robot.ragdoll.ron"));
    assert!(dir.join(&path).is_file());
    assert_eq!(
        editor.ragdoll_asset_path(robot(&editor)).as_deref(),
        Some(Path::new("models/robot.ragdoll.ron"))
    );
    let generated = editor.ragdoll_asset(robot(&editor)).unwrap();
    assert_eq!(generated.bones.len(), 11);
    assert!(
        generated
            .bones
            .iter()
            .any(|b| b.bone == "head" && matches!(b.shape, RagdollShape::Sphere { .. }))
    );
    assert_eq!(editor.history().undo_label(), Some("Generate ragdoll"));
    editor.undo().unwrap();
    assert!(!dir.join(&path).exists(), "undo removes the file");
    assert_eq!(editor.ragdoll_asset_path(robot(&editor)), None);
    editor.redo().unwrap();
    assert!(dir.join(&path).is_file());

    // Edit a bone with undo; a bad edit is refused and changes nothing.
    let before = std::fs::read_to_string(dir.join(&path)).unwrap();
    editor
        .edit_ragdoll(robot(&editor), "Head radius", |asset| {
            let head = asset.bones.iter_mut().find(|b| b.bone == "head").unwrap();
            head.shape = RagdollShape::Sphere { radius: 0.2 };
        })
        .unwrap();
    let after = std::fs::read_to_string(dir.join(&path)).unwrap();
    assert_ne!(before, after);
    let edited = RagdollAsset::parse(&after, &path).unwrap();
    assert_eq!(
        edited.bone("head").unwrap().shape,
        RagdollShape::Sphere { radius: 0.2 }
    );
    assert!(
        editor
            .edit_ragdoll(robot(&editor), "Bad", |asset| asset.bones[0].bone =
                "tail".into())
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(dir.join(&path)).unwrap(), after);
    editor.undo().unwrap();
    assert_eq!(std::fs::read_to_string(dir.join(&path)).unwrap(), before);
    editor.redo().unwrap();
    assert_eq!(std::fs::read_to_string(dir.join(&path)).unwrap(), after);

    // Gizmos: bone shapes and joint limits at the rest pose, above the floor.
    let lines = editor.ragdoll_lines(robot(&editor));
    assert!(lines.iter().any(|l| l.shape == GizmoShape::RagdollBone));
    assert!(lines.iter().any(|l| l.shape == GizmoShape::RagdollLimit));
    assert!(
        lines.iter().all(|l| l.from.y > -0.1 && l.from.y < 2.5),
        "around the robot"
    );
    assert!(editor.ragdoll_lines(crate_entity).is_empty());

    // A loose preview falls onto the floor; the entity itself doesn't move.
    let poses = editor.ragdoll_preview(robot(&editor), 2.0).unwrap();
    assert_eq!(poses.len(), 11);
    let hips = poses[0].0;
    assert!(hips.y < 0.6 && hips.y > -0.1, "fell: {hips}");
    assert!(poses.iter().all(|(p, r)| p.is_finite() && r.is_finite()));
    assert_eq!(editor.transform(robot(&editor)).unwrap().translation.y, 0.9);
    let standing = editor.ragdoll_preview(robot(&editor), 1.0 / 60.0).unwrap();
    assert!(
        (standing[0].0.y - 0.9).abs() < 0.05,
        "one step: no time to fall: {}",
        standing[0].0
    );

    // The mode is scene data, edited like any component; saving keeps everything.
    editor
        .modify(robot(&editor), "Mode", None, |d| {
            d.ragdoll.as_mut().unwrap().mode = RagdollModeDesc::Powered;
            d.ragdoll.as_mut().unwrap().strength = 0.5;
        })
        .unwrap();
    editor.save().unwrap();
    let reopened = open(&dir);
    let robot = find(&reopened, "Robot");
    let desc = reopened.description(robot).unwrap().ragdoll.unwrap();
    assert_eq!(desc.asset.as_deref(), Some("models/robot.ragdoll.ron"));
    assert_eq!(desc.mode, RagdollModeDesc::Powered);
    assert_eq!(desc.strength, 0.5);
}
