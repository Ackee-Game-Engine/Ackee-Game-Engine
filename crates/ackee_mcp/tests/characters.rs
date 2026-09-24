//! The `character.*` and `creator.*` tools: inspecting a model, previewing it, and driving
//! the character creator from opening it to placing what it baked.

mod support;

use std::path::Path;

use ackee_character::pack::{HumanPack, PackOptions};
use ackee_engine::asset::face::ARKIT_SHAPES;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human_glb};
use serde_json::json;
use support::{failed, harness, ok};

/// Writes the generated test human into a project's assets, with a character file naming it.
fn write_human(dir: &Path) {
    let assets = dir.join("assets");
    std::fs::create_dir_all(assets.join("models")).unwrap();
    std::fs::write(
        assets.join("models/human.glb"),
        test_human_glb(TestHumanOptions {
            joints: 150,
            segments: 6,
            ..Default::default()
        }),
    )
    .unwrap();
    std::fs::write(
        assets.join("human.character.ron"),
        "(model: \"models/human.glb\", sockets: [(name: \"weapon\", joint: \"rightHand\")])",
    )
    .unwrap();
}

/// A coarse content pack in the project's own `content/humans`, which is where the creator
/// looks first.
fn write_pack(dir: &Path) {
    HumanPack::generate(&PackOptions::coarse())
        .write(&dir.join("assets/content/humans"))
        .unwrap();
}

#[test]
fn a_model_reports_what_it_holds_and_what_is_wrong_with_it() {
    let (dir, _session, mut harness) = harness("character_inspect");
    write_human(&dir);

    let result = harness.call(
        "character.import_report",
        json!({ "path": "models/human.glb" }),
    );
    let report = ok(&result);
    assert_eq!(report["joints"], 150);
    assert_eq!(report["file"], "models/human.glb");
    assert_eq!(report["variants"][0], "Casual");
    assert_eq!(report["morphs"]["arkit"], 52);
    assert!(report["primitives"].as_array().expect("primitives").len() >= 5);

    let result = harness.call(
        "character.inspect",
        json!({ "path": "human.character.ron" }),
    );
    let inspection = ok(&result);
    assert_eq!(inspection["model"], "models/human.glb");
    assert_eq!(inspection["character"], "human.character.ron");
    assert_eq!(inspection["joints"].as_array().expect("joints").len(), 150);
    assert_eq!(inspection["morphs"].as_array().expect("morphs").len(), 52);
    assert!(
        inspection["clips"]
            .as_array()
            .expect("clips")
            .iter()
            .any(|clip| clip["name"] == "Walk")
    );
    let socket = inspection["sockets"]
        .as_array()
        .expect("sockets")
        .iter()
        .find(|socket| socket["name"] == "weapon")
        .expect("the character's socket");
    assert_eq!(socket["joint"], "rightHand");
    assert_eq!(socket["named"], true);

    // Neither a path nor an entity is a refusal that says so, and so is a file that is not
    // a model.
    let message = failed(&harness.call("character.inspect", json!({})));
    assert!(message.contains("`path`"), "{message}");
    let message =
        failed(&harness.call("character.inspect", json!({ "path": "models/nothing.glb" })));
    assert!(!message.is_empty(), "{message}");
}

#[test]
fn the_preview_poses_a_model_without_dirtying_the_scene() {
    let (dir, _session, mut harness) = harness("character_preview");
    write_human(&dir);

    let result = harness.call(
        "character.preview",
        json!({ "path": "models/human.glb", "clip": "Walk", "time": 0.25, "playing": false }),
    );
    let state = ok(&result);
    assert_eq!(state["open"], true);
    assert_eq!(state["clip"], "Walk");
    assert_eq!(state["playing"], false);
    assert_eq!(state["dirty"], false);
    assert!(state["duration"].as_f64().expect("a duration") > 0.25);

    // A shape held over the clip comes back in the weights.
    let shape = ARKIT_SHAPES[0];
    let result = harness.call(
        "character.preview",
        json!({ "morph": shape, "weight": 0.5 }),
    );
    let state = ok(&result);
    assert_eq!(state["morphOverrides"][shape], 0.5);
    assert_eq!(state["morphWeights"][shape], 0.5);
    assert_eq!(state["dirty"], false);

    let message = failed(&harness.call(
        "character.preview",
        json!({ "morph": "eyeballRoll", "weight": 1.0 }),
    ));
    assert!(message.contains("eyeballRoll"), "{message}");

    let result = harness.call("character.preview", json!({ "close": true }));
    assert_eq!(ok(&result)["open"], false);
    let message = failed(&harness.call("character.preview", json!({})));
    assert!(message.contains("no preview"), "{message}");
}

#[test]
fn the_creator_opens_moves_a_slider_bakes_and_places_what_it_baked() {
    let (dir, _session, mut harness) = harness("character_creator");
    write_pack(&dir);

    let result = harness.call("creator.open", json!({}));
    let opened = ok(&result);
    assert_eq!(opened["pack"], "test");
    let groups = opened["sliderGroups"].as_array().expect("slider groups");
    assert!(!groups.is_empty());
    let slider = groups[0]["sliders"][0]["name"]
        .as_str()
        .expect("a slider")
        .to_owned();
    assert!(!opened["outfits"].as_array().expect("outfits").is_empty());
    assert_eq!(opened["state"]["dirty"], false);

    // The sliders, the skin, the eyes, the hair and the outfits.
    let result = harness.call(
        "creator.set_slider",
        json!({ "name": slider, "value": 0.4 }),
    );
    let set = ok(&result);
    assert_eq!(set["slider"], slider);
    assert_eq!(set["state"]["dirty"], true);
    // The recipe holds `f32`s, so the JSON number is the nearest double to 0.4, not 0.4.
    assert!(
        (set["state"]["recipe"]["sliders"][&slider]
            .as_f64()
            .expect("a value")
            - 0.4)
            .abs()
            < 1e-6
    );

    harness.call(
        "creator.set_skin",
        json!({ "preset": "tan", "melanin": 0.6, "redness": 0.3, "roughness": 0.5 }),
    );
    harness.call("creator.set_eyes", json!({ "colour": "green" }));
    let result = harness.call("creator.set_hair", json!({ "groom": "bob" }));
    assert_eq!(ok(&result)["recipe"]["hair"]["groom"], "bob");
    let result = harness.call("creator.set_outfits", json!({ "outfits": ["casual"] }));
    assert_eq!(ok(&result)["recipe"]["outfits"][0], "casual");

    // Name it, save the recipe, and bake it into the asset root.
    let result = harness.call("creator.save", json!({ "path": "Ada.creator.ron" }));
    let message = support::text(&result);
    assert!(
        message.contains("name") || ok(&result)["path"] == "Ada.creator.ron",
        "an unnamed recipe is refused: {message}"
    );

    let result = harness.call("creator.bake", json!({ "place": "Ada", "small": true }));
    let baked = ok(&result);
    let stem = baked["stem"].as_str().expect("a stem").to_owned();
    assert_eq!(baked["character"], format!("{stem}.character.ron"));
    assert!(dir.join(format!("assets/{stem}.character.ron")).is_file());
    assert!(dir.join(format!("assets/{stem}.glb")).is_file());
    assert!(baked["bytes"].as_u64().expect("a size") > 0);
    baked["entity"].as_i64().expect("it was placed");

    // The placement is a scene edit like any other: one undo step, in the scene's history.
    let result = harness.call("scene.undo", json!({}));
    assert_eq!(ok(&result)["applied"], "Place character");

    // And `creator.place` puts it back, with the base's first clip playing.
    let result = harness.call(
        "creator.place",
        json!({ "character": format!("{stem}.character.ron"), "name": "Ada" }),
    );
    let placed = ok(&result);
    assert_eq!(placed["clip"], "Walk");
    assert!(placed["id"].as_i64().is_some(), "{placed}");
    assert_eq!(placed["name"], "Ada");
}

#[test]
fn a_slider_outside_its_range_is_refused_and_undo_is_the_creators_own() {
    let (dir, _session, mut harness) = harness("character_creator_refusals");
    write_pack(&dir);

    // Nothing works until the creator is open.
    let message = failed(&harness.call("creator.state", json!({})));
    assert!(message.contains("creator.open"), "{message}");

    let result = harness.call("creator.open", json!({}));
    let slider = ok(&result)["sliderGroups"][0]["sliders"][0]["name"]
        .as_str()
        .expect("a slider")
        .to_owned();

    harness.call(
        "creator.set_slider",
        json!({ "name": slider, "value": 0.5 }),
    );
    let message = failed(&harness.call(
        "creator.set_slider",
        json!({ "name": slider, "value": 9.0 }),
    ));
    assert!(message.contains(&slider), "{message}");
    assert!(message.contains("range"), "{message}");
    let result = harness.call("creator.state", json!({}));
    assert_eq!(
        ok(&result)["recipe"]["sliders"][&slider].as_f64(),
        Some(0.5),
        "a refused set leaves the recipe where it was"
    );

    let message = failed(&harness.call(
        "creator.set_slider",
        json!({ "name": "noseHeight2", "value": 0.1 }),
    ));
    assert!(message.contains("noseHeight2"), "{message}");

    // A groom, an outfit and a skin the pack has not got are each refused by name.
    let message = failed(&harness.call("creator.set_hair", json!({ "groom": "beehive" })));
    assert!(message.contains("beehive"), "{message}");
    let message = failed(&harness.call("creator.set_outfits", json!({ "outfits": ["spacesuit"] })));
    assert!(message.contains("spacesuit"), "{message}");
    let message = failed(&harness.call("creator.set_skin", json!({ "preset": "mauve" })));
    assert!(message.contains("mauve"), "{message}");

    // Undo and redo step the recipe, and leave the scene where it is.
    let result = harness.call("creator.undo", json!({}));
    assert_eq!(ok(&result)["applied"], "Slider");
    let result = harness.call("creator.state", json!({}));
    assert!(ok(&result)["recipe"]["sliders"][&slider].is_null());
    let result = harness.call("creator.redo", json!({}));
    assert_eq!(ok(&result)["applied"], "Slider");
    let result = harness.call("creator.state", json!({}));
    assert_eq!(
        ok(&result)["recipe"]["sliders"][&slider].as_f64(),
        Some(0.5)
    );

    let result = harness.call("scene.history", json!({}));
    assert!(
        ok(&result)["stack"].as_array().expect("a stack").is_empty(),
        "the creator's undo is not the scene's"
    );
}

#[test]
fn animation_graphs_are_listed_beside_the_component_graphs() {
    let (dir, _session, mut harness) = harness("character_animgraph_list");
    std::fs::write(
        dir.join("assets/walk.animgraph.ron"),
        "(kind: Animation, event_graphs: [(name: \"Pose\", nodes: [], links: [])])",
    )
    .unwrap();

    let result = harness.call("graph.list", json!({ "kind": "animation" }));
    let listing = ok(&result);
    let graphs = listing["graphs"].as_array().expect("graphs");
    assert!(
        graphs.iter().any(|graph| graph["path"]
            .as_str()
            .is_some_and(|p| p.ends_with("walk.animgraph.ron"))),
        "{listing}"
    );
    assert!(graphs.iter().all(|graph| graph["kind"] == "animation"));

    // Component graphs are a different kind, and both come back when no kind is named.
    let result = harness.call("graph.list", json!({ "kind": "component" }));
    assert!(
        ok(&result)["graphs"]
            .as_array()
            .expect("graphs")
            .iter()
            .all(|graph| graph["kind"] == "component")
    );
    let result = harness.call("graph.list", json!({}));
    assert!(
        ok(&result)["graphs"]
            .as_array()
            .expect("graphs")
            .iter()
            .any(|graph| graph["kind"] == "animation")
    );
}

#[test]
fn every_character_argument_is_read_by_its_handler() {
    let (dir, _session, mut harness) = harness("character_arguments");
    write_human(&dir);
    write_pack(&dir);

    harness.call(
        "character.import_report",
        json!({ "path": "models/human.glb" }),
    );
    harness.call("character.inspect", json!({ "path": "models/human.glb" }));
    let guard = {
        let result = harness.call(
            "scene.create",
            json!({ "name": "Guard", "preset": "Empty" }),
        );
        ok(&result)["id"].as_i64().expect("an id")
    };
    harness.call("character.inspect", json!({ "entity": guard }));
    harness.call(
        "character.preview",
        json!({
            "path": "models/human.glb",
            "clip": "Walk",
            "time": 0.1,
            "playing": false,
            "morph": ARKIT_SHAPES[0],
            "weight": 0.25,
        }),
    );
    harness.call("character.preview", json!({ "entity": guard }));
    harness.call("character.preview", json!({ "close": true }));

    harness.call("creator.open", json!({}));
    harness.call("creator.state", json!({}));
    let result = harness.call("creator.open", json!({}));
    let slider = ok(&result)["sliderGroups"][0]["sliders"][0]["name"]
        .as_str()
        .expect("a slider")
        .to_owned();
    harness.call(
        "creator.set_slider",
        json!({ "name": slider, "value": 0.2 }),
    );
    harness.call(
        "creator.set_skin",
        json!({ "preset": "fair", "melanin": 0.2, "redness": 0.2, "roughness": 0.4 }),
    );
    harness.call(
        "creator.set_eyes",
        json!({ "colour": "brown", "tint": [0.2, 0.1, 0.05] }),
    );
    harness.call(
        "creator.set_hair",
        json!({ "groom": "bob", "root": [0.05, 0.03, 0.02], "tip": [0.1, 0.06, 0.03] }),
    );
    harness.call("creator.set_outfits", json!({ "outfits": [] }));
    harness.call("creator.undo", json!({}));
    harness.call("creator.redo", json!({}));
    harness.call("creator.save", json!({ "path": "scratch.creator.ron" }));
    let result = harness.call("creator.bake", json!({ "small": true, "place": "Ada" }));
    let stem = ok(&result)["stem"].as_str().expect("a stem").to_owned();
    harness.call(
        "creator.place",
        json!({
            "character": format!("{stem}.character.ron"),
            "name": "Ada2",
            "clip": "Walk",
        }),
    );
    // A performance needs one too, so the preview is opened again first.
    harness.call(
        "character.preview",
        json!({ "path": format!("{stem}.character.ron") }),
    );
    let performance = "(rate: 60.0, frames: [])";
    std::fs::write(dir.join("assets/smile.facecap.ron"), performance).unwrap();
    harness.call(
        "character.face",
        json!({ "path": "smile.facecap.ron", "time": 0.0 }),
    );

    assert_eq!(harness.server.unread_arguments(), Vec::<String>::new());
}

#[test]
fn the_character_table_is_sound() {
    let tools: Vec<_> = ackee_mcp::tools::characters::TOOLS.iter().collect();
    assert_eq!(ackee_mcp::desc::check_table(&tools), Vec::<String>::new());
}
