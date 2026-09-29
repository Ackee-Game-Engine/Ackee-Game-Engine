//! The `nav.*` tools: navigation laid out with the scene tools, baked, and asked for paths and
//! points, in one scripted session on the demo level (a yard with a raised platform and its
//! ramp, a stair and four walls).

mod support;

use serde_json::json;
use support::{failed, harness, ok};

fn point(value: &serde_json::Value) -> [f64; 3] {
    let a = value.as_array().expect("a point");
    [
        a[0].as_f64().unwrap(),
        a[1].as_f64().unwrap(),
        a[2].as_f64().unwrap(),
    ]
}

#[test]
fn a_session_lays_out_navigation_bakes_it_and_paths_through_it() {
    let (dir, _session, mut harness) = harness("nav_session");

    // Without the section there is nothing to bake.
    let message = failed(&harness.call("nav.bake", json!({})));
    assert!(message.contains("no navigation section"), "{message}");

    ok(&harness.call(
        "scene.set_environment",
        json!({ "environment": { "navigation": {
            "agents": [{ "name": "human" }, { "name": "wisp", "radius": 0.3, "fly": true }],
            "tile_size": 32,
        } } }),
    ));
    let history = ok(&harness.call("scene.history", json!({}))).clone();

    let result = harness.call("nav.bake", json!({}));
    let baked = ok(&result);
    assert_eq!(baked["agents"][0]["agent"], "human");
    assert!(
        baked["agents"][0]["polygons"].as_u64().unwrap() > 4,
        "{baked}"
    );
    assert_eq!(baked["agents"][1]["polygons"], 0, "a flyer has a grid");
    assert!(
        dir.join("assets/level.nav").exists(),
        "written beside the scene"
    );
    let first_hash = baked["hash"].clone();
    // A bake is not an edit.
    assert_eq!(ok(&harness.call("scene.history", json!({}))), &history);
    // And the same scene bakes the same bytes.
    assert_eq!(ok(&harness.call("nav.bake", json!({})))["hash"], first_hash);

    // Up the ramp onto the platform (x 4..8, z -8..-4, 2 m up).
    let result = harness.call(
        "nav.path",
        json!({ "agent": "human", "from": [-10.0, 0.0, 10.0], "to": [6.0, 2.0, -6.0] }),
    );
    let path = ok(&result);
    assert_eq!(path["partial"], false, "{path}");
    let points = path["points"].as_array().unwrap();
    let last = point(&points.last().unwrap()["at"]);
    assert!((last[1] - 2.0).abs() < 0.25, "{path}");
    assert!(
        points.iter().all(|p| p.get("link").is_none()),
        "no links yet"
    );

    // A climb link from the ground east of the platform onto it.
    let result = harness.call(
        "scene.create",
        json!({ "preset": "Empty", "name": "Climb", "position": [10.5, 0.0, -6.0] }),
    );
    let climb = ok(&result)["id"].as_i64().unwrap();
    ok(&harness.call(
        "scene.set_section",
        json!({ "entity": climb, "section": "nav_link",
                "value": { "end": [-3.0, 2.0, 0.0], "kind": "Climb", "bidirectional": true } }),
    ));
    ok(&harness.call("nav.bake", json!({})));
    let result = harness.call(
        "nav.path",
        json!({ "agent": "human", "from": [14.0, 0.0, -6.0], "to": [6.0, 2.0, -6.0] }),
    );
    let path = ok(&result);
    let link = path["points"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|p| p.get("link"))
        .unwrap_or_else(|| panic!("the path takes the climb: {path}"));
    assert_eq!(link["kind"], "climb");
    assert_eq!(link["entity"], climb);

    // The queries.
    let result = harness.call(
        "nav.query",
        json!({ "agent": "human", "query": "height", "at": [6.0, 2.6, -6.0] }),
    );
    assert!((ok(&result)["height"].as_f64().unwrap() - 2.0).abs() < 0.25);
    let result = harness.call(
        "nav.query",
        json!({ "agent": "human", "query": "raycast", "at": [-10.0, 0.0, 12.0], "to": [30.0, 0.0, 12.0] }),
    );
    let hit = ok(&result);
    assert_eq!(hit["hit"], true, "{hit}");
    assert!(point(&hit["point"])[0] < 20.0);
    let random = |seed: u64, harness: &mut ackee_mcp::testing::Harness| {
        let result = harness.call(
            "nav.query",
            json!({ "agent": "human", "query": "random", "at": [-10.0, 0.0, 10.0], "radius": 6.0, "seed": seed }),
        );
        ok(&result)["point"].clone()
    };
    assert_eq!(random(3, &mut harness), random(3, &mut harness));
    let result = harness.call(
        "nav.query",
        json!({ "agent": "human", "query": "nearest", "at": [-10.0, 0.7, 10.0] }),
    );
    assert!(point(&ok(&result)["point"])[1].abs() < 0.2);
    let message = failed(&harness.call(
        "nav.path",
        json!({ "agent": "giant", "from": [0.0, 0.0, 0.0], "to": [1.0, 0.0, 0.0] }),
    ));
    assert!(message.contains("no agent type `giant`"), "{message}");
}
