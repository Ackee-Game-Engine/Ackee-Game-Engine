//! The `scene.*` tools against the Phase 3 demo level: reading it, editing it with undo, and
//! saving a file the editor itself would have written.

mod support;

use ackee_editor_core::{Editor, EditorOptions, Preset};
use ackee_engine::ecs::World;
use serde_json::{Value, json};
use support::{failed, harness, harness_with, ok, project, text};

/// The id of the first entity with a label.
fn id_of(rows: &Value, label: &str) -> i64 {
    rows.as_array()
        .expect("rows")
        .iter()
        .find(|row| row["label"] == label)
        .unwrap_or_else(|| panic!("no entity named {label} in {rows}"))["id"]
        .as_i64()
        .expect("an id")
}

fn rows(harness: &mut ackee_mcp::testing::Harness) -> Value {
    let result = harness.call("scene.hierarchy", json!({ "limit": 1000 }));
    ok(&result)["rows"].clone()
}

// ----- Reading -------------------------------------------------------------------------------

#[test]
fn the_hierarchy_is_the_editors() {
    let (_dir, _session, mut harness) = harness("hierarchy");
    let result = harness.call("scene.hierarchy", json!({ "limit": 1000 }));
    let listing = ok(&result);
    assert_eq!(listing["scene"]["path"], "level.ron");
    assert_eq!(listing["scene"]["dirty"], false);
    assert_eq!(listing["scene"]["globals"]["score"], 0.0);
    assert!(listing["scene"]["environment"]["exposure"].is_number());

    let rows = &listing["rows"];
    let labels: Vec<&str> = rows
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["label"].as_str())
        .collect();
    for expected in ["Sun", "Camera", "Floor", "WallNorth", "Platform"] {
        assert!(labels.contains(&expected), "{expected} in {labels:?}");
    }
    // Parents come before their children.
    let depths: Vec<u64> = rows
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["depth"].as_u64())
        .collect();
    assert_eq!(depths.first(), Some(&0));

    // A prefab instance says which prefab it came from.
    let wall = rows
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["label"] == "WallNorth")
        .expect("WallNorth");
    assert_eq!(wall["prefab"], "prefabs/block.ron");
    assert_eq!(wall["editable"], true);
}

#[test]
fn an_entity_is_described_the_way_the_inspector_shows_it() {
    let (_dir, _session, mut harness) = harness("entity");
    let rows = rows(&mut harness);
    let camera = id_of(&rows, "Camera");

    let result = harness.call("scene.entity", json!({ "entity": camera }));
    let entity = ok(&result);
    assert_eq!(entity["label"], "Camera");
    assert_eq!(entity["kind"], "Camera");
    assert_eq!(entity["transform"]["position"][1], 5.0);
    assert!(entity["worldTransform"]["position"].is_array());
    // The description is the scene's own, so the camera's settings are all there.
    assert!(entity["description"]["camera"].is_object());
    assert_eq!(entity["description"]["camera"]["fov_degrees"], 60.0);

    let message = failed(&harness.call("scene.entity", json!({ "entity": 9_999_999 })));
    assert!(message.contains("no entity"), "{message}");
}

#[test]
fn the_scene_is_a_resource() {
    let (_dir, _session, mut harness) = harness("scene_resource");
    let read = harness.result("resources/read", json!({ "uri": "ackee://scene/current" }));
    let ron = read["contents"][0]["text"].as_str().expect("text");
    assert!(ron.contains("entities"), "{ron}");
    assert!(ron.contains("WallNorth"), "{ron}");
}

// ----- Editing -------------------------------------------------------------------------------

#[test]
fn entities_are_created_renamed_and_deleted_one_undo_step_each() {
    let (_dir, _session, mut harness) = harness("create");
    let before = rows(&mut harness).as_array().expect("rows").len();

    let result = harness.call(
        "scene.create",
        json!({ "preset": "Point Light", "name": "Lamp", "position": [1.0, 2.0, 3.0] }),
    );
    let created = ok(&result);
    let lamp = created["id"].as_i64().expect("an id");
    assert_eq!(created["name"], "Lamp");

    let result = harness.call("scene.entity", json!({ "entity": lamp }));
    assert_eq!(ok(&result)["transform"]["position"], json!([1.0, 2.0, 3.0]));

    // A name that is taken is made unique, as the Create menu does.
    let result = harness.call("scene.create", json!({ "preset": "Cube", "name": "Lamp" }));
    assert_ne!(ok(&result)["name"], "Lamp");

    let result = harness.call("scene.rename", json!({ "entity": lamp, "name": "Lantern" }));
    assert_eq!(ok(&result)["name"], "Lantern");

    let result = harness.call("scene.history", json!({}));
    let history = ok(&result);
    assert_eq!(history["undo"], "Rename");
    assert_eq!(history["dirty"], true);
    assert!(
        history["stack"]
            .as_array()
            .expect("a stack")
            .iter()
            .any(|label| label == "Create Point Light"),
        "{history}"
    );

    // Each call undoes on its own.
    let result = harness.call("scene.undo", json!({}));
    assert_eq!(ok(&result)["applied"], "Rename");
    let result = harness.call("scene.entity", json!({ "entity": lamp }));
    assert_eq!(ok(&result)["label"], "Lamp");
    let result = harness.call("scene.redo", json!({}));
    assert_eq!(ok(&result)["applied"], "Rename");

    let result = harness.call("scene.delete", json!({ "entity": lamp }));
    assert_eq!(ok(&result)["deleted"], lamp);
    assert!(failed(&harness.call("scene.entity", json!({ "entity": lamp }))).contains("no entity"));

    // Undoing everything gets the scene back.
    while harness.call("scene.undo", json!({}))["isError"] == false {}
    assert_eq!(rows(&mut harness).as_array().expect("rows").len(), before);
    let message = failed(&harness.call("scene.undo", json!({})));
    assert!(message.contains("nothing to undo"), "{message}");
}

#[test]
fn an_entity_moves_in_local_and_world_space() {
    let (_dir, _session, mut harness) = harness("transform");
    let rows = rows(&mut harness);
    let platform = id_of(&rows, "Platform");

    let result = harness.call(
        "scene.set_transform",
        json!({ "entity": platform, "position": [1.0, 2.0, 3.0], "rotation": [0.0, 90.0, 0.0] }),
    );
    let moved = ok(&result);
    assert_eq!(moved["transform"]["position"], json!([1.0, 2.0, 3.0]));
    // The angles come back as the scene file writes them.
    let yaw = moved["transform"]["rotation"][1]
        .as_f64()
        .expect("a number");
    assert!((yaw - 90.0).abs() < 0.01, "{moved}");
    // Scale was left out, so it is unchanged.
    assert_eq!(moved["transform"]["scale"], json!([4.0, 2.0, 4.0]));

    // A child moved in world space lands where it was asked to.
    let result = harness.call(
        "scene.create_in",
        json!({ "parent": platform, "preset": "Point Light", "name": "Child" }),
    );
    let lamp = ok(&result)["id"].as_i64().expect("an id");
    harness.call(
        "scene.set_transform",
        json!({ "entity": lamp, "position": [0.0, 10.0, 0.0], "world": true }),
    );
    let result = harness.call("scene.entity", json!({ "entity": lamp }));
    let world = &ok(&result)["worldTransform"]["position"];
    assert!(
        (world[1].as_f64().expect("y") - 10.0).abs() < 0.001,
        "{world}"
    );

    let message = failed(&harness.call(
        "scene.set_transform",
        json!({ "entity": platform, "position": [1.0, 2.0] }),
    ));
    assert!(message.contains("three numbers"), "{message}");
}

#[test]
fn entities_are_reparented_reordered_and_duplicated() {
    let (_dir, _session, mut harness) = harness("move");
    let listing = rows(&mut harness);
    let platform = id_of(&listing, "Platform");
    let ramp = id_of(&listing, "Ramp");

    harness.call(
        "scene.reparent",
        json!({ "entities": [ramp], "where": "into", "target": platform }),
    );
    let result = harness.call("scene.entity", json!({ "entity": ramp }));
    assert_eq!(ok(&result)["parent"], platform);
    let result = harness.call("scene.entity", json!({ "entity": platform }));
    assert!(
        ok(&result)["children"]
            .as_array()
            .expect("children")
            .contains(&json!(ramp))
    );

    // Back out to the top level.
    harness.call(
        "scene.reparent",
        json!({ "entities": [ramp], "where": "into" }),
    );
    let result = harness.call("scene.entity", json!({ "entity": ramp }));
    assert!(ok(&result).get("parent").is_none(), "{result}");

    let message = failed(&harness.call(
        "scene.reparent",
        json!({ "entities": [ramp], "where": "before" }),
    ));
    assert!(message.contains("needs a `target`"), "{message}");

    let result = harness.call("scene.reorder", json!({ "from": 0, "to": 2 }));
    assert!(ok(&result)["order"].as_array().expect("an order").len() > 2);

    let result = harness.call("scene.duplicate", json!({ "entity": platform }));
    let copy = ok(&result);
    assert_ne!(copy["id"], json!(platform));
    assert_ne!(copy["name"], "Platform");
}

#[test]
fn prefabs_and_materials_are_placed_and_assigned() {
    let (_dir, _session, mut harness) = harness("assets_in_scene");
    let result = harness.call(
        "scene.instantiate",
        json!({ "asset": "prefabs/block.ron", "position": [0.0, 3.0, 0.0] }),
    );
    let block = ok(&result)["id"].as_i64().expect("an id");
    let result = harness.call("scene.entity", json!({ "entity": block }));
    assert_eq!(ok(&result)["prefab"], "prefabs/block.ron");

    let result = harness.call(
        "scene.assign_material",
        json!({ "entity": block, "material": "materials/gold.material.ron" }),
    );
    assert_eq!(
        ok(&result)["material"]["asset"],
        "materials/gold.material.ron"
    );

    let floor = id_of(&rows(&mut harness), "Floor");
    let result = harness.call(
        "scene.assign_texture",
        json!({ "entity": floor, "texture": "textures/grid.png" }),
    );
    assert_eq!(ok(&result)["material"]["texture"], "textures/grid.png");

    let message = failed(&harness.call("scene.instantiate", json!({ "asset": "../outside.ron" })));
    assert!(message.contains("stay inside it"), "{message}");
}

/// The weather tools: a scene without weather says so, setting a field gives it one, and a
/// preset is *named* in the scene rather than copied into it.
#[test]
fn the_weather_is_read_and_set_through_the_scene() {
    let (_dir, _session, mut harness) = harness("weather");
    let empty = ok(&harness.call("scene.weather_get", json!({}))).clone();
    assert_eq!(empty["weather"], false, "the demo level has no weather");

    // A call with nothing to do changes nothing, as `scene.set_environment` does.
    let nothing = ok(&harness.call("scene.weather_set", json!({}))).clone();
    assert_eq!(nothing["weather"], false);

    let set = ok(&harness.call(
        "scene.weather_set",
        json!({ "weather": { "time_of_day": 6.5, "cloud_cover": 0.75 } }),
    ))
    .clone();
    assert_eq!(set["weather"], true, "setting a field gives the scene one");
    assert_eq!(
        set["live"], false,
        "nothing is playing, so this is the file"
    );
    assert_eq!(set["state"]["time_of_day"], 6.5);
    assert_eq!(set["state"]["cloud_cover"], 0.75);
    // Fields left out keep the defaults the section starts with.
    assert_eq!(set["state"]["latitude"], 45.0);
    // No `fields` block: a scene file's weather is settled, so a target per field would be
    // ten rows saying nothing.
    assert!(set.get("fields").is_none(), "{set}");

    let storm = ok(&harness.call("scene.weather_set", json!({ "preset": "storm" }))).clone();
    assert_eq!(storm["preset"], "storm");
    assert_eq!(storm["state"]["time_of_day"], 6.5, "the clock is kept");
    assert!(
        storm["state"].get("preset_applied").is_none(),
        "the scene names the preset and the load applies it, which is what an absent `preset_applied` means: {storm}"
    );
    let read = ok(&harness.call("scene.weather_get", json!({}))).clone();
    assert_eq!(read, storm, "reading it back says the same thing");

    let message =
        failed(&harness.call("scene.weather_set", json!({ "weather": { "humidity": 1 } })));
    assert!(message.contains("has no `humidity`"), "{message}");
    assert!(message.contains("cloud_cover"), "{message}");
    let message = failed(&harness.call(
        "scene.weather_set",
        json!({ "weather": { "time_of_day": "dusk" } }),
    ));
    assert!(message.contains("invalid weather"), "{message}");

    // Every change was one undo step, so the scene can be put back.
    for _ in 0..2 {
        ok(&harness.call("scene.undo", json!({})));
    }
    let undone = ok(&harness.call("scene.weather_get", json!({}))).clone();
    assert_eq!(undone["weather"], false, "undone back to no weather");
}

/// Phase 22's settings are environment fields like the rest: an assistant turns the upscaler
/// on, picks a quality and a sharpness, is told the names it got wrong, and undoes it all.
#[test]
fn the_upscaler_is_set_through_the_environment() {
    let (_dir, _session, mut harness) = harness("upscaler");
    let before = ok(&harness.call("scene.set_environment", json!({}))).clone();
    assert!(
        before.get("anti_aliasing").is_none(),
        "a field at its default is left out: {before}"
    );

    let result = harness.call(
        "scene.set_environment",
        json!({ "environment": {
            "anti_aliasing": "Fsr",
            "upscaler_quality": "Performance",
            "sharpness": 0.25,
        } }),
    );
    let after = ok(&result);
    assert_eq!(after["anti_aliasing"], "Fsr");
    assert_eq!(after["upscaler_quality"], "Performance");
    assert_eq!(after["sharpness"], 0.25);
    // The other upscaler, the quality it already has kept.
    let result = harness.call(
        "scene.set_environment",
        json!({ "environment": { "anti_aliasing": "Dlss" } }),
    );
    let after = ok(&result);
    assert_eq!(after["anti_aliasing"], "Dlss");
    assert_eq!(after["upscaler_quality"], "Performance");

    let message = failed(&harness.call(
        "scene.set_environment",
        json!({ "environment": { "anti_aliasing": "Xess" } }),
    ));
    assert!(message.contains("invalid environment"), "{message}");
    let message = failed(&harness.call(
        "scene.set_environment",
        json!({ "environment": { "upscaler_quality": "Ultra" } }),
    ));
    assert!(message.contains("invalid environment"), "{message}");
    let message = failed(&harness.call(
        "scene.set_environment",
        json!({ "environment": { "sharpness": 1.5 } }),
    ));
    assert!(message.contains("sharpness is 0 to 1"), "{message}");
    let message = failed(&harness.call(
        "scene.set_environment",
        json!({ "environment": { "upscaler": "Fsr" } }),
    ));
    assert!(
        message.contains("has no `upscaler`") && message.contains("upscaler_quality"),
        "the names it does have are listed: {message}"
    );

    // Two edits, two undo steps, and the scene is as it was.
    for _ in 0..2 {
        ok(&harness.call("scene.undo", json!({})));
    }
    let undone = ok(&harness.call("scene.set_environment", json!({}))).clone();
    assert_eq!(undone, before);
}

#[test]
fn the_scenes_environment_and_globals_are_changed_in_place() {
    let (_dir, _session, mut harness) = harness("environment");
    // With no argument nothing changes and the settings come back.
    let result = harness.call("scene.set_environment", json!({}));
    let before = ok(&result).clone();
    let result = harness.call("scene.history", json!({}));
    assert_eq!(ok(&result)["dirty"], false);

    let result = harness.call(
        "scene.set_environment",
        json!({ "environment": { "exposure": 1.5, "dynamic_gi": true, "seed": 7 } }),
    );
    let after = ok(&result);
    assert_eq!(after["exposure"], 1.5);
    assert_eq!(after["dynamic_gi"], true);
    assert_eq!(after["seed"], 7);
    // Fields that were left out are kept.
    assert_eq!(after["gravity"], before["gravity"]);

    let message = failed(&harness.call(
        "scene.set_environment",
        json!({ "environment": { "glow": 2 } }),
    ));
    assert!(message.contains("has no `glow`"), "{message}");
    let message = failed(&harness.call(
        "scene.set_environment",
        json!({ "environment": { "exposure": "bright" } }),
    ));
    assert!(message.contains("invalid environment"), "{message}");

    let result = harness.call(
        "scene.set_globals",
        json!({ "globals": { "score": 3.0, "lives": 5.0 } }),
    );
    let globals = ok(&result);
    assert_eq!(globals["score"], 3.0);
    assert_eq!(globals["lives"], 5.0);
    // The table is replaced whole, so a global left out is gone.
    assert!(globals.get("camera_yaw").is_none(), "{globals}");

    let message = failed(&harness.call(
        "scene.set_globals",
        json!({ "globals": { "score": "lots" } }),
    ));
    assert!(message.contains("not a number"), "{message}");
}

/// ADR 0156: the game's rules are listed with what switches them, and a switch while editing is
/// the scene's `rules` map, one undo step.
#[test]
fn rules_are_listed_and_switched_in_the_scene() {
    let (_dir, _session, mut harness) = harness("rules_tools");
    let result = harness.call("scene.rules", json!({}));
    let rules = ok(&result)["rules"].as_array().expect("an array").clone();
    let physics = rules
        .iter()
        .find(|r| r["name"] == "physics")
        .expect("the engine's physics is a rule");
    assert_eq!(physics["stage"], "FixedUpdate");
    assert_eq!(physics["module"], Value::Null);
    assert_eq!(physics["on"], true);

    let result = harness.call("scene.set_rule", json!({ "name": "physics", "on": false }));
    let rule = ok(&result);
    assert_eq!(rule["on"], false);
    assert_eq!(rule["scene"], false);
    let history = ok(&harness.call("scene.history", json!({}))).clone();
    assert_eq!(history["undo"], "Rule");
    harness.call("scene.undo", json!({}));
    let result = harness.call("scene.rules", json!({}));
    let physics = ok(&result)["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "physics")
        .cloned()
        .unwrap();
    assert_eq!(physics["on"], true);
    assert_eq!(physics["scene"], Value::Null);

    let message = failed(&harness.call("scene.set_rule", json!({ "name": "fysics" })));
    assert!(message.contains("no rule is called `fysics`"), "{message}");
}

/// ADR 0159: the scene's rules file is made, changed and taken apart through the tools.
#[test]
fn data_rules_are_written_to_the_scenes_rules_file() {
    let (dir, _session, mut harness) = harness("data_rules_tools");
    let listed = ok(&harness.call("scene.data_rules", json!({}))).clone();
    assert_eq!(listed["file"], Value::Null);
    assert_eq!(listed["rules"], json!([]));

    let rule = json!({
        "name": "open", "call": "game.open", "trigger": "event", "subject": "door.knock",
        "with": ["Door"], "params": { "speed": 2.0 },
    });
    let made = ok(&harness.call("scene.set_data_rule", rule)).clone();
    // Written although no module has the function, and it says so.
    assert!(
        made["problem"].as_str().unwrap().contains("`game.open`"),
        "{made}"
    );
    let listed = ok(&harness.call("scene.data_rules", json!({}))).clone();
    let file = listed["file"]
        .as_str()
        .expect("the scene has a file now")
        .to_owned();
    assert!(file.ends_with(".data_rules.ron"), "{file}");
    assert_eq!(listed["rules"][0]["subject"], "door.knock");
    assert_eq!(listed["rules"][0]["params"]["speed"], 2.0);

    let renamed = json!({ "name": "knock", "call": "game.open", "replaces": "open" });
    ok(&harness.call("scene.set_data_rule", renamed));
    let listed = ok(&harness.call("scene.data_rules", json!({}))).clone();
    assert_eq!(listed["rules"].as_array().unwrap().len(), 1);
    assert_eq!(listed["rules"][0]["trigger"], "every_run");
    harness.call("scene.undo", json!({}));
    let listed = ok(&harness.call("scene.data_rules", json!({}))).clone();
    assert_eq!(listed["rules"][0]["name"], "open");

    let message = failed(&harness.call(
        "scene.set_data_rule",
        json!({ "name": "x", "call": "game.open", "trigger": "added" }),
    ));
    assert!(message.contains("needs a `subject`"), "{message}");
    ok(&harness.call("scene.remove_data_rule", json!({ "name": "open" })));
    let message = failed(&harness.call("scene.remove_data_rule", json!({ "name": "open" })));
    assert!(message.contains("no rule is called `open`"), "{message}");
    let listed = ok(&harness.call("scene.set_rules_file", json!({}))).clone();
    assert_eq!(listed["file"], Value::Null);
    drop(dir);
}

// ----- Saving --------------------------------------------------------------------------------

/// The roadmap's test: a scene edited through the tools saves byte for byte what the editor
/// itself would have written for the same edits.
#[test]
fn a_scene_saved_through_the_tools_matches_the_editors_own_save() {
    let (dir, _session, mut harness) = harness("save_tools");
    let rows = rows(&mut harness);
    let platform = id_of(&rows, "Platform");
    harness.call(
        "scene.set_transform",
        json!({ "entity": platform, "position": [1.5, 2.0, -3.0] }),
    );
    harness.call(
        "scene.rename",
        json!({ "entity": platform, "name": "Dais" }),
    );
    harness.call(
        "scene.create",
        json!({ "preset": "Point Light", "name": "Lamp", "position": [0.0, 4.0, 0.0] }),
    );
    harness.call(
        "scene.set_globals",
        json!({ "globals": { "score": 0.0, "camera_yaw": 0.0, "lives": 3.0 } }),
    );
    let result = harness.call("scene.save", json!({}));
    assert_eq!(ok(&result)["path"], "level.ron");
    let through_tools = std::fs::read(dir.join("assets/level.ron")).unwrap();

    // The same edits, straight through the editor.
    let other = project("save_editor");
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            project: Some(other.clone()),
            ..EditorOptions::default()
        },
    )
    .expect("the editor opens");
    let platform = editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == "Platform")
        .expect("Platform")
        .entity;
    let mut transform = editor.transform(platform).expect("a transform");
    transform.translation = ackee_engine::core::math::Vec3::new(1.5, 2.0, -3.0);
    editor.set_transform(platform, transform, None).unwrap();
    editor.end_interaction();
    editor.rename(platform, "Dais").unwrap();
    let mut lamp = Preset::PointLight.entity();
    lamp.name = Some("Lamp".into());
    lamp.transform.translation = [0.0, 4.0, 0.0];
    editor.create(lamp, "Create Point Light").unwrap();
    editor
        .set_globals(
            [
                ("score".to_string(), 0.0),
                ("camera_yaw".to_string(), 0.0),
                ("lives".to_string(), 3.0),
            ]
            .into_iter()
            .collect(),
        )
        .unwrap();
    editor.save().expect("the editor saves");
    let through_editor = std::fs::read(other.join("assets/level.ron")).unwrap();

    assert_eq!(
        String::from_utf8_lossy(&through_tools),
        String::from_utf8_lossy(&through_editor),
        "the tools save what the editor would have"
    );
}

#[test]
fn save_as_stays_in_the_asset_root() {
    let (dir, _session, mut harness) = harness("save_as");
    let result = harness.call("scene.save_as", json!({ "file_name": "copy" }));
    assert_eq!(ok(&result)["path"], "copy.ron");
    assert!(dir.join("assets/copy.ron").exists());

    for name in ["../escape", "sub/dir.ron", ""] {
        let message = failed(&harness.call("scene.save_as", json!({ "file_name": name })));
        assert!(
            message.contains("not a valid file name"),
            "{name}: {message}"
        );
    }
}

#[test]
fn another_scene_opens_only_when_the_current_one_is_safe() {
    let (_dir, _session, mut harness) = harness("open");
    harness.call("scene.save_as", json!({ "file_name": "other" }));
    harness.call("scene.create", json!({ "preset": "Cube" }));

    let message = failed(&harness.call("scene.open", json!({ "path": "level.ron" })));
    assert!(message.contains("unsaved changes"), "{message}");

    let result = harness.call(
        "scene.open",
        json!({ "path": "level.ron", "discard": true }),
    );
    let opened = ok(&result);
    assert_eq!(opened["scene"]["path"], "level.ron");
    assert_eq!(opened["scene"]["dirty"], false);
}

// ----- Components ----------------------------------------------------------------------------

/// With the demo's Rust module loaded, the components the level names are reflected, so their
/// properties can be read, written and reset.
#[test]
fn components_and_their_properties_go_through_reflection() {
    let (_dir, _session, mut harness) = harness_with("components", vec![support::demo_module()]);
    let rows = rows(&mut harness);
    let manager = id_of(&rows, "GameManager");

    let result = harness.call("scene.entity", json!({ "entity": manager }));
    let components = ok(&result)["components"].clone();
    let score = components
        .as_array()
        .expect("components")
        .iter()
        .find(|component| component["type"] == "ScoreManager")
        .expect("ScoreManager");
    assert_eq!(score["language"], "Rust 2024");
    let total = score["properties"]
        .as_array()
        .expect("properties")
        .iter()
        .find(|property| property["name"] == "total")
        .expect("total");
    assert_eq!(total["value"].as_f64(), Some(6.0));
    assert_eq!(total["overridden"], true);
    assert!(total["type"]["name"].is_string(), "{total}");

    let result = harness.call(
        "scene.set_property",
        json!({
            "entity": manager,
            "component": "ScoreManager",
            "property": "total",
            "value": 9,
        }),
    );
    assert_eq!(ok(&result)["value"].as_f64(), Some(9.0));

    let result = harness.call(
        "scene.reset_property",
        json!({ "entity": manager, "component": "ScoreManager", "property": "total" }),
    );
    assert_eq!(ok(&result)["overridden"], false);

    // A value of the wrong shape is refused with the property's own type in the message.
    let message = failed(&harness.call(
        "scene.set_property",
        json!({
            "entity": manager,
            "component": "ScoreManager",
            "property": "total",
            "value": "nine",
        }),
    ));
    assert!(message.contains("`value`"), "{message}");

    let message = failed(&harness.call(
        "scene.set_property",
        json!({
            "entity": manager,
            "component": "ScoreManager",
            "property": "nope",
            "value": 1,
        }),
    ));
    assert!(message.contains("no property `nope`"), "{message}");

    // Adding and removing a component.
    let floor = id_of(&rows, "Floor");
    let result = harness.call(
        "scene.add_component",
        json!({ "entity": floor, "type": "ScoreManager" }),
    );
    assert_eq!(ok(&result)["type"], "ScoreManager");
    let result = harness.call(
        "scene.remove_component",
        json!({ "entity": floor, "type": "ScoreManager" }),
    );
    assert_eq!(ok(&result)["removed"], "ScoreManager");
    let result = harness.call("scene.entity", json!({ "entity": floor }));
    assert!(
        !ok(&result)["components"]
            .as_array()
            .expect("components")
            .iter()
            .any(|component| component["type"] == "ScoreManager"),
        "the component is gone: {result}"
    );

    // A scene may name a component whose module is not loaded (that is what hot reload
    // rests on), so the editor takes it; it simply has nothing to reflect.
    let result = harness.call(
        "scene.add_component",
        json!({ "entity": floor, "type": "NoSuchComponent" }),
    );
    let unknown = ok(&result);
    assert_eq!(unknown["type"], "NoSuchComponent");
    assert!(
        unknown["properties"]
            .as_array()
            .expect("properties")
            .is_empty()
    );
    assert!(unknown.get("language").is_none(), "{unknown}");
}

// ----- Engine sections, prefabs and finding -----------------------------------------------------

/// A light added to an entity that had none, one field of it changed, and taken off again:
/// three undo steps, each read back in the shape `scene.entity` reports.
#[test]
fn a_section_is_added_merged_and_removed() {
    let (_dir, _session, mut harness) = harness("set_section");
    let result = harness.call("scene.create", json!({ "preset": "Empty", "name": "Lamp" }));
    let lamp = ok(&result)["id"].as_i64().expect("an id");

    let result = harness.call(
        "scene.set_section",
        json!({
            "entity": lamp,
            "section": "point_light",
            "value": { "color": [1.0, 0.75, 0.5], "intensity": 1200.0, "range": 12.0 },
        }),
    );
    let set = ok(&result);
    assert_eq!(set["section"], "point_light");
    assert_eq!(set["value"]["intensity"], 1200.0);
    assert!(set.get("fromPrefab").is_none(), "not an instance: {set}");
    let result = harness.call("scene.entity", json!({ "entity": lamp }));
    let light = &ok(&result)["description"]["point_light"];
    assert_eq!(light["range"], 12.0);
    // Fields the call left out took the section's defaults.
    assert_eq!(light["temperature"], 6500.0, "{light}");

    // Merging changes one field and keeps the rest.
    let result = harness.call(
        "scene.set_section",
        json!({
            "entity": lamp,
            "section": "point_light",
            "value": { "intensity": 4000.0 },
            "merge": true,
        }),
    );
    let merged = &ok(&result)["value"];
    assert_eq!(merged["intensity"], 4000.0);
    assert_eq!(merged["range"], 12.0);
    assert_eq!(merged["color"], json!([1.0, 0.75, 0.5]));

    // `null` removes the section; leaving `value` out is not the same thing.
    let message = failed(&harness.call(
        "scene.set_section",
        json!({ "entity": lamp, "section": "point_light" }),
    ));
    assert!(message.contains("`value` is required"), "{message}");
    let result = harness.call(
        "scene.set_section",
        json!({ "entity": lamp, "section": "point_light", "value": null }),
    );
    assert!(ok(&result).get("value").is_none(), "{result}");
    let result = harness.call("scene.entity", json!({ "entity": lamp }));
    assert!(ok(&result)["description"].get("point_light").is_none());

    // Each call was a step of its own.
    let result = harness.call("scene.undo", json!({}));
    assert_eq!(ok(&result)["applied"], "Set point_light");
    let result = harness.call("scene.entity", json!({ "entity": lamp }));
    assert_eq!(
        ok(&result)["description"]["point_light"]["intensity"],
        4000.0
    );
    harness.call("scene.undo", json!({}));
    let result = harness.call("scene.entity", json!({ "entity": lamp }));
    assert_eq!(
        ok(&result)["description"]["point_light"]["intensity"],
        1200.0
    );
}

/// The shapes a level builder uses most: a capsule collider and a kinematic body, a glTF
/// mesh, and an enum variant swapped by a merge.
#[test]
fn colliders_bodies_and_meshes_take_their_enums_as_serde_writes_them() {
    let (_dir, _session, mut harness) = harness("set_section_enums");
    let result = harness.call(
        "scene.create",
        json!({ "preset": "Empty", "name": "Guard" }),
    );
    let guard = ok(&result)["id"].as_i64().expect("an id");

    let result = harness.call(
        "scene.set_section",
        json!({
            "entity": guard,
            "section": "collider",
            "value": { "shape": { "Capsule": { "half_height": 0.625, "radius": 0.375 } } },
        }),
    );
    let collider = &ok(&result)["value"];
    assert_eq!(collider["shape"]["Capsule"]["radius"], 0.375);
    let result = harness.call(
        "scene.set_section",
        json!({ "entity": guard, "section": "rigid_body", "value": { "kind": "Kinematic" } }),
    );
    assert_eq!(ok(&result)["value"]["kind"], "Kinematic");
    let result = harness.call(
        "scene.set_section",
        json!({ "entity": guard, "section": "mesh", "value": { "Gltf": "models/robot.gltf" } }),
    );
    assert_eq!(ok(&result)["value"], json!({ "Gltf": "models/robot.gltf" }));

    // A merge that names another variant replaces the shape rather than mixing the two.
    let result = harness.call(
        "scene.set_section",
        json!({
            "entity": guard,
            "section": "collider",
            "value": { "shape": { "Ball": { "radius": 0.5 } }, "friction": 0.25 },
            "merge": true,
        }),
    );
    let collider = &ok(&result)["value"];
    assert_eq!(collider["shape"], json!({ "Ball": { "radius": 0.5 } }));
    assert_eq!(collider["friction"], 0.25);

    // What `scene.entity` reports goes straight back in: read, change, write.
    let result = harness.call("scene.entity", json!({ "entity": guard }));
    let mut body = ok(&result)["description"]["rigid_body"].clone();
    body["linear_damping"] = json!(0.5);
    let result = harness.call(
        "scene.set_section",
        json!({ "entity": guard, "section": "rigid_body", "value": body }),
    );
    assert_eq!(ok(&result)["value"], body);

    // The ron the editor saves is the one the scene loader reads.
    let read = harness.result("resources/read", json!({ "uri": "ackee://scene/current" }));
    let ron = read["contents"][0]["text"].as_str().expect("text");
    assert!(ron.contains("Kinematic"), "{ron}");
    assert!(ron.contains("Ball"), "{ron}");

    // Errors name the section and say what serde found wrong.
    let message = failed(&harness.call(
        "scene.set_section",
        json!({ "entity": guard, "section": "mesh", "value": "Pyramid" }),
    ));
    assert!(
        message.contains("invalid `mesh`") && message.contains("Pyramid"),
        "{message}"
    );
    let message = failed(&harness.call(
        "scene.set_section",
        json!({ "entity": guard, "section": "rigid_body", "value": { "kind": 3 } }),
    ));
    assert!(message.contains("invalid `rigid_body`"), "{message}");
    let message = failed(&harness.call(
        "scene.set_section",
        json!({ "entity": guard, "section": "point_light", "value": 3, "merge": true }),
    ));
    assert!(message.contains("`merge` needs"), "{message}");
}

/// On a prefab instance a section is an override, and what the prefab defines stays.
#[test]
fn a_section_on_a_prefab_instance_is_an_override() {
    let (_dir, _session, mut harness) = harness("set_section_prefab");
    let wall = id_of(&rows(&mut harness), "WallNorth");
    let result = harness.call(
        "scene.set_section",
        json!({ "entity": wall, "section": "mesh", "value": "Sphere" }),
    );
    let set = ok(&result);
    assert_eq!(set["value"], "Sphere");
    assert_eq!(set["fromPrefab"], true, "prefabs/block.ron has a mesh");
    let read = harness.result("resources/read", json!({ "uri": "ackee://scene/current" }));
    let ron = read["contents"][0]["text"].as_str().expect("text");
    assert!(ron.contains("Sphere"), "stored on the instance: {ron}");

    // The instance cannot take away the prefab's body: it is still there.
    let result = harness.call(
        "scene.set_section",
        json!({ "entity": wall, "section": "rigid_body", "value": null }),
    );
    assert_eq!(ok(&result)["value"]["kind"], "Fixed", "{result}");
    assert_eq!(ok(&result)["fromPrefab"], true);

    // A section the prefab does not have is the instance's own, and the loader keeps it.
    let result = harness.call(
        "scene.set_section",
        json!({
            "entity": wall,
            "section": "fog_volume",
            "value": { "fog": { "density": 0.25 } },
        }),
    );
    assert_eq!(ok(&result)["fromPrefab"], false, "{result}");
    assert_eq!(ok(&result)["value"]["fog"]["density"], 0.25, "{result}");
}

#[test]
fn an_entity_becomes_a_prefab_and_an_instance_of_it() {
    let (dir, _session, mut harness) = harness("make_prefab");
    let result = harness.call(
        "scene.create",
        json!({ "preset": "Cube", "name": "Lamp Post", "position": [3.0, 0.0, -2.0] }),
    );
    let post = ok(&result)["id"].as_i64().expect("an id");
    let result = harness.call(
        "scene.create_in",
        json!({ "parent": post, "preset": "Point Light", "name": "Bulb", "position": [0.0, 2.0, 0.0] }),
    );
    let bulb = ok(&result)["id"].as_i64().expect("an id");
    harness.call(
        "scene.set_section",
        json!({
            "entity": post,
            "section": "collider",
            "value": { "shape": { "Cylinder": { "half_height": 1.0, "radius": 0.1 } } },
        }),
    );
    let before = harness.call("scene.entity", json!({ "entity": post }));
    let world_before = ok(&before)["worldTransform"]["position"].clone();

    let result = harness.call(
        "scene.make_prefab",
        json!({ "entity": post, "path": "prefabs/lamp_post.ron" }),
    );
    let made = ok(&result);
    assert_eq!(made["path"], "prefabs/lamp_post.ron");
    assert_eq!(made["id"], post, "the instance keeps the entity's id");
    assert_eq!(made["name"], "Lamp Post");
    assert_eq!(made["replaced"], true);

    // The file is a prefab the scene format reads: the entity at the origin, its child, no
    // ids.
    let file = dir.join("assets/prefabs/lamp_post.ron");
    let text = std::fs::read_to_string(&file).expect("the prefab was written");
    let prefab: ackee_engine::scene::format::EntityDesc =
        ron::from_str(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
    assert_eq!(prefab.name.as_deref(), Some("Lamp Post"));
    assert_eq!(prefab.id, None);
    assert_eq!(prefab.transform.translation, [0.0; 3]);
    assert_eq!(prefab.children.len(), 1);
    assert_eq!(prefab.children[0].name.as_deref(), Some("Bulb"));
    assert_eq!(prefab.children[0].id, None);
    assert!(prefab.collider.is_some() && prefab.mesh.is_some());

    // The entity is an instance of it now, where it was, with the child the prefab's.
    let result = harness.call("scene.entity", json!({ "entity": post }));
    let instance = ok(&result);
    assert_eq!(instance["prefab"], "prefabs/lamp_post.ron");
    assert_eq!(instance["worldTransform"]["position"], world_before);
    assert_eq!(instance["children"].as_array().expect("children").len(), 1);
    let listing = rows(&mut harness);
    let bulb_row = listing
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["label"] == "Bulb")
        .expect("the bulb is still in the scene");
    assert_eq!(bulb_row["editable"], false, "it belongs to the prefab now");
    let result = harness.call("scene.entity", json!({ "entity": bulb }));
    assert!(failed(&result).contains("no entity"), "{result}");

    // Placing it again gives the same thing.
    let result = harness.call(
        "scene.instantiate",
        json!({ "asset": "prefabs/lamp_post.ron", "position": [0.0, 0.0, 5.0] }),
    );
    let copy = ok(&result)["id"].as_i64().expect("an id");
    let result = harness.call("scene.entity", json!({ "entity": copy }));
    assert_eq!(
        ok(&result)["children"].as_array().expect("children").len(),
        1
    );

    // An existing file is not written over by accident, nor anything outside the root.
    let message = failed(&harness.call(
        "scene.make_prefab",
        json!({ "entity": copy, "path": "prefabs/lamp_post.ron" }),
    ));
    assert!(message.contains("exists"), "{message}");
    let message = failed(&harness.call(
        "scene.make_prefab",
        json!({ "entity": copy, "path": "../outside.ron" }),
    ));
    assert!(message.contains("stay inside it"), "{message}");
    let message = failed(&harness.call(
        "scene.make_prefab",
        json!({ "entity": copy, "path": "prefabs/lamp_post.txt" }),
    ));
    assert!(message.contains(".ron"), "{message}");
    // An instance of a prefab cannot be written over that same prefab.
    let message = failed(&harness.call(
        "scene.make_prefab",
        json!({ "entity": copy, "path": "prefabs/lamp_post.ron", "overwrite": true }),
    ));
    assert!(message.contains("itself"), "{message}");

    // Undo puts the entity back as it was and takes the file away.
    harness.call("scene.undo", json!({})); // the placed copy
    let result = harness.call("scene.undo", json!({}));
    assert_eq!(ok(&result)["applied"], "Make Prefab");
    assert!(!file.exists(), "the file the call made went with it");
    let result = harness.call("scene.entity", json!({ "entity": bulb }));
    assert_eq!(ok(&result)["label"], "Bulb");
    let result = harness.call("scene.entity", json!({ "entity": post }));
    assert!(ok(&result).get("prefab").is_none(), "{result}");

    // Without `replace` the file is written and the entity left alone.
    let result = harness.call(
        "scene.make_prefab",
        json!({ "entity": post, "path": "prefabs/kit/post.ron", "replace": false }),
    );
    assert_eq!(ok(&result)["replaced"], false);
    assert!(dir.join("assets/prefabs/kit/post.ron").is_file());
    let result = harness.call("scene.entity", json!({ "entity": post }));
    assert!(ok(&result).get("prefab").is_none(), "{result}");
}

#[test]
fn entities_are_found_by_name() {
    let (_dir, _session, mut harness) = harness("find");
    let result = harness.call("scene.find", json!({ "name_contains": "wall" }));
    let found = ok(&result);
    assert_eq!(found["count"], 4, "{found}");
    let labels: Vec<&str> = found["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["label"].as_str())
        .collect();
    assert_eq!(labels, ["WallNorth", "WallSouth", "WallEast", "WallWest"]);
    assert!(found["rows"][0]["id"].is_i64());
    let result = harness.call("scene.find", json!({ "name_contains": "no such thing" }));
    assert_eq!(ok(&result)["count"], 0);
}

/// `scene.set_section` offers every section of an entity but the ones with tools of their
/// own. The destructuring pattern stops compiling when a field is added to `EntityDesc`,
/// which is the moment to add it to the table (or to the tools that own it).
#[test]
fn the_sections_are_every_field_of_an_entity_but_its_own_tools() {
    use ackee_engine::scene::format::EntityDesc;
    macro_rules! fields {
        ($($field:ident),* $(,)?) => {{
            let EntityDesc { $($field: _),* } = EntityDesc::default();
            vec![$(stringify!($field)),*]
        }};
    }
    let fields = fields!(
        id,
        name,
        prefab,
        transform,
        mesh,
        material,
        camera,
        directional_light,
        point_light,
        spot_light,
        rect_light,
        disc_light,
        light_probes,
        reflection_probe,
        planar_reflection,
        render_volume,
        sky_atmosphere,
        fog_volume,
        decal,
        terrain,
        streaming_source,
        rigid_body,
        collider,
        joint,
        character_controller,
        sprite,
        camera_2d,
        particles,
        effect,
        trail,
        property_animation,
        animator,
        character,
        socket,
        hair,
        cloth,
        ragdoll,
        replicated,
        wind_zone,
        nav_link,
        nav_area,
        reverb_zone,
        streaming_volume,
        blackboard,
        behaviour,
        perception,
        perceivable,
        vehicle,
        water_body,
        buoyancy,
        swimmer,
        room,
        portal,
        weather_volume,
        storm_cell,
        wind_motor,
        tags,
        attributes,
        smart_object,
        state_machine,
        abilities,
        camera_rig,
        cine_camera,
        pawn,
        tilemap,
        physics_2d,
        light_2d,
        skeleton_2d,
        world_canvas,
        destructible,
        soft_body,
        lens_flare,
        vat_crowd,
        impostor,
        blockout,
        spline,
        vertex_paint,
        procedural,
        world_partition,
        grid_layer,
        data_layer,
        painted_foliage,
        foliage_volume,
        components,
        children,
        level,
        made_from,
        traffic,
        gate,
        gate_progress,
        snap_points,
        road_network,
        driving_line,
        driver_agent,
        deformable,
        assembly,
        livery,
    );
    // `level` is the editor's own and `made_from` the engine's, and neither is written.
    let own_tools = [
        "id",
        "prefab",
        "transform",
        "components",
        "children",
        "level",
        "made_from",
    ];
    let mut expected: Vec<&str> = fields
        .into_iter()
        .filter(|field| !own_tools.contains(field))
        .collect();
    let mut sections = ackee_mcp::tools::scene::SECTIONS.to_vec();
    expected.sort_unstable();
    sections.sort_unstable();
    assert_eq!(sections, expected);
    // And each is spelled the way serde spells the field: a number is no section's value,
    // so one that is read as a field is refused, where an unknown key would be ignored.
    for section in ackee_mcp::tools::scene::SECTIONS {
        let mut object = serde_json::Map::new();
        object.insert((*section).to_owned(), json!(12345));
        let refused = serde_json::from_value::<EntityDesc>(Value::Object(object));
        assert!(refused.is_err(), "`{section}` is not a field of EntityDesc");
    }
}

/// `scene.set_section` sends the whole description through JSON, so every entity the samples
/// hold must come back from it unchanged. The tool checks this on every call as well; this
/// finds a section that does not survive before a client does.
#[test]
fn every_sample_entity_survives_a_trip_through_json() {
    use ackee_engine::scene::format::{EntityDesc, SceneFile};
    let samples = support::root().join("samples");
    let mut checked = 0;
    let mut check = |entity: &EntityDesc, file: &std::path::Path| {
        entity.visit(&mut |entity| {
            let value = serde_json::to_value(entity).expect("serializes");
            let back: EntityDesc = serde_json::from_value(value.clone())
                .unwrap_or_else(|error| panic!("{}: {error}\n{value}", file.display()));
            assert_eq!(&back, entity, "{} changed through JSON", file.display());
            checked += 1;
        });
    };
    for assets in std::fs::read_dir(&samples).expect("samples").flatten() {
        let assets = assets.path();
        if !assets.is_dir()
            || !assets
                .file_name()
                .is_some_and(|name| name.to_string_lossy().ends_with("_assets"))
        {
            continue;
        }
        for (dir, prefabs) in [
            (assets.clone(), false),
            (assets.join("levels"), false),
            (assets.join("prefabs"), true),
        ] {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for file in entries.flatten().map(|entry| entry.path()) {
                if file.extension().is_none_or(|ext| ext != "ron") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&file) else {
                    continue;
                };
                if prefabs {
                    if let Ok(entity) = ron::from_str::<EntityDesc>(&text) {
                        check(&entity, &file);
                    }
                } else if let Ok(scene) = SceneFile::parse(&text, &file) {
                    for entity in &scene.entities {
                        check(entity, &file);
                    }
                }
            }
        }
    }
    assert!(checked > 100, "only {checked} entities were found");
}

// ----- The table -----------------------------------------------------------------------------

#[test]
fn every_scene_argument_is_read_by_its_handler() {
    let (_dir, _session, mut harness) = harness("scene_arguments");
    let listing = rows(&mut harness);
    let platform = id_of(&listing, "Platform");
    let ramp = id_of(&listing, "Ramp");

    harness.call("scene.hierarchy", json!({ "offset": 0, "limit": 5 }));
    harness.call("scene.entity", json!({ "entity": platform }));
    harness.call("scene.history", json!({}));
    let result = harness.call(
        "scene.create",
        json!({ "preset": "Point Light", "name": "Lamp", "position": [0.0, 1.0, 0.0] }),
    );
    let lamp = result["structuredContent"]["id"].as_i64().expect("an id");
    harness.call(
        "scene.create_in",
        json!({ "parent": platform, "preset": "Cube", "name": "Child", "position": [0.0, 0.0, 0.0] }),
    );
    harness.call(
        "scene.instantiate",
        json!({ "asset": "prefabs/block.ron", "position": [0.0, 0.0, 0.0] }),
    );
    harness.call("scene.duplicate", json!({ "entity": lamp }));
    harness.call(
        "scene.set_transform",
        json!({
            "entity": platform,
            "position": [0.0, 0.0, 0.0],
            "rotation": [0.0, 0.0, 0.0],
            "scale": [1.0, 1.0, 1.0],
            "world": false,
        }),
    );
    harness.call("scene.rename", json!({ "entity": lamp, "name": "Lantern" }));
    harness.call("scene.find", json!({ "name_contains": "lan" }));
    harness.call(
        "scene.set_section",
        json!({
            "entity": lamp,
            "section": "point_light",
            "value": { "intensity": 900.0 },
            "merge": true,
        }),
    );
    harness.call(
        "scene.make_prefab",
        json!({
            "entity": lamp,
            "path": "prefabs/lantern.ron",
            "replace": true,
            "overwrite": false,
        }),
    );
    harness.call("scene.reorder", json!({ "from": 0, "to": 1 }));
    harness.call(
        "scene.reparent",
        json!({ "entities": [ramp], "where": "after", "target": platform }),
    );
    harness.call(
        "scene.assign_material",
        json!({ "entity": platform, "material": "materials/gold.material.ron" }),
    );
    harness.call(
        "scene.assign_texture",
        json!({ "entity": platform, "texture": "textures/grid.png" }),
    );
    harness.call(
        "scene.add_component",
        json!({ "entity": platform, "type": "ScoreManager" }),
    );
    harness.call(
        "scene.remove_component",
        json!({ "entity": platform, "type": "ScoreManager" }),
    );
    harness.call(
        "scene.set_property",
        json!({
            "entity": platform,
            "component": "ScoreManager",
            "property": "total",
            "value": 1,
        }),
    );
    harness.call(
        "scene.reset_property",
        json!({ "entity": platform, "component": "ScoreManager", "property": "total" }),
    );
    harness.call(
        "scene.set_environment",
        json!({ "environment": { "exposure": 1.0 } }),
    );
    harness.call("scene.set_globals", json!({ "globals": { "score": 0.0 } }));
    harness.call("scene.undo", json!({}));
    harness.call("scene.redo", json!({}));
    harness.call("scene.delete", json!({ "entity": lamp }));
    harness.call("scene.save", json!({}));
    harness.call("scene.save_as", json!({ "file_name": "copy.ron" }));
    harness.call(
        "scene.open",
        json!({ "path": "level.ron", "discard": true }),
    );
    assert_eq!(harness.server.unread_arguments(), Vec::<String>::new());
}

#[test]
fn the_scene_table_is_sound() {
    let tools: Vec<_> = ackee_mcp::tools::scene::TOOLS.iter().collect();
    assert_eq!(ackee_mcp::desc::check_table(&tools), Vec::<String>::new());
}

#[test]
fn nothing_that_changes_the_scene_is_offered_to_a_read_only_server() {
    use ackee_mcp::desc::Permission;
    use ackee_mcp::testing::Harness;
    use ackee_mcp::tools::scene::SceneTools;

    let (_dir, session) = support::session("scene_read_only");
    let mut harness = Harness::with(Box::new(SceneTools::new(session)), vec![Permission::Read]);
    harness.initialize();
    let names: Vec<String> = harness.result("tools/list", json!({}))["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_string))
        .collect();
    assert!(names.contains(&"scene.hierarchy".to_string()), "{names:?}");
    assert!(!names.contains(&"scene.create".to_string()), "{names:?}");
    let result = harness.call("scene.create", json!({ "preset": "Cube" }));
    assert!(text(&result).contains("`edit` permission"), "{result}");
}
