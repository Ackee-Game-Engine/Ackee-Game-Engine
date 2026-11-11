//! The `weather.*` tools (Phase 53h): the weather map read as a grid, and the volumes and storm
//! cells placed into the scene that change it.

mod support;

use serde_json::{Value, json};
use support::{failed, harness, ok};

/// A harness on the demo with a mild, dry weather section, as `scene.set_environment` gives a
/// scene one.
fn weathered(
    name: &str,
) -> (
    std::path::PathBuf,
    ackee_mcp::session::Shared,
    ackee_mcp::testing::Harness,
) {
    let (dir, session, mut harness) = harness(name);
    let result = harness.call(
        "scene.set_environment",
        json!({ "environment": { "weather": { "temperature": 12.0 } } }),
    );
    ok(&result);
    (dir, session, harness)
}

/// One sample of a `weather.map` answer, by row (north first) and column.
fn cell(map: &Value, row: usize, column: usize) -> &Value {
    &map["rows"][row][column]
}

#[test]
fn the_map_needs_weather_and_answers_the_base_weather_everywhere() {
    let (_dir, _session, mut harness) = harness("weather_none");
    let message = failed(&harness.call("weather.map", json!({})));
    assert!(message.contains("no weather"), "{message}");

    let (_dir, _session, mut harness) = weathered("weather_base");
    let result = harness.call(
        "weather.map",
        json!({ "center": [0.0, 0.0], "extent": 400.0, "cells": 4 }),
    );
    let map = ok(&result);
    let rows = map["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 4);
    for row in rows {
        assert_eq!(row.as_array().unwrap().len(), 4);
        for sample in row.as_array().unwrap() {
            assert_eq!(sample["temperature"], 12.0, "{sample}");
            assert_eq!(sample["precipitation"], 0.0);
        }
    }
    assert!(map["volumes"].as_array().unwrap().is_empty());
    assert!(map["storms"].as_array().unwrap().is_empty());
    // Cells are clamped to 1..32.
    let result = harness.call("weather.map", json!({ "cells": 99 }));
    assert_eq!(ok(&result)["rows"].as_array().unwrap().len(), 32);
}

#[test]
fn a_volume_makes_its_part_of_the_map_cold_and_snowy_and_is_one_undo_step() {
    let (_dir, _session, mut harness) = weathered("weather_volume");
    let result = harness.call(
        "weather.volume",
        json!({
            "name": "Peak",
            "at": [150.0, 0.0, 0.0],
            "shape": "box",
            "size": [50.0, 100.0, 300.0],
            "falloff": 0.0,
            "temperature": -6.0,
            "precipitation": 0.8,
            "kind": "auto",
        }),
    );
    assert!(ok(&result)["id"].is_i64(), "{result}");
    // Four cells of 100 m over x -200..200: the last column is inside the box.
    let result = harness.call(
        "weather.map",
        json!({ "center": [0.0, 0.0], "extent": 400.0, "cells": 4 }),
    );
    let map = ok(&result);
    let inside = cell(map, 1, 3);
    assert_eq!(inside["temperature"], -6.0, "{inside}");
    assert!((inside["precipitation"].as_f64().unwrap() - 0.8).abs() < 1e-6);
    assert_eq!(inside["kind"], "snow", "auto at -6 is snow");
    let outside = cell(map, 1, 0);
    assert_eq!(outside["temperature"], 12.0, "{outside}");
    assert_eq!(map["volumes"].as_array().unwrap().len(), 1);
    assert_eq!(map["volumes"][0]["at"], json!([150.0, 0.0, 0.0]));

    // One undo step takes it away again.
    ok(&harness.call("scene.undo", json!({})));
    let result = harness.call(
        "weather.map",
        json!({ "center": [0.0, 0.0], "extent": 400.0, "cells": 4 }),
    );
    let map = ok(&result);
    assert!(map["volumes"].as_array().unwrap().is_empty());
    assert_eq!(cell(map, 1, 3)["temperature"], 12.0);
}

/// Phase 54a: a volume only the undead feel leaves the map (a place, untagged) alone, is
/// listed with its filter, and a malformed tag is refused.
#[test]
fn a_volume_for_tagged_entities_leaves_the_map_alone() {
    let (_dir, _session, mut harness) = weathered("weather_volume_affects");
    let result = harness.call(
        "weather.volume",
        json!({
            "name": "Grave chill",
            "at": [150.0, 0.0, 0.0],
            "size": [50.0, 100.0, 300.0],
            "falloff": 0.0,
            "temperature": -20.0,
            "affects": "Faction.Undead",
        }),
    );
    assert!(ok(&result)["id"].is_i64(), "{result}");
    let result = harness.call(
        "weather.map",
        json!({ "center": [0.0, 0.0], "extent": 400.0, "cells": 4 }),
    );
    let map = ok(&result);
    assert_eq!(cell(map, 1, 3)["temperature"], 12.0, "a place has no tags");
    assert_eq!(map["volumes"][0]["affects"], "Faction.Undead");

    let result = harness.call(
        "weather.volume",
        json!({ "name": "Bad", "affects": "Faction..Undead" }),
    );
    assert!(result.to_string().contains("is not a tag"), "{result}");
}

#[test]
fn a_storm_is_listed_and_rains_at_its_heart_at_full_strength() {
    let (_dir, _session, mut harness) = weathered("weather_storm");
    let result = harness.call(
        "weather.storm",
        json!({
            "name": "Squall",
            "at": [-100.0, 50.0],
            "radius": 200.0,
            "precipitation": 0.6,
            "lightning_rate": 3.0,
            "wind": 5.0,
            "seconds": 60.0,
        }),
    );
    let id = ok(&result)["id"].as_i64().expect("an id");
    // One sample, centred on the storm.
    let result = harness.call(
        "weather.map",
        json!({ "center": [-100.0, 50.0], "extent": 10.0, "cells": 1 }),
    );
    let map = ok(&result);
    let storms = map["storms"].as_array().unwrap();
    assert_eq!(storms.len(), 1);
    assert_eq!(storms[0]["id"], id);
    assert_eq!(storms[0]["at"], json!([-100.0, 50.0]));
    assert_eq!(storms[0]["radius"], 200.0);
    let heart = cell(map, 0, 0);
    assert!(
        (heart["precipitation"].as_f64().unwrap() - 0.6).abs() < 0.01,
        "{heart}"
    );
    assert!(heart["cloud_cover"].as_f64().unwrap() > 0.95, "{heart}");
    // Far outside it, the base weather.
    let result = harness.call(
        "weather.map",
        json!({ "center": [900.0, 900.0], "extent": 10.0, "cells": 1 }),
    );
    assert_eq!(cell(ok(&result), 0, 0)["precipitation"], 0.0);

    // Its life is split a sixth building, half holding and a third dying.
    let result = harness.call("scene.entity", json!({ "entity": id }));
    let entity = ok(&result).to_string();
    for part in ["\"grow\":10.0", "\"hold\":30.0", "\"decay\":20.0"] {
        assert!(entity.contains(part), "{part} in {entity}");
    }
}

/// Phase 53h: a storm cell is one undo step, as a volume is, and the map forgets it with it.
#[test]
fn a_storm_is_one_undo_step() {
    let (_dir, _session, mut harness) = weathered("weather_storm_undo");
    ok(&harness.call(
        "weather.storm",
        json!({ "name": "Squall", "at": [0.0, 0.0], "radius": 300.0, "precipitation": 1.0 }),
    ));
    let sample = |harness: &mut ackee_mcp::testing::Harness| {
        let result = harness.call(
            "weather.map",
            json!({ "center": [0.0, 0.0], "extent": 10.0, "cells": 1 }),
        );
        let map = ok(&result).clone();
        (
            map["storms"].as_array().unwrap().len(),
            cell(&map, 0, 0)["precipitation"].as_f64().unwrap(),
        )
    };
    let (storms, rain) = sample(&mut harness);
    assert_eq!(storms, 1);
    assert!(rain > 0.9, "it rains under the storm: {rain}");
    ok(&harness.call("scene.undo", json!({})));
    assert_eq!(sample(&mut harness), (0, 0.0), "undone, the sky is clear");
    ok(&harness.call("scene.redo", json!({})));
    assert_eq!(sample(&mut harness).0, 1, "and redone, it is back");
}

/// Phase 53h: a sphere volume holds its weather inside its radius and fades to the weather
/// outside over its falloff: half way out of the falloff it is half way between.
#[test]
fn a_sphere_volume_fades_over_its_falloff() {
    let (_dir, _session, mut harness) = weathered("weather_sphere");
    ok(&harness.call(
        "weather.volume",
        json!({
            "name": "Hollow",
            "shape": "sphere",
            "radius": 100.0,
            "falloff": 100.0,
            "temperature": -8.0,
        }),
    ));
    let temperature = |harness: &mut ackee_mcp::testing::Harness, x: f64| {
        let result = harness.call(
            "weather.map",
            json!({ "center": [x, 0.0], "extent": 1.0, "cells": 1 }),
        );
        cell(ok(&result), 0, 0)["temperature"].as_f64().unwrap()
    };
    assert_eq!(temperature(&mut harness, 0.0), -8.0, "inside");
    assert_eq!(temperature(&mut harness, 400.0), 12.0, "beyond the falloff");
    let half = temperature(&mut harness, 150.0);
    assert!(
        half > -8.0 && half < 12.0,
        "half way out of the falloff the weather is between: {half}"
    );
}

/// Phase 53h: the map samples at the height it is asked for, so a box volume's top is where its
/// weather ends.
#[test]
fn the_map_samples_at_its_height_and_a_box_ends_at_its_top() {
    let (_dir, _session, mut harness) = weathered("weather_height");
    ok(&harness.call(
        "weather.volume",
        json!({
            "name": "Fogbank",
            "shape": "box",
            "size": [500.0, 30.0, 500.0],
            "falloff": 0.0,
            "fog_density": 0.05,
            "temperature": 4.0,
        }),
    ));
    let at = |harness: &mut ackee_mcp::testing::Harness, height: f64| {
        let result = harness.call(
            "weather.map",
            json!({ "center": [0.0, 0.0], "extent": 10.0, "cells": 1, "height": height }),
        );
        cell(ok(&result), 0, 0)["temperature"].as_f64().unwrap()
    };
    assert_eq!(at(&mut harness, 10.0), 4.0, "inside the bank");
    assert_eq!(at(&mut harness, 200.0), 12.0, "above it");
    // A malformed point is refused with a reason rather than read as the origin.
    let message = failed(&harness.call("weather.map", json!({ "center": [1.0] })));
    assert!(message.contains("center"), "{message}");
}
