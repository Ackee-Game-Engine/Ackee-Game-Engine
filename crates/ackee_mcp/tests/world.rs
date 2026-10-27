//! The `world.*` and `foliage.*` tools (Phase 77e, 77f): a scene's streaming cells, loading
//! region, bookmarks, data layers and partition, and foliage painted onto surfaces, erased,
//! undone and filled into a volume.

mod support;

use serde_json::{Value, json};
use support::{failed, harness, ok};

fn create(harness: &mut ackee_mcp::testing::Harness, name: &str, at: [f32; 3]) -> i64 {
    let result = harness.call(
        "scene.create",
        json!({ "preset": "Cube", "name": name, "position": at }),
    );
    ok(&result)["id"].as_i64().expect("an id")
}

fn section(harness: &mut ackee_mcp::testing::Harness, entity: i64, name: &str, value: Value) {
    let result = harness.call(
        "scene.set_section",
        json!({ "entity": entity, "section": name, "value": value }),
    );
    ok(&result);
}

#[test]
fn a_world_is_cells_with_regions_bookmarks_and_data_layers() {
    let (dir, _session, mut harness) = harness("world_cells");
    assert!(failed(&harness.call("world.cells", json!({}))).contains("world_partition"));
    let world = create(&mut harness, "World", [0.0, 0.0, 0.0]);
    section(
        &mut harness,
        world,
        "world_partition",
        json!({
            "cell_size": 10.0,
            "layers": [{ "name": "main", "range": 20.0 }],
            "data_layers": [{ "name": "night", "active": false }],
        }),
    );
    for (name, x, z) in [
        ("A", 5.0, 5.0),
        ("B", 6.0, 7.0),
        ("C", 25.0, 5.0),
        ("D", 5.0, -15.0),
    ] {
        let id = create(&mut harness, name, [x, 0.5, z]);
        section(&mut harness, id, "grid_layer", json!("main"));
    }
    let result = harness.call("world.cells", json!({}));
    let cells = ok(&result);
    assert_eq!(cells["cell_size"], 10.0);
    let list = cells["cells"].as_array().unwrap();
    let summary: Vec<(i64, i64, u64)> = list
        .iter()
        .map(|c| {
            (
                c["x"].as_i64().unwrap(),
                c["z"].as_i64().unwrap(),
                c["entities"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(summary, [(0, -2, 1), (0, 0, 2), (2, 0, 1)]);
    // A cube is twelve triangles.
    assert_eq!(list[1]["triangles"], 24);
    assert_eq!(cells["totals"]["entities"], 4);

    // A loading region of the one cell hides the other two cells' entities.
    let result = harness.call("world.region", json!({ "from": [0, 0], "to": [0, 0] }));
    assert_eq!(ok(&result)["hidden"], 2);
    let result = harness.call("world.region", json!({}));
    assert_eq!(ok(&result)["hidden"], 0);
    assert!(failed(&harness.call("world.region", json!({ "from": [0, 0] }))).contains("both"));

    // Bookmarks travel in the section.
    let result = harness.call("world.bookmark", json!({ "name": "Gate", "action": "add" }));
    assert_eq!(ok(&result)["bookmarks"], json!(["Gate"]));
    let result = harness.call("world.bookmark", json!({ "name": "Gate", "action": "go" }));
    assert_eq!(ok(&result)["done"], true);
    let result = harness.call(
        "world.bookmark",
        json!({ "name": "Gate", "action": "remove" }),
    );
    assert_eq!(ok(&result)["bookmarks"], json!([]));
    assert!(
        failed(&harness.call("world.bookmark", json!({ "name": "x", "action": "jump" })))
            .contains("add, remove or go")
    );

    // Editing, a data layer's switch is whether it starts on: one undo step.
    let result = harness.call(
        "world.set_data_layer",
        json!({ "name": "night", "on": true }),
    );
    assert_eq!(ok(&result)["switched"], true);
    let result = harness.call("scene.entity", json!({ "entity": world }));
    // On is the default, which the description leaves out.
    let layer = &ok(&result)["description"]["world_partition"]["data_layers"][0];
    assert_eq!(layer["name"], "night", "{result}");
    assert_ne!(layer["active"], false, "{result}");
    let result = harness.call("world.set_data_layer", json!({ "name": "day", "on": true }));
    assert_eq!(ok(&result)["switched"], false);

    // Built beside the saved scene: three cells and their index.
    ok(&harness.call("scene.save", json!({})));
    let result = harness.call("world.build", json!({}));
    assert_eq!(ok(&result)["cells"], 3);
    assert!(dir.join("assets/level.cells/index.ron").is_file());
}

#[test]
fn foliage_is_painted_onto_surfaces_erased_undone_and_filled() {
    let (project, _session, mut harness) = harness("world_foliage");
    let dir = project.join("assets");
    std::fs::write(
        dir.join("plants.painted.ron"),
        r#"(types: [
            (name: "fern", foliage: "foliage/fern.foliage.ron", density: 40.0, spacing: 0.5),
            (name: "stone", foliage: "foliage/stone.foliage.ron", density: 10.0, spacing: 1.0, slope: (0.0, 90.0)),
        ])"#,
    )
    .unwrap();
    let paint = json!({
        "file": "plants.painted.ron", "at": [-10.0, 0.0, 10.0], "radius": 3.0, "types": ["fern"],
    });
    let result = harness.call("foliage.paint", paint.clone());
    let placed = ok(&result)["placed"].as_u64().unwrap();
    // 40 a hundred square metres over the 28 of the dab: about eleven.
    assert!((6..=20).contains(&placed), "{result}");
    assert_eq!(ok(&result)["counts"]["fern"], placed);
    assert_eq!(ok(&result)["counts"]["stone"], 0);
    let file = std::fs::read_to_string(dir.join("plants.painted.ron")).unwrap();
    let foliage = ackee_engine::scene::foliage_paint::PaintedFoliage::parse(
        &file,
        std::path::Path::new("plants.painted.ron"),
    )
    .unwrap();
    // On the floor, inside the brush.
    assert!(foliage.instances.iter().all(|i| {
        let (dx, dz) = (i.position[0] + 10.0, i.position[2] - 10.0);
        i.position[1].abs() < 0.6 && dx * dx + dz * dz <= 9.0 + 1e-3
    }));
    // The lattice is fixed in the world: the same dab again adds nothing.
    let result = harness.call("foliage.paint", paint.clone());
    assert_eq!(ok(&result)["placed"], 0);
    // Erased, then the erase undone.
    let result = harness.call(
        "foliage.erase",
        json!({ "file": "plants.painted.ron", "at": [-10.0, 0.0, 10.0], "radius": 2.0 }),
    );
    let removed = ok(&result)["removed"].as_u64().unwrap();
    assert!(removed > 0 && removed < placed);
    ok(&harness.call("scene.undo", json!({})));
    let back = std::fs::read_to_string(dir.join("plants.painted.ron")).unwrap();
    assert_eq!(back, file, "the undo writes the file back");
    assert!(
        failed(&harness.call(
            "foliage.paint",
            json!({ "file": "plants.painted.ron", "at": [0.0, 0.0, 0.0], "types": ["moss"] })
        ))
        .contains("moss")
    );

    // A volume fills its box, and filling again gives the same instances.
    let volume = create(&mut harness, "Rockery", [10.0, 1.0, 10.0]);
    section(
        &mut harness,
        volume,
        "foliage_volume",
        json!({ "half_extents": [3.0, 2.0, 3.0], "file": "plants.painted.ron", "types": ["stone"], "seed": 9 }),
    );
    let result = harness.call("foliage.fill_volume", json!({ "entity": volume }));
    let first = ok(&result)["placed"].as_u64().unwrap();
    assert!(first > 0, "{result}");
    let filled = std::fs::read_to_string(dir.join("plants.painted.ron")).unwrap();
    let result = harness.call("foliage.fill_volume", json!({ "entity": volume }));
    assert_eq!(ok(&result)["placed"].as_u64().unwrap(), first);
    assert_eq!(
        std::fs::read_to_string(dir.join("plants.painted.ron")).unwrap(),
        filled
    );
    assert_eq!(
        ok(&result)["counts"]["fern"],
        placed,
        "the brush's ferns stay"
    );
}
