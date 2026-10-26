//! Phase 52h and 52b in the editor: a water body's outline handles are dragged in the viewport
//! and its flow is painted with a brush, each drag one undo step, the body's file and the world
//! following.

use std::path::PathBuf;

use ackee_editor_core::picking::Ray;
use ackee_editor_core::water::{FlowBrush, handles, move_handle};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::water_core::presets::preset;
use ackee_engine::water_core::{Shape, WaterBody};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn editor(name: &str) -> (PathBuf, Editor) {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(name: Some("Camera"), camera: Some(()))])"#,
    )
    .unwrap();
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

/// A ray straight down onto `(x, z)` from high above.
fn down(x: f32, z: f32) -> Ray {
    Ray {
        origin: Vec3::new(x, 100.0, z),
        direction: Vec3::new(0.0, -1.0, 0.0),
    }
}

fn steps(editor: &Editor) -> usize {
    editor.history().undo_labels().count()
}

fn file(dir: &std::path::Path, name: &str) -> WaterBody {
    WaterBody::parse(&std::fs::read_to_string(dir.join(format!("water/{name}.water.ron"))).unwrap())
        .unwrap()
}

fn lake(editor: &mut Editor, at: Vec3) -> Entity {
    let body = WaterBody {
        level: 2.0,
        ..preset(
            "calm_lake",
            Shape::Lake {
                shore: vec![[-10.0, -10.0], [10.0, -10.0], [10.0, 10.0], [-10.0, 10.0]],
            },
        )
        .unwrap()
    };
    let entity = editor.create_water("pond", &body, at).unwrap();
    editor.end_interaction();
    entity
}

#[test]
fn dragging_a_shore_handle_moves_the_shore_in_one_undo_step() {
    let (dir, mut editor) = editor("water_handles");
    let entity = lake(&mut editor, Vec3::new(100.0, 5.0, 0.0));
    // The handles stand where the shore's points are, at the lake's level, in the world.
    let world = editor.water_handles(entity);
    assert_eq!(world.len(), 4);
    assert_eq!(world[1], Vec3::new(110.0, 7.0, -10.0));
    let before = steps(&editor);

    // A drag: the pointer moves over several frames, then lets go.
    for k in 1..=5 {
        let x = 110.0 + k as f32;
        editor
            .drag_water_handle(entity, 1, &down(x, -12.0))
            .unwrap();
    }
    editor.end_interaction();
    assert_eq!(steps(&editor), before + 1, "a drag is one undo step");
    let moved = file(&dir, "pond");
    let Shape::Lake { shore } = &moved.shape else {
        panic!("still a lake")
    };
    assert_eq!(
        shore[1],
        [15.0, -12.0],
        "the point is where the pointer let go"
    );
    assert_eq!(shore[0], [-10.0, -10.0], "the other points stay");
    // The world follows the file.
    assert_eq!(editor.water_body(entity).unwrap().1, moved);
    assert_eq!(
        editor.water_handles(entity)[1],
        Vec3::new(115.0, 7.0, -12.0)
    );

    // Undo puts the shore back, and redo moves it again.
    editor.undo().unwrap();
    let Shape::Lake { shore } = file(&dir, "pond").shape else {
        panic!()
    };
    assert_eq!(shore[1], [10.0, -10.0]);
    assert_eq!(
        editor.water_body(entity).unwrap().1.shape,
        Shape::Lake { shore }
    );
    editor.redo().unwrap();
    assert_eq!(file(&dir, "pond"), moved);

    // A second drag is a second step.
    editor
        .drag_water_handle(entity, 3, &down(90.0, 14.0))
        .unwrap();
    editor.end_interaction();
    assert_eq!(steps(&editor), before + 2);

    // A handle the body does not have, and a ray that never meets the level, are refused.
    assert!(
        editor
            .drag_water_handle(entity, 9, &down(0.0, 0.0))
            .is_err()
    );
    let up = Ray {
        origin: Vec3::new(0.0, 100.0, 0.0),
        direction: Vec3::Y,
    };
    assert!(editor.drag_water_handle(entity, 0, &up).is_err());
}

#[test]
fn every_shape_has_its_handles() {
    let river = WaterBody {
        shape: Shape::River {
            points: vec![[0.0, 3.0, 0.0], [20.0, 2.0, 0.0], [40.0, 1.0, 5.0]],
            width: 6.0,
        },
        ..preset("mountain_stream", Shape::Ocean).unwrap()
    };
    assert_eq!(handles(&river)[1], Vec3::new(20.0, 2.0, 0.0));
    // A river's point keeps its level as it moves.
    let moved = move_handle(&river, 1, 22.0, -3.0).unwrap();
    let Shape::River { points, .. } = &moved.shape else {
        panic!()
    };
    assert_eq!(points[1], [22.0, 2.0, -3.0]);
    // A pool's corners stay its least and greatest when one is dragged past the other.
    let pool = WaterBody {
        shape: Shape::Custom {
            min: [0.0, 0.0],
            max: [10.0, 4.0],
        },
        ..preset("calm_lake", Shape::Ocean).unwrap()
    };
    assert_eq!(handles(&pool).len(), 2);
    let crossed = move_handle(&pool, 1, -2.0, 6.0).unwrap();
    assert_eq!(
        crossed.shape,
        Shape::Custom {
            min: [-2.0, 0.0],
            max: [0.0, 6.0]
        }
    );
    // An ocean has no outline to drag.
    let ocean = preset("open_ocean", Shape::Ocean).unwrap();
    assert!(handles(&ocean).is_empty());
    assert!(move_handle(&ocean, 0, 1.0, 1.0).is_none());
    assert!(move_handle(&river, 3, 1.0, 1.0).is_none());
}

#[test]
fn painting_flow_turns_a_river_in_one_undo_step() {
    let (dir, mut editor) = editor("water_flow");
    let river = WaterBody {
        shape: Shape::River {
            points: vec![[0.0, 1.0, 0.0], [60.0, 1.0, 0.0]],
            width: 12.0,
        },
        ..preset("mountain_stream", Shape::Ocean).unwrap()
    };
    let entity = editor
        .create_water("stream", &river, Vec3::new(0.0, 4.0, 0.0))
        .unwrap();
    editor.end_interaction();
    let before = steps(&editor);
    let spline = river.flow(30.0, 0.0);
    assert!(spline[0] > 2.0 && spline[1] == 0.0, "{spline:?}");

    // The pointer meets the river's surface at its level.
    let hit = editor.water_surface_hit(entity, &down(30.0, 0.0)).unwrap();
    assert_eq!(hit, Vec3::new(30.0, 5.0, 0.0));

    // A stroke across the river toward +Z, over several frames.
    let brush = FlowBrush {
        radius: 5.0,
        speed: 1.0,
        strength: 0.6,
        ..Default::default()
    };
    let mut last = editor.water_surface_hit(entity, &down(30.0, -4.0)).unwrap();
    for k in 1..=8 {
        let to = editor
            .water_surface_hit(entity, &down(30.0, -4.0 + k as f32))
            .unwrap();
        editor.paint_water_flow(entity, last, to, &brush).unwrap();
        last = to;
    }
    editor.end_interaction();
    assert_eq!(steps(&editor), before + 1, "a stroke is one undo step");

    // The painting is in the file and turns the flow across the river there.
    let painted = file(&dir, "stream");
    let map = painted.flow_map.as_ref().expect("a flow map");
    assert!(!map.cells.is_empty());
    let turned = painted.flow(30.0, 0.0);
    assert!(turned[1] > 0.5 && turned[0] < spline[0] * 0.5, "{turned:?}");
    // Upstream, far from the stroke, the spline's flow stands.
    assert_eq!(painted.flow(5.0, 0.0), river.flow(5.0, 0.0));
    assert_eq!(editor.water_body(entity).unwrap().1, painted);

    // The eraser wipes it back.
    let eraser = FlowBrush {
        radius: 20.0,
        strength: 1.0,
        erase: true,
        ..Default::default()
    };
    for _ in 0..20 {
        editor.paint_water_flow(entity, hit, hit, &eraser).unwrap();
    }
    editor.end_interaction();
    assert!(file(&dir, "stream").flow_map.is_none());

    // Undo brings the painting back; undo again leaves the river as it was made.
    editor.undo().unwrap();
    assert_eq!(file(&dir, "stream"), painted);
    editor.undo().unwrap();
    assert_eq!(file(&dir, "stream"), river);
}
