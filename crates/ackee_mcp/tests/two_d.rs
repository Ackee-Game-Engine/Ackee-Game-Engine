//! The `tilemap.*` tools (Phase 58a): reading a layer's cells and painting them with the
//! editor's painter, each paint one undo step.

mod support;

use serde_json::{Value, json};
use support::{failed, harness, ok};

/// Plain tiles 0 to 15, then a blob terrain from 16.
const TILESET: &str = r#"(
    sheet: "tiles.png",
    tile_size: (16, 16),
    columns: 8,
    count: 64,
    terrains: [(name: "grass", rule: Blob, first: 16)],
)"#;

/// A new entity with an empty tilemap of one layer, `ground`; its scene id.
fn tilemap(harness: &mut ackee_mcp::testing::Harness, dir: &std::path::Path) -> i64 {
    std::fs::write(dir.join("assets/tiles.tileset.ron"), TILESET).unwrap();
    let result = harness.call("scene.create", json!({ "preset": "Empty", "name": "Map" }));
    let id = ok(&result)["id"].as_i64().expect("an id");
    let result = harness.call(
        "scene.set_section",
        json!({
            "entity": id,
            "section": "tilemap",
            "value": { "tileset": "tiles.tileset.ron", "layers": [{ "name": "ground" }] },
        }),
    );
    ok(&result);
    id
}

fn rows(result: &Value) -> Vec<Vec<i64>> {
    serde_json::from_value(ok(result)["rows"].clone()).expect("rows")
}

#[test]
fn painting_a_tilemap_reads_back_and_undoes() {
    let (dir, _session, mut harness) = harness("tilemap_paint");
    let map = tilemap(&mut harness, &dir);

    // An empty layer reads as nothing, or as -1 in a rectangle asked for.
    let read = harness.call("tilemap.read", json!({ "entity": map, "layer": "ground" }));
    assert!(rows(&read).is_empty());
    let read = harness.call(
        "tilemap.read",
        json!({ "entity": map, "layer": "ground", "from": [0, 0], "to": [1, 0] }),
    );
    assert_eq!(rows(&read), [[-1, -1]]);

    // A rectangle, then a brush over part of it.
    let result = harness.call(
        "tilemap.paint",
        json!({ "entity": map, "layer": "ground", "mode": "rect", "tile": 3, "from": [0, 0], "to": [3, 1] }),
    );
    assert_eq!(ok(&result)["touched"], 8);
    let rect_hash = ok(&result)["hash"].clone();
    let result = harness.call(
        "tilemap.paint",
        json!({ "entity": map, "layer": "ground", "mode": "brush", "tile": 5, "cells": [[1, 0], [2, 1]] }),
    );
    assert_eq!(ok(&result)["touched"], 2);
    assert_ne!(ok(&result)["hash"], rect_hash);
    let read = harness.call("tilemap.read", json!({ "entity": map, "layer": "ground" }));
    assert_eq!(rows(&read), [[3, 5, 3, 3], [3, 3, 5, 3]]);

    // A fill takes the region joined to where it starts by edges, not the cells beyond the
    // brush's diagonal.
    let result = harness.call(
        "tilemap.paint",
        json!({ "entity": map, "layer": "ground", "mode": "fill", "tile": 7, "from": [3, 0] }),
    );
    assert_eq!(ok(&result)["touched"], 3);
    let read = harness.call("tilemap.read", json!({ "entity": map, "layer": "ground" }));
    assert_eq!(rows(&read), [[3, 5, 7, 7], [3, 3, 5, 7]]);

    // Each paint is one undo step: the fill, then the brush, go back.
    let result = harness.call("scene.undo", json!({}));
    assert_eq!(ok(&result)["applied"], "Fill tiles");
    let result = harness.call("scene.undo", json!({}));
    assert_eq!(ok(&result)["applied"], "Paint tiles");
    let read = harness.call("tilemap.read", json!({ "entity": map, "layer": "ground" }));
    assert_eq!(rows(&read), [[3, 3, 3, 3], [3, 3, 3, 3]]);
}

#[test]
fn terrain_paints_by_its_rule_and_the_eraser_retiles() {
    let (dir, _session, mut harness) = harness("tilemap_terrain");
    let map = tilemap(&mut harness, &dir);
    let block: Vec<[i64; 2]> = (0..3).flat_map(|y| (0..3).map(move |x| [x, y])).collect();
    let result = harness.call(
        "tilemap.paint",
        json!({ "entity": map, "layer": "ground", "mode": "terrain", "terrain": "grass", "cells": block }),
    );
    assert_eq!(ok(&result)["touched"], 9);
    // The reference: the same block painted by the 2D library.
    let set = ackee_2d::tileset::TileSet::parse(TILESET).unwrap();
    let mut reference = ackee_2d::tilemap::TileLayer::new("ground");
    for [x, y] in &block {
        reference
            .paint_terrain(&set, "grass", *x as i32, *y as i32)
            .unwrap();
    }
    let expected = |layer: &ackee_2d::tilemap::TileLayer| -> Vec<Vec<i64>> {
        (0..3)
            .map(|y| {
                (0..3)
                    .map(|x| match layer.get(x, y) {
                        ackee_2d::tilemap::EMPTY => -1,
                        t => i64::from(t),
                    })
                    .collect()
            })
            .collect()
    };
    let read = harness.call("tilemap.read", json!({ "entity": map, "layer": "ground" }));
    assert_eq!(rows(&read), expected(&reference));
    assert!(rows(&read).iter().flatten().all(|&t| (16..63).contains(&t)));

    // Erasing the middle leaves a hole the neighbours edge.
    let result = harness.call(
        "tilemap.paint",
        json!({ "entity": map, "layer": "ground", "mode": "erase", "cells": [[1, 1]] }),
    );
    assert_eq!(ok(&result)["touched"], 1);
    reference.erase(&set, 1, 1);
    let read = harness.call("tilemap.read", json!({ "entity": map, "layer": "ground" }));
    assert_eq!(rows(&read), expected(&reference));
    assert_eq!(rows(&read)[1][1], -1);
}

#[test]
fn bad_paints_are_refused() {
    let (dir, _session, mut harness) = harness("tilemap_refused");
    let map = tilemap(&mut harness, &dir);
    let paint = |harness: &mut ackee_mcp::testing::Harness, args: Value| {
        failed(&harness.call("tilemap.paint", args))
    };
    let message = paint(
        &mut harness,
        json!({ "entity": map, "layer": "sky", "mode": "brush", "tile": 1, "cells": [[0, 0]] }),
    );
    assert!(message.contains("no layer `sky`"), "{message}");
    let message = paint(
        &mut harness,
        json!({ "entity": map, "layer": "ground", "mode": "brush", "tile": 64, "cells": [[0, 0]] }),
    );
    assert!(message.contains("past the sheet"), "{message}");
    let message = paint(
        &mut harness,
        json!({ "entity": map, "layer": "ground", "mode": "terrain", "terrain": "sand", "cells": [[0, 0]] }),
    );
    assert!(message.contains("no terrain `sand`"), "{message}");
    let message = paint(
        &mut harness,
        json!({ "entity": map, "layer": "ground", "mode": "brush", "tile": 1 }),
    );
    assert!(message.contains("`cells` is required"), "{message}");
    let message = failed(&harness.call(
        "tilemap.read",
        json!({ "entity": map, "layer": "ground", "from": [0, 0], "to": [999, 999] }),
    ));
    assert!(message.contains("at most 65,536 cells"), "{message}");
    // Nothing was painted.
    let read = harness.call("tilemap.read", json!({ "entity": map, "layer": "ground" }));
    assert!(rows(&read).is_empty());
}
