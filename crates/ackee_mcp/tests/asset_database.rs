//! The Phase 73 `assets.*` tools: the registry searched and followed both ways, the size map,
//! unused assets, validation, a move as one undo step with its redirect, fixing redirects, and
//! a bulk edit undone in one step.

mod support;

use serde_json::{Value, json};
use support::{failed, harness, ok};

fn paths(value: &Value, key: &str) -> Vec<String> {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("`{key}` in {value}"))
        .iter()
        .map(|item| item["path"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn png() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([10, 200, 30, 255]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

#[test]
fn the_registry_is_searched_and_followed_both_ways() {
    let (_dir, _session, mut harness) = harness("assetdb_find");
    let found = ok(&harness.call("assets.find", json!({ "types": ["Texture"] }))).clone();
    assert!(
        paths(&found, "assets").contains(&"textures/grid.png".to_owned()),
        "{found}"
    );
    let gold = ok(&harness.call("assets.find", json!({ "text": "gold" }))).clone();
    assert_eq!(paths(&gold, "assets"), ["materials/gold.material.ron"]);
    assert_eq!(gold["assets"][0]["kind"], "Material");
    assert_eq!(gold["assets"][0]["idStored"], false);

    let uses = ok(&harness.call("assets.references", json!({ "path": "level.ron" }))).clone();
    let used = paths(&uses, "references");
    assert!(used.contains(&"textures/grid.png".to_owned()), "{uses}");
    assert!(used.contains(&"models/robot.gltf".to_owned()), "{uses}");

    let users =
        ok(&harness.call("assets.dependents", json!({ "path": "textures/grid.png" }))).clone();
    assert!(
        paths(&users, "dependents").contains(&"level.ron".to_owned()),
        "{users}"
    );
    let all = ok(&harness.call(
        "assets.dependents",
        json!({ "path": "textures/grid.png", "all": true }),
    ))
    .clone();
    assert!(
        paths(&all, "all").contains(&"level.ron".to_owned()),
        "{all}"
    );
    let missing = failed(&harness.call("assets.references", json!({ "path": "nope.png" })));
    assert!(missing.contains("not an asset"), "{missing}");

    // The size map of the level counts the texture and the model under it.
    let size = ok(&harness.call("assets.size", json!({ "path": "level.ron" }))).clone();
    assert!(size["totalVideoMemory"].as_u64().unwrap() > 0, "{size}");
    assert!(
        size["totalVideoMemory"].as_u64() >= size["videoMemory"].as_u64(),
        "{size}"
    );
    assert_eq!(size["measured"], false, "nothing has been cooked");
}

#[test]
fn unused_assets_are_found() {
    let (dir, _session, mut harness) = harness("assetdb_unused");
    std::fs::write(dir.join("assets/textures/orphan.png"), png()).unwrap();
    let unused = ok(&harness.call("assets.unused", json!({}))).clone();
    let unused: Vec<&str> = unused["unused"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(unused.contains(&"textures/orphan.png"), "{unused:?}");
    assert!(!unused.contains(&"textures/grid.png"), "{unused:?}");
}

/// A rename through the tools is one undo step with everything it touched, and the redirect
/// it leaves is reported, then fixed.
#[test]
fn a_move_is_one_undo_step_and_its_redirect_is_fixed() {
    let (dir, _session, mut harness) = harness("assetdb_move");
    let assets = dir.join("assets");
    std::fs::write(
        assets.join("materials/floor.material.ron"),
        "(\n    texture: Some(\"textures/grid.png\"),\n)\n",
    )
    .unwrap();
    let moved = ok(&harness.call(
        "assets.move",
        json!({ "path": "textures/grid.png", "to": "textures/floors/grid.png" }),
    ))
    .clone();
    assert_eq!(moved["path"], "textures/floors/grid.png");
    assert_eq!(moved["redirects"], 1);
    assert!(
        moved["entities"].as_u64().unwrap() >= 1,
        "the open scene: {moved}"
    );
    assert!(
        moved["updated"]
            .as_array()
            .unwrap()
            .contains(&json!("materials/floor.material.ron")),
        "{moved}"
    );
    assert_eq!(moved["undo"], "Move Asset");
    assert!(assets.join("textures/floors/grid.png").is_file());
    assert!(assets.join("textures/grid.png.redirect.ron").is_file());
    assert!(
        assets.join("textures/floors/grid.png.meta.ron").is_file(),
        "the id goes along"
    );
    let floor = std::fs::read_to_string(assets.join("materials/floor.material.ron")).unwrap();
    assert!(floor.contains("\"textures/floors/grid.png\""), "{floor}");

    // One undo takes back the move, the rewrite, the side-car, the redirect and the scene.
    ok(&harness.call("scene.undo", json!({})));
    assert!(assets.join("textures/grid.png").is_file());
    assert!(!assets.join("textures/floors").exists());
    assert!(!assets.join("textures/grid.png.redirect.ron").exists());
    let floor = std::fs::read_to_string(assets.join("materials/floor.material.ron")).unwrap();
    assert!(floor.contains("\"textures/grid.png\""), "{floor}");
    ok(&harness.call("scene.redo", json!({})));
    assert!(assets.join("textures/floors/grid.png").is_file());

    // A file that names the old path is an error with its line, until the redirect is fixed.
    std::fs::write(
        assets.join("materials/late.material.ron"),
        "(\n    roughness: 0.5,\n    texture: Some(\"textures/grid.png\"),\n)\n",
    )
    .unwrap();
    let problems = ok(&harness.call(
        "assets.validate",
        json!({ "path": "materials/late.material.ron" }),
    ))
    .clone();
    assert_eq!(problems["errors"], 1, "{problems}");
    let problem = &problems["problems"][0];
    assert_eq!(problem["rule"], "redirected_reference");
    assert_eq!(problem["line"], 3);
    assert!(problem["fix"].as_str().unwrap().contains("fix-redirects"));

    let fixed = ok(&harness.call("assets.fix_redirects", json!({}))).clone();
    assert_eq!(fixed["removed"], 1);
    assert!(!assets.join("textures/grid.png.redirect.ron").exists());
    let late = std::fs::read_to_string(assets.join("materials/late.material.ron")).unwrap();
    assert!(late.contains("\"textures/floors/grid.png\""), "{late}");
    let clean = ok(&harness.call("assets.validate", json!({}))).clone();
    assert_eq!(clean["errors"], 0, "{clean}");
}

#[test]
fn a_bulk_edit_is_one_undo_step() {
    let (dir, _session, mut harness) = harness("assetdb_bulk");
    let assets = dir.join("assets");
    std::fs::write(assets.join("textures/a.png"), png()).unwrap();
    std::fs::write(assets.join("textures/b.png"), png()).unwrap();
    let tagged = ok(&harness.call(
        "assets.edit_many",
        json!({ "paths": ["textures/a.png", "textures/b.png", "materials/gold.material.ron"],
                "add_tag": "ui" }),
    ))
    .clone();
    assert_eq!(tagged["changed"], 3);
    assert_eq!(tagged["undo"], "Edit 3 Assets");
    let found = ok(&harness.call("assets.find", json!({ "tags": ["ui"] }))).clone();
    assert_eq!(
        paths(&found, "assets"),
        [
            "materials/gold.material.ron",
            "textures/a.png",
            "textures/b.png"
        ]
    );
    // A RON asset keeps it in its header; the pack never sees it.
    let gold = std::fs::read_to_string(assets.join("materials/gold.material.ron")).unwrap();
    assert!(gold.starts_with("//@ ("), "{gold}");
    ok(&harness.call("scene.undo", json!({})));
    let found = ok(&harness.call("assets.find", json!({ "tags": ["ui"] }))).clone();
    assert!(paths(&found, "assets").is_empty(), "{found}");
    assert!(!assets.join("textures/a.png.meta.ron").exists());

    // A texture setting on both, as one step, refused when the value is wrong.
    let set = ok(&harness.call(
        "assets.edit_many",
        json!({ "paths": ["textures/a.png", "textures/b.png"],
                "texture_setting": "max_size", "value": { "full": 4 } }),
    ))
    .clone();
    assert_eq!(set["changed"], 2);
    let settings = std::fs::read_to_string(assets.join("textures/a.png.texture.ron")).unwrap();
    assert!(settings.contains("full: Some(4)"), "{settings}");
    let wrong = failed(&harness.call(
        "assets.edit_many",
        json!({ "paths": ["textures/a.png"], "texture_setting": "max_size", "value": "big" }),
    ));
    assert!(wrong.contains("max_size"), "{wrong}");
    let both = failed(&harness.call(
        "assets.edit_many",
        json!({ "paths": ["textures/a.png"], "add_tag": "x", "licence": "CC0-1.0" }),
    ));
    assert!(both.contains("exactly one"), "{both}");
}
