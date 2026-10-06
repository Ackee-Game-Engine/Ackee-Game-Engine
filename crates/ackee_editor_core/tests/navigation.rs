//! Navigation in the editor: the bake button's work, its file, its gizmos and its queries.

use std::path::PathBuf;

use ackee_editor_core::gizmos::GizmoShape;
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::World;
use ackee_engine::scene::Name;

const LEVEL: &str = r#"(
    environment: (navigation: Some((agents: [(name: "human"), (name: "wisp", radius: 0.3, fly: true)], tile_size: 32))),
    entities: [
        (name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (12.0, 0.5, 12.0))))),
        (name: Some("Wall"), transform: (translation: (0.0, 1.5, -2.0)), collider: Some((shape: Cuboid(half_extents: (0.25, 1.5, 8.0))))),
        (name: Some("Deck"), transform: (translation: (7.0, 2.85, 7.0)), collider: Some((shape: Cuboid(half_extents: (2.0, 0.15, 2.0))))),
        (name: Some("Ladder"), transform: (translation: (4.3, 0.0, 7.0)), nav_link: Some((end: (1.4, 3.0, 0.0), kind: Ladder, bidirectional: true))),
        (name: Some("Pond"), transform: (translation: (-6.0, 0.0, 6.0)), nav_area: Some((area: "walkable", size: (3.0, 2.0, 3.0)))),
    ],
)"#;

fn scratch() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/editor_core/navigation");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    dir
}

fn find(editor: &Editor, name: &str) -> ackee_engine::ecs::Entity {
    editor
        .world()
        .query_ref::<(ackee_engine::ecs::Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap()
}

#[test]
fn the_editor_bakes_the_players_bytes_and_answers_queries() {
    let dir = scratch();
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        editor.navigation().is_none(),
        "nothing is baked by opening a scene"
    );
    let summary = editor.bake_navigation().unwrap();
    assert_eq!(summary.agents[0].0, "human");
    assert!(summary.agents[0].1 > 0);
    assert!(
        summary
            .file
            .as_ref()
            .is_some_and(|f| f.ends_with("level.nav")),
        "{summary:?}"
    );
    let written = std::fs::read(dir.join("level.nav")).unwrap();
    assert_eq!(written.len(), summary.bytes);

    // What the player (and the cook) would bake from the same file.
    let scene =
        ackee_engine::scene::format::SceneFile::parse(LEVEL, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(ackee_engine::navigation::DeferNavigation);
    ackee_engine::game::spawn_scene(&mut world, &scene, &dir).unwrap();
    let (_, data) = ackee_engine::navigation::bake_world(
        &mut world,
        scene.environment.navigation.as_ref().unwrap(),
    );
    assert_eq!(ackee_engine::nav::format::write(&data), written);

    // Queries answer from the bake, and name the agent types there are.
    let path = editor
        .nav_path(
            "human",
            Vec3::new(-6.0, 0.0, -6.0),
            Vec3::new(7.5, 3.0, 7.0),
        )
        .unwrap()
        .unwrap();
    assert!(!path.partial);
    let height = editor
        .nav_height("human", Vec3::new(7.0, 3.3, 7.0))
        .unwrap()
        .unwrap();
    assert!((height - 3.0).abs() < 0.25, "{height}");
    let error = editor.nav_path("giant", Vec3::ZERO, Vec3::X).unwrap_err();
    assert!(error.contains("no agent type `giant`"), "{error}");

    // Links and areas have gizmos.
    let ladder = editor.gizmo_lines(find(&editor, "Ladder"));
    assert!(!ladder.is_empty() && ladder.iter().all(|l| l.shape == GizmoShape::NavLink));
    let pond = editor.gizmo_lines(find(&editor, "Pond"));
    assert_eq!(pond.len(), 12);
    assert!(pond.iter().all(|l| l.shape == GizmoShape::NavArea));
}

#[test]
fn a_scene_without_the_section_cannot_be_baked() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/editor_core/navigation_none");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), "(entities: [])").unwrap();
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap();
    let error = editor.bake_navigation().unwrap_err();
    assert!(error.contains("no navigation section"), "{error}");
}
