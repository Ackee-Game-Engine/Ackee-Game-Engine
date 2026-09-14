//! Physics tools while editing: collider and joint gizmos, and simulating the selection.

use std::path::PathBuf;

use ackee_editor_core::gizmos::GizmoShape;
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::{Entity, World};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn find(editor: &Editor, name: &str) -> Entity {
    editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == name)
        .unwrap_or_else(|| panic!("no entity named {name}"))
        .entity
}

const SCENE: &str = r#"(entities: [
    (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (name: Some("Crate"), transform: (translation: (0.0, 3.0, 0.0)), rigid_body: Some(()), collider: Some((shape: Cuboid(half_extents: (0.5, 0.5, 0.5))))),
    (name: Some("Ball"), transform: (translation: (4.0, 3.0, 0.0)), rigid_body: Some(()), collider: Some((shape: Ball(radius: 0.4)))),
    (name: Some("Door"), transform: (translation: (8.0, 1.0, 0.0)), rigid_body: Some(()), collider: Some((shape: Cuboid(half_extents: (0.5, 1.0, 0.05)))),
     joint: Some((kind: Revolute(limits: Some((-90.0, 0.0))), anchor: (-0.5, 0.0, 0.0), axis: (0.0, 1.0, 0.0)))),
    (name: Some("Post"), transform: (translation: (12.0, 1.0, 0.0)), collider: Some((shape: Capsule(half_height: 0.5, radius: 0.2)))),
])"#;

fn open(name: &str) -> Editor {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), SCENE).unwrap();
    Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn colliders_and_joints_have_gizmos() {
    let editor = open("physics_gizmos");
    let crate_lines = editor.gizmo_lines(find(&editor, "Crate"));
    assert_eq!(crate_lines.len(), 12);
    assert!(crate_lines.iter().all(|l| l.shape == GizmoShape::Collider));
    assert!(
        crate_lines
            .iter()
            .all(|l| (l.from - Vec3::new(0.0, 3.0, 0.0)).abs() == Vec3::splat(0.5))
    );
    let post = editor.gizmo_lines(find(&editor, "Post"));
    assert!(!post.is_empty() && post.iter().all(|l| l.shape == GizmoShape::Collider));
    assert!(post.iter().all(|l| (l.from.y - 1.0).abs() <= 0.7 + 1e-5));

    let door = editor.gizmo_lines(find(&editor, "Door"));
    assert!(door.iter().any(|l| l.shape == GizmoShape::Collider));
    let anchors: Vec<_> = door
        .iter()
        .filter(|l| l.shape == GizmoShape::JointAnchor)
        .collect();
    assert_eq!(anchors.len(), 4);
    let hinge = Vec3::new(7.5, 1.0, 0.0);
    assert!(anchors.iter().all(|l| l.from.distance(hinge) < 0.3));
    let limits: Vec<_> = door
        .iter()
        .filter(|l| l.shape == GizmoShape::JointLimit)
        .collect();
    assert!(!limits.is_empty(), "a quarter arc about the hinge");
    assert!(limits.iter().all(|l| (l.from.y - 1.0).abs() < 1e-4));
    // The arc spans 90°: its end points are a quarter turn apart around the hinge.
    let ends: Vec<Vec3> = limits
        .iter()
        .filter(|l| l.from.distance(hinge) < 1e-4)
        .map(|l| l.to - hinge)
        .collect();
    assert_eq!(ends.len(), 2);
    assert!((ends[0].angle_between(ends[1]).to_degrees() - 90.0).abs() < 0.5);

    assert!(
        editor
            .gizmo_lines(find(&editor, "Floor"))
            .iter()
            .all(|l| l.shape == GizmoShape::Collider)
    );
}

#[test]
fn simulate_selection_drops_the_selected_bodies_with_undo() {
    let mut editor = open("simulate_selection");
    let crate_entity = find(&editor, "Crate");
    let ball = find(&editor, "Ball");
    assert!(editor.simulate_selection(1.0).is_err(), "nothing selected");

    editor.select(Some(crate_entity));
    let moved = editor.simulate_selection(2.0).unwrap();
    assert_eq!(moved, 1);
    let landed = editor.transform(crate_entity).unwrap().translation;
    assert!((landed.y - 0.5).abs() < 0.02, "on the floor: {landed}");
    assert!(
        landed.x.abs() < 0.05 && landed.z.abs() < 0.05,
        "stayed put: {landed}"
    );
    assert_eq!(
        editor.transform(ball).unwrap().translation.y,
        3.0,
        "the unselected ball stayed put"
    );
    assert!(editor.is_dirty());
    assert_eq!(editor.history().undo_label(), Some("Simulate selection"));

    editor.undo().unwrap();
    assert_eq!(editor.transform(crate_entity).unwrap().translation.y, 3.0);
    editor.redo().unwrap();
    assert!((editor.transform(crate_entity).unwrap().translation.y - 0.5).abs() < 0.02);
    // The document has the change: saving keeps it.
    let saved = editor.document();
    let crate_desc = saved
        .entities
        .iter()
        .find(|e| e.name.as_deref() == Some("Crate"))
        .unwrap();
    assert!((crate_desc.transform.translation[1] - 0.5).abs() < 0.02);

    // Already resting: nothing to move.
    assert_eq!(editor.simulate_selection(0.5).unwrap(), 0);
}
