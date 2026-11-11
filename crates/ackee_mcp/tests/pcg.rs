//! The `pcg.*` tools (Phase 79e): authoring a point graph node by node, running it, and placing
//! and regenerating a procedural volume.

mod support;

use serde_json::json;
use support::{failed, harness, ok};

#[test]
fn a_graph_is_authored_node_by_node_and_run() {
    let (dir, _session, mut harness) = harness("pcg_author");
    let nodes = harness.call("pcg.nodes", json!({}));
    let kinds: Vec<&str> = ok(&nodes)["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["kind"].as_str().unwrap())
        .collect();
    for kind in [
        "Surface", "Grid", "Spline", "Volume", "Mesh", "Noise", "Prune", "Subgraph", "Loop",
        "Spawn",
    ] {
        assert!(kinds.contains(&kind), "{kind} missing from {kinds:?}");
    }

    let created = harness.call(
        "pcg.create",
        json!({ "path": "pcg/forest.pcg.ron", "starter": false, "seed": 5, "cell": 32.0 }),
    );
    assert_eq!(ok(&created)["seed"], 5);
    assert!(dir.join("assets/pcg/forest.pcg.ron").is_file());
    let again = harness.call("pcg.create", json!({ "path": "pcg/forest.pcg.ron" }));
    assert!(failed(&again).contains("already exists"));

    let grid = harness.call(
        "pcg.add_node",
        json!({ "path": "pcg/forest.pcg.ron", "op": "Grid(spacing: 4.0, jitter: 0.5)" }),
    );
    let grid_id = ok(&grid)["id"].as_str().unwrap().to_owned();
    assert_eq!(grid_id, "grid");
    let noise = harness.call(
        "pcg.add_node",
        json!({ "path": "pcg/forest.pcg.ron", "id": "patches", "op": "Noise(attribute: \"n\", scale: 20.0)", "inputs": [grid_id] }),
    );
    ok(&noise);
    harness.call(
        "pcg.add_node",
        json!({ "path": "pcg/forest.pcg.ron", "id": "keep", "op": "Filter(attribute: \"n\", min: 0.5, max: 1.0)", "inputs": ["patches"] }),
    );
    let spawn = harness.call(
        "pcg.add_node",
        json!({ "path": "pcg/forest.pcg.ron", "id": "trees", "op": "Spawn(place: [Prefab(\"prefabs/rock.prefab.ron\")])", "inputs": ["keep"] }),
    );
    let described = ok(&spawn);
    let ids: Vec<&str> = described["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["grid", "patches", "keep", "trees"]);
    assert_eq!(described["nodes"][1]["gpu"], true);

    // A wire to nothing, a cycle and bad settings are refused, and the file is unchanged.
    let before = std::fs::read_to_string(dir.join("assets/pcg/forest.pcg.ron")).unwrap();
    let bad = harness.call(
        "pcg.add_node",
        json!({ "path": "pcg/forest.pcg.ron", "op": "Thin", "inputs": ["nowhere"] }),
    );
    assert!(failed(&bad).contains("not a node"), "{}", failed(&bad));
    let cycle = harness.call(
        "pcg.set_node",
        json!({ "path": "pcg/forest.pcg.ron", "id": "patches", "inputs": ["keep"] }),
    );
    assert!(
        failed(&cycle).contains("its own output"),
        "{}",
        failed(&cycle)
    );
    let nonsense = harness.call(
        "pcg.set_node",
        json!({ "path": "pcg/forest.pcg.ron", "id": "keep", "op": "Filter(radius: 3)" }),
    );
    failed(&nonsense);
    assert_eq!(
        std::fs::read_to_string(dir.join("assets/pcg/forest.pcg.ron")).unwrap(),
        before
    );

    // Run it: the same hash twice, and another seed another hash.
    let area = json!([0.0, 0.0, 128.0, 128.0]);
    let first = harness.call(
        "pcg.run",
        json!({ "path": "pcg/forest.pcg.ron", "area": area, "sample": 3 }),
    );
    let first = ok(&first).clone();
    assert_eq!(first["cells"], 16);
    let count = first["count"].as_u64().unwrap();
    assert!(count > 100, "{first}");
    assert_eq!(first["placed"]["prefab:prefabs/rock.prefab.ron"], count);
    assert_eq!(first["instances"].as_array().unwrap().len(), 3);
    assert_eq!(first["ranOn"], "cpu");
    let second = harness.call(
        "pcg.run",
        json!({ "path": "pcg/forest.pcg.ron", "area": area }),
    );
    assert_eq!(ok(&second)["hash"], first["hash"]);
    let other = harness.call(
        "pcg.run",
        json!({ "path": "pcg/forest.pcg.ron", "area": area, "seed": 6 }),
    );
    assert_ne!(ok(&other)["hash"], first["hash"]);

    // Thinning the filter's range thins the output.
    harness.call(
        "pcg.set_node",
        json!({ "path": "pcg/forest.pcg.ron", "id": "keep", "op": "Filter(attribute: \"n\", min: 0.6, max: 1.0)" }),
    );
    let thinner = harness.call(
        "pcg.run",
        json!({ "path": "pcg/forest.pcg.ron", "area": area }),
    );
    assert!(ok(&thinner)["count"].as_u64().unwrap() < count);

    // Removing the spawn leaves nothing placed.
    harness.call(
        "pcg.remove_node",
        json!({ "path": "pcg/forest.pcg.ron", "id": "trees" }),
    );
    let empty = harness.call(
        "pcg.run",
        json!({ "path": "pcg/forest.pcg.ron", "area": area }),
    );
    assert_eq!(ok(&empty)["count"], 0);
    let missing = harness.call(
        "pcg.remove_node",
        json!({ "path": "pcg/forest.pcg.ron", "id": "trees" }),
    );
    assert!(failed(&missing).contains("no node"));
}

#[test]
fn a_volume_is_placed_regenerated_and_keeps_its_edits() {
    let (dir, _session, mut harness) = harness("pcg_volume");
    std::fs::create_dir_all(dir.join("assets/prefabs")).unwrap();
    std::fs::write(
        dir.join("assets/prefabs/rock.prefab.ron"),
        "(mesh: Some(Cube))",
    )
    .unwrap();
    ok(&harness.call("pcg.create", json!({ "path": "pcg/rocks.pcg.ron" })));
    let missing = harness.call("pcg.add_volume", json!({ "graph": "pcg/none.pcg.ron" }));
    assert!(failed(&missing).contains("no graph"));
    let added = harness.call(
        "pcg.add_volume",
        json!({ "graph": "pcg/rocks.pcg.ron", "name": "Rocks", "position": [10.0, 0.0, 10.0], "half_extents": [20.0, 5.0, 20.0], "live": false, "seed": 3 }),
    );
    let id = ok(&added)["id"].as_i64().expect("an id");
    let first = harness.call("pcg.regenerate", json!({ "entity": id }));
    let first = ok(&first).clone();
    let instances = first["instances"].as_u64().unwrap();
    assert!(instances > 5, "{first}");
    assert_eq!(first["edits"], 0);
    let again = harness.call("pcg.regenerate", json!({ "entity": id }));
    assert_eq!(ok(&again)["hash"], first["hash"]);
    assert_eq!(ok(&again)["instances"], instances);

    // A runtime volume is the game's to make.
    let runtime = harness.call(
        "pcg.add_volume",
        json!({ "graph": "pcg/rocks.pcg.ron", "runtime": true }),
    );
    let runtime = ok(&runtime)["id"].as_i64().unwrap();
    let refused = harness.call("pcg.regenerate", json!({ "entity": runtime }));
    assert!(failed(&refused).contains("runtime"), "{}", failed(&refused));
    let forgot = harness.call(
        "pcg.regenerate",
        json!({ "entity": id, "forget_edits": true }),
    );
    assert_eq!(ok(&forgot)["edits"], 0);
}

#[test]
fn every_pcg_argument_is_read_by_its_handler() {
    let (dir, _session, mut harness) = harness("pcg_arguments");
    std::fs::create_dir_all(dir.join("assets/prefabs")).unwrap();
    std::fs::write(
        dir.join("assets/prefabs/rock.prefab.ron"),
        "(mesh: Some(Cube))",
    )
    .unwrap();
    harness.call("pcg.nodes", json!({}));
    harness.call(
        "pcg.create",
        json!({ "path": "pcg/a.pcg.ron", "starter": true, "seed": 1, "cell": 16.0 }),
    );
    harness.call("pcg.describe", json!({ "path": "pcg/a.pcg.ron" }));
    harness.call(
        "pcg.add_node",
        json!({ "path": "pcg/a.pcg.ron", "op": "Thin", "id": "thin", "inputs": ["ground"] }),
    );
    harness.call(
        "pcg.set_node",
        json!({ "path": "pcg/a.pcg.ron", "id": "thin", "op": "Thin", "inputs": ["ground"], "output": true }),
    );
    harness.call(
        "pcg.run",
        json!({ "path": "pcg/a.pcg.ron", "area": [0.0, 0.0, 16.0, 16.0], "seed": 2, "ground": 1.0, "device": "cpu", "verify": false, "sample": 1 }),
    );
    let added = harness.call(
        "pcg.add_volume",
        json!({ "graph": "pcg/a.pcg.ron", "name": "V", "position": [0.0, 0.0, 0.0], "half_extents": [8.0, 4.0, 8.0], "seed": 4, "runtime": false, "live": false }),
    );
    let id = ok(&added)["id"].as_i64().unwrap();
    harness.call(
        "pcg.regenerate",
        json!({ "entity": id, "forget_edits": false }),
    );
    harness.call(
        "pcg.remove_node",
        json!({ "path": "pcg/a.pcg.ron", "id": "thin" }),
    );
    assert_eq!(harness.server.unread_arguments(), Vec::<String>::new());
}

#[test]
fn the_pcg_table_is_sound() {
    let tools: Vec<_> = ackee_mcp::tools::pcg::TOOLS.iter().collect();
    assert_eq!(ackee_mcp::desc::check_table(&tools), Vec::<String>::new());
}
