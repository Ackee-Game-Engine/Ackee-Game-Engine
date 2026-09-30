//! The `rooms.*` tools: rooms and portals laid out with the scene tools as a level builder
//! does, read back as the renderer joins them, looked through from a doorway and from outside,
//! and a group fitted with the room it holds, in one scripted session on the demo level.

mod support;

use serde_json::{Value, json};
use support::{failed, harness, ok};

fn create(
    harness: &mut ackee_mcp::testing::Harness,
    preset: &str,
    name: &str,
    at: [f64; 3],
) -> i64 {
    let result = harness.call(
        "scene.create",
        json!({ "preset": preset, "name": name, "position": at }),
    );
    ok(&result)["id"].as_i64().unwrap()
}

fn ids(value: &Value) -> Vec<i64> {
    value
        .as_array()
        .expect("a list of ids")
        .iter()
        .map(|id| id.as_i64().unwrap())
        .collect()
}

#[test]
fn a_session_lays_out_rooms_and_portals_and_sees_through_them() {
    let (_dir, _session, mut harness) = harness("rooms_session");

    // Nothing yet.
    let empty = ok(&harness.call("rooms.layout", json!({}))).clone();
    assert_eq!(empty["rooms"], json!([]));

    // Two rooms 6 m wide along x, a wall between them at x = 3.1 far from the yard's walls.
    let hall = create(&mut harness, "Room", "Hall", [0.0, 21.5, 0.0]);
    let kitchen = create(&mut harness, "Room", "Kitchen", [6.2, 21.5, 0.0]);
    for room in [hall, kitchen] {
        ok(&harness.call(
            "scene.set_section",
            json!({ "entity": room, "section": "room",
                    "value": { "half_extents": [3.0, 1.5, 3.0] } }),
        ));
    }
    // A door in the wall, facing +x, shut; a window out of the kitchen.
    let door = create(&mut harness, "Portal", "Door", [3.1, 21.05, 0.0]);
    let window = create(&mut harness, "Portal", "Window", [9.3, 21.5, 0.0]);
    for portal in [door, window] {
        ok(&harness.call(
            "scene.set_transform",
            json!({ "entity": portal, "rotation": [0.0, 90.0, 0.0] }),
        ));
    }
    ok(&harness.call(
        "scene.set_section",
        json!({ "entity": door, "section": "portal", "value": { "open": false },
                "merge": true }),
    ));

    let layout = ok(&harness.call("rooms.layout", json!({}))).clone();
    assert_eq!(layout["rooms"].as_array().unwrap().len(), 2, "{layout}");
    let joined = |id: i64| {
        layout["portals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == json!(id))
            .cloned()
            .unwrap_or_else(|| panic!("portal {id} is joined: {layout}"))
    };
    assert_eq!(joined(door)["back"], json!(hall));
    assert_eq!(joined(door)["front"], json!(kitchen));
    assert_eq!(joined(door)["open"], json!(false));
    assert_eq!(joined(window)["back"], json!(kitchen));
    assert_eq!(joined(window)["front"], Value::Null, "the outside");
    assert_eq!(layout["unjoined"], json!([]));

    // From the hall towards the shut door: the hall alone.
    let seen = ok(&harness.call(
        "rooms.visit",
        json!({ "eye": [-2.0, 21.6, 0.0], "target": [3.0, 21.2, 0.0] }),
    ))
    .clone();
    assert_eq!(seen["camera_room"], json!(hall));
    assert_eq!(ids(&seen["reached"]), vec![hall], "{seen} {layout}");
    // Opened, the kitchen through it.
    ok(&harness.call(
        "scene.set_section",
        json!({ "entity": door, "section": "portal", "value": { "open": true },
                "merge": true }),
    ));
    let seen = ok(&harness.call(
        "rooms.visit",
        json!({ "eye": [-2.0, 21.6, 0.0], "target": [3.0, 21.2, 0.0] }),
    ))
    .clone();
    assert_eq!(ids(&seen["reached"]), vec![hall, kitchen]);
    // Through the door, and on through the kitchen's window to the outside.
    assert_eq!(ids(&seen["crossed"]), vec![window, door]);
    assert_eq!(seen["outside"], json!(true));
    // From outside, through the window.
    let seen = ok(&harness.call(
        "rooms.visit",
        json!({ "eye": [16.0, 21.6, 0.0], "target": [0.0, 21.5, 0.0], "fov": 50.0 }),
    ))
    .clone();
    assert_eq!(seen["camera_room"], Value::Null);
    assert_eq!(seen["outside"], json!(true));
    assert!(ids(&seen["reached"]).contains(&kitchen), "{seen}");

    // A group fitted with its room, and undone.
    let group = create(&mut harness, "Empty", "Crates", [30.0, 20.0, 0.0]);
    let crate_ = create(&mut harness, "Cube", "Crate", [31.0, 20.5, 0.0]);
    ok(&harness.call(
        "scene.reparent",
        json!({ "entities": [crate_], "where": "into", "target": group }),
    ));
    let fitted = ok(&harness.call("rooms.fit", json!({ "entity": group }))).clone();
    assert_eq!(fitted["half_extents"], json!([0.5, 0.5, 0.5]), "{fitted}");
    assert_eq!(fitted["offset"], json!([1.0, 0.5, 0.0]));
    let described = ok(&harness.call("scene.entity", json!({ "entity": group }))).clone();
    assert!(described.to_string().contains("\"room\""), "{described}");
    ok(&harness.call("scene.undo", json!({})));

    // An entity with nothing under it has no room to fit.
    let message = failed(&harness.call("rooms.fit", json!({ "entity": crate_ })));
    assert!(message.contains("nothing under it"), "{message}");
}
