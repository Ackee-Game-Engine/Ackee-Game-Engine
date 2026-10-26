//! The `water.*` tools (Phase 52h): a body of water made from a preset and a shape, and changed
//! value by value, each as undo steps, the body's file and the world following.

mod support;

use ackee_engine::water_core::{Shape, WaterBody};
use serde_json::json;
use support::{failed, harness, ok};

fn body(dir: &std::path::Path, name: &str) -> WaterBody {
    let text = std::fs::read_to_string(dir.join(format!("assets/water/{name}.water.ron")))
        .unwrap_or_else(|e| panic!("water/{name}.water.ron: {e}"));
    WaterBody::parse(&text).unwrap()
}

fn steps(harness: &mut ackee_mcp::testing::Harness) -> usize {
    let result = harness.call("scene.history", json!({}));
    ok(&result)["stack"].as_array().expect("a stack").len()
}

#[test]
fn water_create_writes_a_body_from_a_preset_and_places_it() {
    let (dir, session, mut harness) = harness("water_create");
    let before = steps(&mut harness);
    let result = harness.call(
        "water.create",
        json!({
            "name": "pond",
            "preset": "calm_lake",
            "shape": "lake",
            "points": [[-10.0, -8.0], [12.0, -8.0], [0.0, 14.0]],
            "level": 1.5,
            "at": [20.0, 2.0, -30.0],
        }),
    );
    let created = ok(&result);
    assert_eq!(created["asset"], "water/pond.water.ron");
    let id = created["id"].as_u64().expect("an id");

    // The file holds the preset's water in the drawn shape at the asked level.
    let pond = body(&dir, "pond");
    assert_eq!(
        pond.shape,
        Shape::Lake {
            shore: vec![[-10.0, -8.0], [12.0, -8.0], [0.0, 14.0]]
        }
    );
    assert_eq!(pond.level, 1.5);
    assert_eq!(pond.depth, 6.0, "the calm lake's depth");
    assert_eq!(pond.waves.unwrap().wind_speed, 2.5, "the calm lake's waves");

    // The entity stands where it was asked to and places that file.
    {
        let session = session.borrow();
        let editor = session.editor();
        let entity = editor.entity_with_scene_id(id).expect("the entity");
        let (asset, placed) = editor.water_body(entity).expect("a body of water");
        assert_eq!(asset, "water/pond.water.ron");
        assert_eq!(placed, pond);
        let at = editor.world_transform(entity).unwrap().translation;
        assert_eq!(at.to_array(), [20.0, 2.0, -30.0]);
    }

    // The file and the entity are undo steps: undone, both are gone.
    let after = steps(&mut harness);
    assert!(after > before, "{before} -> {after}");
    for _ in before..after {
        ok(&harness.call("scene.undo", json!({})));
    }
    assert!(!dir.join("assets/water/pond.water.ron").exists());
    assert!(session.borrow().editor().entity_with_scene_id(id).is_none());

    // Every shape: an ocean by default, a river through its points, a pool by two corners.
    let result = harness.call(
        "water.create",
        json!({ "name": "sea", "preset": "open_ocean" }),
    );
    ok(&result);
    assert_eq!(body(&dir, "sea").shape, Shape::Ocean);
    let result = harness.call(
        "water.create",
        json!({
            "name": "brook",
            "preset": "mountain_stream",
            "shape": "river",
            "points": [[0.0, 3.0, 0.0], [30.0, 2.0, 5.0]],
            "width": 5.0,
        }),
    );
    ok(&result);
    let brook = body(&dir, "brook");
    assert_eq!(
        brook.shape,
        Shape::River {
            points: vec![[0.0, 3.0, 0.0], [30.0, 2.0, 5.0]],
            width: 5.0
        }
    );
    assert_eq!(brook.flow_speed, 2.5, "the mountain stream's flow");
    let result = harness.call(
        "water.create",
        json!({ "name": "pool", "shape": "custom", "points": [[4.0, 1.0], [-2.0, 6.0]] }),
    );
    ok(&result);
    assert_eq!(
        body(&dir, "pool").shape,
        Shape::Custom {
            min: [-2.0, 1.0],
            max: [4.0, 6.0]
        }
    );
    // A whole file instead of a preset.
    let result = harness.call(
        "water.create",
        json!({
            "name": "tank",
            "text": "(shape: Custom(min: (0.0, 0.0), max: (2.0, 2.0)), level: 0.5, depth: 1.0)",
        }),
    );
    ok(&result);
    let tank = body(&dir, "tank");
    assert_eq!((tank.level, tank.depth), (0.5, 1.0));
}

#[test]
fn water_create_refuses_what_it_cannot_make() {
    let (dir, _session, mut harness) = harness("water_create_refusals");
    ok(&harness.call("water.create", json!({ "name": "pond", "shape": "ocean" })));
    let message = failed(&harness.call("water.create", json!({ "name": "pond" })));
    assert!(message.contains("already exists"), "{message}");
    let message = failed(&harness.call("water.create", json!({ "name": "sub/pond" })));
    assert!(message.contains("not a water body's name"), "{message}");
    let message = failed(&harness.call(
        "water.create",
        json!({ "name": "odd", "shape": "custom", "points": [[0.0, 0.0]] }),
    ));
    assert!(message.contains("two corners"), "{message}");
    let message = failed(&harness.call(
        "water.create",
        json!({ "name": "odd", "shape": "lake", "points": [[0.0, 0.0, 1.0]] }),
    ));
    assert!(message.contains("2 numbers"), "{message}");
    // A lake needs three points, as its file does.
    let message = failed(&harness.call(
        "water.create",
        json!({ "name": "odd", "shape": "lake", "points": [[0.0, 0.0], [1.0, 0.0]] }),
    ));
    assert!(message.contains("three points"), "{message}");
    let message = failed(&harness.call("water.create", json!({ "name": "odd", "text": "(" })));
    assert!(!message.is_empty());
    // The table lists the presets, so a name that is not one never reaches the handler.
    let answer = harness.request(
        "tools/call",
        json!({ "name": "water.create", "arguments": { "name": "odd", "preset": "lava" } }),
    );
    assert_eq!(
        answer
            .pointer("/error/code")
            .and_then(serde_json::Value::as_i64),
        Some(ackee_mcp::jsonrpc::INVALID_PARAMS),
        "{answer}"
    );
    assert!(
        answer["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("must be one of calm_lake"),
        "{answer}"
    );
    assert!(!dir_has(&dir, "odd"), "nothing was written");
}

fn dir_has(dir: &std::path::Path, name: &str) -> bool {
    dir.join(format!("assets/water/{name}.water.ron")).exists()
}

#[test]
fn water_set_changes_values_in_one_undo_step_each() {
    let (dir, session, mut harness) = harness("water_set");
    let result = harness.call(
        "water.create",
        json!({ "name": "bay", "preset": "harbour", "shape": "ocean" }),
    );
    let id = ok(&result)["id"].as_u64().unwrap();
    let made = body(&dir, "bay");
    let before = steps(&mut harness);

    let result = harness.call(
        "water.set",
        json!({
            "entity": id,
            "level": -0.5,
            "depth": 12.0,
            "wind_speed": 9.0,
            "wind_direction": 45.0,
            "choppiness": 1.7,
        }),
    );
    let answer = ok(&result);
    assert_eq!(answer["entity"], id);
    let set = body(&dir, "bay");
    assert_eq!(
        WaterBody::parse(answer["body"].as_str().unwrap()).unwrap(),
        set
    );
    assert_eq!((set.level, set.depth), (-0.5, 12.0));
    let waves = set.waves.unwrap();
    assert_eq!((waves.wind_speed, waves.direction), (9.0, 45.0));
    assert_eq!(waves.choppiness, 1.0, "choppiness is held to 0..1");
    assert_eq!(
        waves.fetch,
        made.waves.unwrap().fetch,
        "what was not given stays"
    );
    assert_eq!(steps(&mut harness), before + 1, "one undo step");
    // What floats and what is drawn follow the file.
    {
        let session = session.borrow();
        let editor = session.editor();
        let entity = editor.entity_with_scene_id(id).unwrap();
        assert_eq!(editor.water_body(entity).unwrap().1, set);
    }

    // No wind is still water.
    ok(&harness.call("water.set", json!({ "entity": id, "wind_speed": 0.0 })));
    assert!(body(&dir, "bay").waves.is_none());
    // A river's flow, and a whole file.
    ok(&harness.call("water.set", json!({ "entity": id, "flow_speed": 3.5 })));
    assert_eq!(body(&dir, "bay").flow_speed, 3.5);
    let text = "(shape: Custom(min: (0.0, 0.0), max: (5.0, 5.0)), level: 2.0)";
    ok(&harness.call("water.set", json!({ "entity": id, "text": text })));
    assert_eq!(body(&dir, "bay"), WaterBody::parse(text).unwrap());
    assert_eq!(steps(&mut harness), before + 4);

    // Undone step by step, back to the body it was made as.
    for _ in 0..4 {
        ok(&harness.call("scene.undo", json!({})));
    }
    assert_eq!(body(&dir, "bay"), made);

    // An entity that is not there, or not water, is refused.
    let message = failed(&harness.call("water.set", json!({ "entity": 999_999, "level": 1.0 })));
    assert!(message.contains("no entity"), "{message}");
    let camera = {
        let session = session.borrow();
        let editor = session.editor();
        editor
            .hierarchy()
            .into_iter()
            .filter_map(|row| editor.scene_id(row.entity))
            .find(|&other| other != id)
            .expect("another entity")
    };
    let message = failed(&harness.call("water.set", json!({ "entity": camera, "level": 1.0 })));
    assert!(message.contains("not a body of water"), "{message}");
    let message = failed(&harness.call("water.set", json!({ "entity": id, "text": "(" })));
    assert!(!message.is_empty());
}
