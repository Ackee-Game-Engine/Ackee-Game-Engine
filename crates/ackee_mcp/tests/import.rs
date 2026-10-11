//! The Phase 24 `assets.*` tools: importing from anywhere as one undo step, reimporting,
//! settings side-cars, reports, presets, and the asset libraries behind the `network`
//! permission, read from a recording rather than the internet.

mod support;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ackee_engine::asset::{MaterialData, MeshData, ModelData, Primitive};
use ackee_engine::core::math::{Mat4, Vec3};
use ackee_import::library::Fetch;
use ackee_mcp::desc::Permission;
use ackee_mcp::testing::Harness;
use serde_json::{Value, json};
use support::{failed, harness, ok, text};

// ----- Fixtures ----------------------------------------------------------------------------

/// A folder of "art" beside the scratch project, outside it, as a DCC export folder is.
fn art(name: &str) -> PathBuf {
    let dir = support::root()
        .join("target/ackee-test-scratch/mcp-art")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cubes(count: usize) -> ModelData {
    let mut model = ModelData::default();
    model.materials.push(MaterialData::default());
    for index in 0..count {
        model.primitives.push(Primitive::new(
            MeshData::cube(1.0),
            Some(0),
            Mat4::from_translation(Vec3::X * index as f32 * 2.0).to_cols_array_2d(),
        ));
    }
    model
}

fn write_glb(dir: &Path, name: &str, count: usize) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, ackee_engine::asset::export_glb(&cubes(count))).unwrap();
    path
}

fn png(rgb: [u8; 3]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

/// A source path as a call names it: absolute, with forward slashes.
fn named(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("an array: {value}"))
        .iter()
        .map(|item| item.as_str().unwrap_or_default().to_owned())
        .collect()
}

/// A recording of the two libraries: URL to bytes.
struct Recording(HashMap<String, Vec<u8>>);

impl Fetch for Recording {
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        self.0
            .get(url)
            .cloned()
            .ok_or_else(|| format!("not recorded: {url}"))
    }
}

/// Poly Haven with one texture set, answering a search for `asphalt` and one for an id it
/// does not have. ambientCG is not recorded, so it cannot be reached.
fn poly_haven() -> Recording {
    let mut r = HashMap::new();
    let body = |value: Value| serde_json::to_vec(&value).unwrap();
    r.insert(
        "https://api.polyhaven.com/assets?t=textures".into(),
        body(json!({
            "aerial_asphalt_01": {"name": "Aerial Asphalt 01", "download_count": 10,
                "authors": {"Rob Tuytel": "All"}, "max_resolution": [2048, 2048],
                "thumbnail_url": "https://cdn.polyhaven.com/a.png"},
        })),
    );
    r.insert(
        "https://api.polyhaven.com/search?q=asphalt&t=textures&limit=5".into(),
        body(json!({ "results": [{"slug": "aerial_asphalt_01", "score": 0.6}] })),
    );
    r.insert(
        "https://api.polyhaven.com/search?q=nope&t=textures&limit=50".into(),
        body(json!({ "results": [] })),
    );
    let maps = [
        ("Diffuse", "aerial_asphalt_01_diff_1k.png", [120, 110, 100]),
        ("nor_gl", "aerial_asphalt_01_nor_gl_1k.png", [128, 128, 255]),
        ("Rough", "aerial_asphalt_01_rough_1k.png", [200, 200, 200]),
    ];
    let mut files = serde_json::Map::new();
    for (map, file, rgb) in maps {
        let bytes = png(rgb);
        let url = format!("https://dl.polyhaven.org/{file}");
        files.insert(
            map.into(),
            json!({ "1k": { "png": { "url": url, "size": bytes.len() } } }),
        );
        r.insert(url, bytes);
    }
    r.insert(
        "https://api.polyhaven.com/files/aerial_asphalt_01".into(),
        body(Value::Object(files)),
    );
    Recording(r)
}

/// Poly Haven with one sky: a small real `.hdr`, which "Use as Sky" reads to calibrate it
/// and look for its sun (Phase 50g).
fn poly_haven_sky() -> Recording {
    let mut r = HashMap::new();
    let body = |value: Value| serde_json::to_vec(&value).unwrap();
    r.insert(
        "https://api.polyhaven.com/assets?t=hdris".into(),
        body(json!({
            "kloofendal_sky": {"name": "Kloofendal Sky", "download_count": 3,
                "authors": {"Greg Zaal": "All"}, "max_resolution": [1024, 512]},
        })),
    );
    let mut sky = Vec::new();
    image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
        16,
        8,
        image::Rgb([1.5, 1.0, 0.5]),
    ))
    .write_to(&mut std::io::Cursor::new(&mut sky), image::ImageFormat::Hdr)
    .unwrap();
    let url = "https://dl.polyhaven.org/kloofendal_sky_1k.hdr".to_owned();
    r.insert(
        "https://api.polyhaven.com/files/kloofendal_sky".into(),
        body(json!({ "hdri": { "1k": { "hdr": { "url": url, "size": sky.len() } } } })),
    );
    r.insert(url, sky);
    Recording(r)
}

fn tool_names(harness: &mut Harness) -> Vec<String> {
    let listed = harness.result("tools/list", json!({}));
    listed["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect()
}

// ----- Importing ---------------------------------------------------------------------------

#[test]
fn an_import_from_outside_the_project_is_one_undo_step_with_its_licence_and_entity() {
    let (dir, _session, mut harness) = harness("import_one");
    let art = art("import_one");
    let source = write_glb(&art, "crate.glb", 1);
    let before = harness.call("scene.hierarchy", json!({}));
    let entities = ok(&before)["entities"].as_u64().unwrap();

    let result = harness.call(
        "assets.import",
        json!({
            "sources": [named(&source)],
            "into": "imported/props",
            "licence": { "author": "Jane Doe", "licence": "CC-BY-4.0", "url": "https://example.com/crate" },
            "place_at": [1.0, 0.0, 2.0],
            "settings": { "scale": 2.0 },
        }),
    );
    let outcome = ok(&result).clone();
    let file = &outcome["files"][0];
    assert_eq!(file["asset"], "imported/props/crate.glb", "{outcome}");
    assert_eq!(file["source"], named(&source));
    assert_eq!(
        file["copied"], false,
        "a scaled model is written, not copied"
    );
    assert!(
        strings(&file["written"]).contains(&"imported/props/crate.glb.model.ron".to_owned()),
        "{file}"
    );
    assert_eq!(outcome["undo"], "Import crate.glb");
    let placed = outcome["placed"][0].as_i64().expect("an entity was placed");
    let licence_file = outcome["licenceFile"].as_str().expect("a licence file");
    let assets = dir.join("assets");
    let credits = std::fs::read_to_string(assets.join(licence_file)).unwrap();
    assert!(credits.contains("crate.glb"), "{credits}");
    assert!(credits.contains("Jane Doe") && credits.contains("CC-BY-4.0"));
    let after = harness.call("scene.hierarchy", json!({}));
    assert_eq!(ok(&after)["entities"].as_u64().unwrap(), entities + 1);

    // One undo takes the files, the licence line and the entity back together.
    let undone = harness.call("scene.undo", json!({}));
    assert_eq!(ok(&undone)["applied"], "Import crate.glb");
    assert!(!assets.join("imported/props/crate.glb").exists());
    let credits = std::fs::read_to_string(assets.join(licence_file)).unwrap_or_default();
    assert!(!credits.contains("crate.glb"), "{credits}");
    let gone = harness.call("scene.entity", json!({ "entity": placed }));
    failed(&gone);

    // And one redo imports it again from the same source.
    let redone = harness.call("scene.redo", json!({}));
    assert_eq!(ok(&redone)["applied"], "Import crate.glb");
    assert!(assets.join("imported/props/crate.glb").is_file());
}

#[test]
fn a_preset_and_a_name_shape_the_import_and_bad_calls_say_why() {
    let (dir, _session, mut harness) = harness("import_preset");
    let art = art("import_preset");
    let source = write_glb(&art, "pillar.glb", 1);

    let result = harness.call(
        "assets.import",
        json!({ "sources": [named(&source)], "name": "column", "preset": "maya_fbx" }),
    );
    let outcome = ok(&result);
    // No `into`: the asset root, since the demo has no `imported` folder.
    assert_eq!(outcome["files"][0]["asset"], "column.glb", "{outcome}");
    let result = harness.call("assets.settings_get", json!({ "path": "column.glb" }));
    let settings = ok(&result);
    assert_eq!(settings["settings"]["import"]["preset"], "maya_fbx");

    // A source inside the project is named relative to it.
    std::fs::copy(&source, dir.join("pillar.glb")).unwrap();
    let result = harness.call(
        "assets.import",
        json!({ "sources": ["pillar.glb"], "into": "imported" }),
    );
    assert_eq!(ok(&result)["files"][0]["source"], "pillar.glb");

    let message = failed(&harness.call(
        "assets.import",
        json!({ "sources": [named(&source)], "preset": "no_such_tool" }),
    ));
    assert!(
        message.contains("no import preset") && message.contains("maya_fbx"),
        "{message}"
    );
    std::fs::write(art.join("notes.txt"), "not art").unwrap();
    let message = failed(&harness.call(
        "assets.import",
        json!({ "sources": [named(&art.join("notes.txt"))] }),
    ));
    assert!(message.contains("neither a model"), "{message}");
    // An image outside the project has to be one.
    std::fs::write(art.join("secret.png"), "not an image").unwrap();
    let message = failed(&harness.call(
        "assets.import",
        json!({ "sources": [named(&art.join("secret.png"))] }),
    ));
    assert!(message.contains("does not read as an image"), "{message}");
    let message = failed(&harness.call("assets.import", json!({ "sources": ["../outside.glb"] })));
    assert!(message.contains("stay inside it"), "{message}");
    let message = failed(&harness.call(
        "assets.import",
        json!({ "sources": [named(&source)], "into": "../elsewhere" }),
    ));
    assert!(message.contains("stay inside it"), "{message}");
    let message = failed(&harness.call(
        "assets.import",
        json!({ "sources": [named(&source), named(&source)], "name": "twice" }),
    ));
    assert!(message.contains("names one file"), "{message}");
    let message = failed(&harness.call(
        "assets.import",
        json!({ "sources": [named(&source)], "licence": { "licence": "free for anything" } }),
    ));
    assert!(message.contains("SPDX"), "{message}");
    let message = failed(&harness.call(
        "assets.import",
        json!({ "sources": [named(&source)], "settings": { "scale": 0.0 } }),
    ));
    assert!(message.contains("above zero"), "{message}");
}

#[test]
fn a_folder_of_maps_becomes_a_material_in_one_step() {
    let (dir, _session, mut harness) = harness("import_maps");
    let art = art("import_maps");
    let mut sources = Vec::new();
    for (name, rgb) in [
        ("rock_diff.png", [120, 110, 100]),
        ("rock_nor_gl.png", [128, 128, 255]),
        ("decal.png", [255, 0, 0]),
    ] {
        let path = art.join(name);
        std::fs::write(&path, png(rgb)).unwrap();
        sources.push(named(&path));
    }
    let result = harness.call(
        "assets.import",
        json!({ "sources": sources, "into": "imported" }),
    );
    let outcome = ok(&result);
    assert_eq!(outcome["materials"], json!(["imported/rock.material.ron"]));
    assert_eq!(outcome["files"].as_array().unwrap().len(), 3);
    assert!(dir.join("assets/imported/decal.png").is_file());
    assert_eq!(
        ok(&harness.call("scene.undo", json!({})))["applied"],
        "Import 3 files"
    );
    assert!(!dir.join("assets/imported").exists());
}

#[test]
fn reimport_brings_in_a_changed_source_one_model_or_all() {
    let (dir, _session, mut harness) = harness("reimport");
    let art = art("reimport");
    let source = write_glb(&art, "rock.glb", 1);
    ok(&harness.call(
        "assets.import",
        json!({ "sources": [named(&source)], "into": "imported" }),
    ));
    let model = dir.join("assets/imported/rock.glb");

    // Nothing changed yet.
    let result = harness.call("assets.reimport", json!({ "all_changed": true }));
    assert_eq!(ok(&result)["reimported"], 0);

    // The artist exports again.
    write_glb(&art, "rock.glb", 3);
    let result = harness.call(
        "assets.settings_get",
        json!({ "path": "imported/rock.glb" }),
    );
    assert_eq!(ok(&result)["sourceChanged"], true);
    let result = harness.call("assets.reimport", json!({ "all_changed": true }));
    let reimported = ok(&result);
    assert_eq!(reimported["reimported"], 1, "{reimported}");
    assert_eq!(reimported["models"][0]["model"], "imported/rock.glb");
    assert_eq!(reimported["undo"], "Reimport rock.glb");
    assert_eq!(
        ackee_engine::asset::load_gltf(&model)
            .unwrap()
            .primitives
            .len(),
        3
    );
    ok(&harness.call("scene.undo", json!({})));
    assert_eq!(
        ackee_engine::asset::load_gltf(&model)
            .unwrap()
            .primitives
            .len(),
        1,
        "undo put the old model back"
    );

    let result = harness.call("assets.reimport", json!({ "model": "imported/rock.glb" }));
    assert_eq!(ok(&result)["reimported"], 1);

    let message = failed(&harness.call("assets.reimport", json!({})));
    assert!(message.contains("not both"), "{message}");
    let message = failed(&harness.call(
        "assets.reimport",
        json!({ "model": "imported/rock.glb", "all_changed": true }),
    ));
    assert!(message.contains("not both"), "{message}");
    let message = failed(&harness.call("assets.reimport", json!({ "model": "level.ron" })));
    assert!(!message.is_empty());
}

// ----- Settings side-cars ------------------------------------------------------------------

#[test]
fn model_settings_are_read_merged_and_reimported_as_one_step() {
    let (dir, _session, mut harness) = harness("model_settings");
    let art = art("model_settings");
    let source = write_glb(&art, "pillar.glb", 1);
    ok(&harness.call(
        "assets.import",
        json!({ "sources": [named(&source)], "into": "imported" }),
    ));
    let model = dir.join("assets/imported/pillar.glb");
    let original = std::fs::read(&model).unwrap();

    let result = harness.call(
        "assets.settings_get",
        json!({ "path": "imported/pillar.glb" }),
    );
    let got = ok(&result);
    assert_eq!(got["kind"], "model");
    assert_eq!(got["sideCar"], "imported/pillar.glb.model.ron");
    assert_eq!(got["exists"], true);
    assert_eq!(got["settings"]["import"]["scale"], 1.0);
    assert_eq!(got["source"], named(&source));
    assert_eq!(got["sourceChanged"], false);
    // The side-car's own path names the same model.
    let result = harness.call(
        "assets.settings_get",
        json!({ "path": "imported/pillar.glb.model.ron" }),
    );
    assert_eq!(ok(&result)["path"], "imported/pillar.glb");

    // A cooking setting saves without importing again.
    let result = harness.call(
        "assets.settings_set",
        json!({ "path": "imported/pillar.glb", "settings": { "lod_fade": 0.25 } }),
    );
    let set = ok(&result);
    assert_eq!(set["reimported"], false);
    assert_eq!(set["settings"]["lod_fade"], 0.25);
    assert_eq!(set["undo"], "Model Settings of pillar.glb");
    assert_eq!(std::fs::read(&model).unwrap(), original);

    // An import setting imports again, in the same step, and the rest of the section stays.
    let result = harness.call(
        "assets.settings_set",
        json!({ "path": "imported/pillar.glb", "settings": { "import": { "scale": 2.0 } } }),
    );
    let set = ok(&result);
    assert_eq!(set["reimported"], true, "{set}");
    assert_eq!(set["settings"]["import"]["scale"], 2.0);
    assert_eq!(
        set["settings"]["import"]["source"],
        got["settings"]["import"]["source"]
    );
    assert_eq!(set["settings"]["lod_fade"], 0.25);
    assert_eq!(set["undo"], "Reimport pillar.glb with New Settings");
    assert_ne!(std::fs::read(&model).unwrap(), original);

    ok(&harness.call("scene.undo", json!({})));
    assert_eq!(std::fs::read(&model).unwrap(), original);
    let result = harness.call(
        "assets.settings_get",
        json!({ "path": "imported/pillar.glb" }),
    );
    assert_eq!(ok(&result)["settings"]["import"]["scale"], 1.0);

    // Fields the settings do not have, and values of the wrong shape, are refused.
    let message = failed(&harness.call(
        "assets.settings_set",
        json!({ "path": "imported/pillar.glb", "settings": { "import": { "scael": 2.0 } } }),
    ));
    assert!(message.contains("`import.scael`"), "{message}");
    let message = failed(&harness.call(
        "assets.settings_set",
        json!({ "path": "imported/pillar.glb", "settings": { "lod_fade": "slow" } }),
    ));
    assert!(message.contains("do not read"), "{message}");
    let message = failed(&harness.call(
        "assets.settings_set",
        json!({ "path": "imported/pillar.glb", "settings": 3 }),
    ));
    assert!(message.contains("must be an object"), "{message}");
    let message = failed(&harness.call("assets.settings_get", json!({ "path": "level.ron" })));
    assert!(
        message.contains("neither a glTF model nor a texture"),
        "{message}"
    );
}

#[test]
fn texture_settings_are_written_checked_and_undone() {
    let (dir, _session, mut harness) = harness("texture_settings");
    let side_car = dir.join("assets/textures/grid.png.texture.ron");

    let result = harness.call(
        "assets.settings_get",
        json!({ "path": "textures/grid.png" }),
    );
    let got = ok(&result);
    assert_eq!(got["kind"], "texture");
    assert_eq!(got["exists"], false);
    assert_eq!(got["settings"], json!({}));

    let result = harness.call(
        "assets.settings_set",
        json!({
            "path": "textures/grid.png",
            "settings": { "flip_green": true, "max_size": { "downlevel": 512 } },
        }),
    );
    let set = ok(&result);
    assert_eq!(set["exists"], true);
    assert_eq!(set["settings"]["flip_green"], true);
    assert_eq!(set["settings"]["max_size"]["downlevel"], 512);
    assert_eq!(set["undo"], "Texture Settings of grid.png");
    let written = std::fs::read_to_string(&side_car).unwrap();
    assert!(written.contains("flip_green: true"), "{written}");

    // Null puts a field back; settings that say nothing leave no file.
    let result = harness.call(
        "assets.settings_set",
        json!({ "path": "textures/grid.png", "settings": { "flip_green": null, "max_size": null } }),
    );
    assert_eq!(ok(&result)["exists"], false);
    assert!(!side_car.exists());
    ok(&harness.call("scene.undo", json!({})));
    assert!(side_car.is_file(), "undo brought the file back");
    ok(&harness.call("scene.undo", json!({})));
    assert!(!side_car.exists(), "and the first change is undone too");

    let message = failed(&harness.call(
        "assets.settings_set",
        json!({
            "path": "textures/grid.png",
            "settings": { "compression": "Bc5", "color_space": "Srgb" },
        }),
    ));
    assert!(message.contains("Bc5"), "{message}");
    let message = failed(&harness.call(
        "assets.settings_set",
        json!({ "path": "textures/grid.png", "settings": { "flip_red": true } }),
    ));
    assert!(message.contains("flip_red"), "{message}");
    assert!(!side_car.exists(), "a refused change writes nothing");
}

// ----- Reports and presets -----------------------------------------------------------------

#[test]
fn a_report_covers_a_model_a_texture_and_a_source_with_their_costs() {
    let (_dir, _session, mut harness) = harness("report");
    let art = art("report");
    let source = write_glb(&art, "pillar.glb", 2);
    ok(&harness.call(
        "assets.import",
        json!({ "sources": [named(&source)], "into": "imported" }),
    ));

    let result = harness.call("assets.report", json!({ "path": "imported/pillar.glb" }));
    let model = ok(&result);
    assert_eq!(model["kind"], "model");
    assert_eq!(model["report"]["primitives"].as_array().unwrap().len(), 2);
    assert!(model["costs"]["cookedBytes"].as_u64().unwrap() > 0);
    assert_eq!(model["costs"]["lods"][0]["triangles"], 24);
    assert!(model["costs"]["textureBytes"]["full"].is_u64());
    assert_eq!(model["sourceChanged"], false);

    let result = harness.call("assets.report", json!({ "path": "textures/grid.png" }));
    let texture = ok(&result);
    assert_eq!(texture["kind"], "texture");
    assert_eq!(texture["costs"]["tiers"].as_array().unwrap().len(), 2);
    assert_eq!(texture["costs"]["tiers"][0]["tier"], "Full");

    // A source not yet imported, as a preset would read it; nothing is written.
    let result = harness.call(
        "assets.report",
        json!({
            "source": named(&source),
            "preset": "blender_fbx",
            "settings": { "merge_meshes": true },
        }),
    );
    let read = ok(&result);
    assert_eq!(read["kind"], "source");
    assert_eq!(read["format"], "glTF (binary)");
    assert_eq!(read["settings"]["merge_meshes"], true);
    assert_eq!(read["settings"]["preset"], "blender_fbx");
    assert_eq!(
        read["report"]["primitives"].as_array().unwrap().len(),
        1,
        "merged into one: {read}"
    );

    let message = failed(&harness.call(
        "assets.report",
        json!({ "path": "imported/pillar.glb", "source": named(&source) }),
    ));
    assert!(message.contains("not both"), "{message}");
    let message = failed(&harness.call(
        "assets.report",
        json!({ "path": "imported/pillar.glb", "preset": "maya_fbx" }),
    ));
    assert!(message.contains("its own"), "{message}");
}

#[test]
fn presets_list_the_engines_and_the_projects_own() {
    let (dir, _session, mut harness) = harness("presets");
    std::fs::create_dir_all(dir.join("import_presets")).unwrap();
    std::fs::write(
        dir.join("import_presets/studio.importpreset.ron"),
        "(name: \"Studio\", description: \"Ours.\", formats: [\"obj\"], settings: (scale: 0.01))",
    )
    .unwrap();
    std::fs::write(
        dir.join("import_presets/broken.importpreset.ron"),
        "(settings: (scale: -1.0))",
    )
    .unwrap();

    let result = harness.call("assets.presets", json!({}));
    let listed = ok(&result);
    let presets = listed["presets"].as_array().unwrap();
    let maya = presets
        .iter()
        .find(|p| p["key"] == "maya_fbx")
        .expect("maya");
    assert_eq!(maya["origin"], "engine");
    assert!(maya["settings"].get("source").is_none(), "{maya}");
    let studio = presets.iter().find(|p| p["key"] == "studio").expect("ours");
    assert_eq!(studio["origin"], "project");
    assert_eq!(studio["file"], "import_presets/studio.importpreset.ron");
    assert_eq!(studio["settings"]["scale"], 0.01);
    assert_eq!(listed["errors"].as_array().unwrap().len(), 1);

    let result = harness.call("assets.presets", json!({ "format": ".OBJ" }));
    let keys: Vec<&str> = ok(&result)["presets"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["key"].as_str())
        .collect();
    assert!(keys.contains(&"studio"), "{keys:?}");
    assert!(
        !keys.contains(&"maya_fbx"),
        "Maya's preset is for FBX: {keys:?}"
    );
}

// ----- The asset libraries -----------------------------------------------------------------

#[test]
fn the_libraries_are_out_of_reach_until_the_network_is_allowed() {
    use ackee_mcp::tools::assets::AssetTools;

    let (_dir, session) = support::session("network_gate");
    session.borrow_mut().set_library(
        Box::new(poly_haven()),
        support::root().join("target/unused"),
    );

    // The default set has no `network`: the tools are neither listed nor run.
    let mut harness = Harness::with(
        Box::new(AssetTools::new(session.clone())),
        Permission::DEFAULT.to_vec(),
    );
    harness.initialize();
    let names = tool_names(&mut harness);
    assert!(names.contains(&"assets.import".to_owned()), "{names:?}");
    assert!(
        !names.iter().any(|name| name.starts_with("assets.library_")),
        "{names:?}"
    );
    let result = harness.call(
        "assets.library_search",
        json!({ "kind": "texture", "text": "asphalt", "source": "polyhaven", "limit": 5 }),
    );
    let message = failed(&result);
    assert!(message.contains("`network` permission"), "{message}");
    assert!(
        message.contains("only the person running the server"),
        "{message}"
    );

    // `network` beside `read` searches, and still cannot download, which also needs `edit`.
    let mut harness = Harness::with(
        Box::new(AssetTools::new(session)),
        vec![Permission::Read, Permission::Network],
    );
    harness.initialize();
    let names = tool_names(&mut harness);
    assert!(
        names.contains(&"assets.library_search".to_owned()),
        "{names:?}"
    );
    assert!(
        !names.contains(&"assets.library_download".to_owned()),
        "{names:?}"
    );
    let result = harness.call(
        "assets.library_search",
        json!({ "kind": "texture", "text": "asphalt", "source": "polyhaven", "limit": 5 }),
    );
    assert_eq!(ok(&result)["assets"][0]["id"], "aerial_asphalt_01");
    let message = failed(&harness.call(
        "assets.library_download",
        json!({ "source": "polyhaven", "kind": "texture", "id": "aerial_asphalt_01" }),
    ));
    assert!(message.contains("`edit` permission"), "{message}");

    // The listing says what a network tool needs and that it reaches outside.
    let listed = harness.result("tools/list", json!({}));
    let search = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "assets.library_search")
        .unwrap()
        .clone();
    assert_eq!(search["annotations"]["openWorldHint"], true);
    assert_eq!(
        search["_meta"]["ackee/requires"],
        json!(["network", "read"])
    );
}

#[test]
fn a_library_texture_set_downloads_into_a_material_with_its_licence_line() {
    let (dir, session, mut harness) = harness("library_download");
    let cache = dir.join("cache");
    session
        .borrow_mut()
        .set_library(Box::new(poly_haven()), cache.clone());

    // Both libraries are searched when none is named; the one not recorded is reported.
    let result = harness.call(
        "assets.library_search",
        json!({ "kind": "texture", "text": "asphalt", "limit": 5 }),
    );
    let found = ok(&result);
    let asset = &found["assets"][0];
    assert_eq!(asset["id"], "aerial_asphalt_01");
    assert_eq!(asset["library"], "Poly Haven");
    assert_eq!(asset["authors"], json!(["Rob Tuytel"]));
    assert_eq!(asset["resolutions"], json!(["1k", "2k"]));
    assert_eq!(asset["licence"], "CC0-1.0");
    assert_eq!(found["unreachable"][0]["source"], "ambientcg");

    let result = harness.call(
        "assets.library_download",
        json!({
            "source": "polyhaven",
            "kind": "texture",
            "id": "aerial_asphalt_01",
            "resolution": "1k",
            "into": "library",
        }),
    );
    let downloaded = ok(&result);
    assert_eq!(downloaded["resolution"], "1k");
    assert_eq!(downloaded["asset"]["id"], "aerial_asphalt_01");
    let material = downloaded["primary"].as_str().unwrap_or_default();
    assert_eq!(
        material, "library/aerial_asphalt_01.material.ron",
        "{downloaded}"
    );
    assert!(dir.join("assets").join(material).is_file());
    assert_eq!(
        downloaded["undo"],
        "Import Aerial Asphalt 01 from Poly Haven"
    );
    let licence_file = downloaded["licenceFile"].as_str().expect("a licence file");
    let credits = std::fs::read_to_string(dir.join("assets").join(licence_file)).unwrap();
    assert!(
        credits.contains("Rob Tuytel") && credits.contains("Poly Haven"),
        "{credits}"
    );
    assert!(credits.contains("CC0-1.0"), "{credits}");
    assert!(
        credits.contains("https://polyhaven.com/a/aerial_asphalt_01"),
        "{credits}"
    );
    assert!(
        cache.join("polyhaven/aerial_asphalt_01/1k").is_dir(),
        "the download is cached"
    );

    // One undo takes the material, its maps and the licence line back.
    ok(&harness.call("scene.undo", json!({})));
    assert!(!dir.join("assets").join(material).exists());
    let credits =
        std::fs::read_to_string(dir.join("assets").join(licence_file)).unwrap_or_default();
    assert!(!credits.contains("Rob Tuytel"), "{credits}");

    let message = failed(&harness.call(
        "assets.library_download",
        json!({ "source": "polyhaven", "kind": "texture", "id": "aerial_asphalt_01", "resolution": "16k" }),
    ));
    assert!(message.contains("comes in 1k, 2k"), "{message}");
    let message = failed(&harness.call(
        "assets.library_download",
        json!({ "source": "polyhaven", "kind": "texture", "id": "nope" }),
    ));
    assert!(message.contains("no texture called `nope`"), "{message}");
}

#[test]
fn a_library_sky_can_become_the_scenes_sky_in_the_same_step() {
    let (dir, session, mut harness) = harness("library_sky");
    session
        .borrow_mut()
        .set_library(Box::new(poly_haven_sky()), dir.join("cache"));
    // No search first: without words the library lists its most popular, which is how an
    // id is looked up when this session has not seen it.
    let result = harness.call(
        "assets.library_search",
        json!({ "kind": "hdri", "source": "polyhaven" }),
    );
    assert_eq!(ok(&result)["assets"][0]["id"], "kloofendal_sky");
    let result = harness.call(
        "assets.library_download",
        json!({
            "source": "polyhaven",
            "kind": "hdri",
            "id": "kloofendal_sky",
            "into": "skies",
            "set_sky": true,
        }),
    );
    let downloaded = ok(&result);
    assert_eq!(downloaded["resolution"], "1k", "the smallest by default");
    assert_eq!(downloaded["primary"], "skies/kloofendal_sky.hdr");
    assert_eq!(downloaded["sky"], true);
    let scene = std::fs::read_to_string(dir.join("assets/level.ron")).unwrap();
    let hierarchy = harness.call("scene.hierarchy", json!({}));
    let environment = ok(&hierarchy)["scene"]["environment"].to_string();
    // The sky is a sky asset beside the image, calibrated, made in the same step (Phase 50g).
    assert!(
        environment.contains("skies/kloofendal_sky.sky.ron"),
        "{environment}"
    );
    assert!(dir.join("assets/skies/kloofendal_sky.sky.ron").is_file());

    ok(&harness.call("scene.undo", json!({})));
    assert!(!dir.join("assets/skies/kloofendal_sky.hdr").exists());
    assert!(!dir.join("assets/skies/kloofendal_sky.sky.ron").exists());
    let hierarchy = harness.call("scene.hierarchy", json!({}));
    let environment = ok(&hierarchy)["scene"]["environment"].to_string();
    assert!(!environment.contains("kloofendal_sky"), "{environment}");
    assert_eq!(
        std::fs::read_to_string(dir.join("assets/level.ron")).unwrap(),
        scene,
        "nothing was saved"
    );
}

#[test]
fn the_default_harness_never_reaches_the_network() {
    let (_dir, _session, mut harness) = harness("offline");
    let result = harness.call(
        "assets.library_search",
        json!({ "kind": "hdri", "source": "ambientcg" }),
    );
    let message = failed(&result);
    assert!(
        message.contains("no library could be searched"),
        "{message}"
    );
    let data = &result["structuredContent"]["unreachable"][0]["error"];
    assert!(
        data.as_str()
            .unwrap_or_default()
            .contains("do not reach the network"),
        "{result}"
    );
}

// ----- The table ---------------------------------------------------------------------------

#[test]
fn every_import_argument_is_read_by_its_handler() {
    let (dir, session, mut harness) = harness("import_arguments");
    session
        .borrow_mut()
        .set_library(Box::new(poly_haven()), dir.join("cache"));
    let art = art("import_arguments");
    let source = write_glb(&art, "crate.glb", 1);
    let calls = [
        (
            "assets.import",
            json!({
                "sources": [named(&source)],
                "into": "imported",
                "name": "box",
                "preset": "blender_gltf",
                "settings": {
                    "scale": 1.5, "up_axis": "y", "merge_meshes": true, "tangents": "regenerate",
                    "collider": "box", "lods": { "count": 2, "ratio": 0.5 },
                },
                "licence": { "author": "Jane", "licence": "CC0-1.0", "url": "https://example.com" },
                "place_at": [0.0, 0.0, 0.0],
                "overwrite": true,
            }),
        ),
        (
            "assets.reimport",
            json!({ "model": "imported/box.glb", "all_changed": false }),
        ),
        ("assets.settings_get", json!({ "path": "imported/box.glb" })),
        (
            "assets.settings_set",
            json!({ "path": "imported/box.glb", "settings": { "lod_fade": 0.2 } }),
        ),
        (
            "assets.report",
            json!({ "source": named(&source), "preset": "maya_fbx", "settings": { "scale": 2.0 } }),
        ),
        ("assets.report", json!({ "path": "imported/box.glb" })),
        ("assets.presets", json!({ "format": "fbx" })),
        (
            "assets.library_search",
            json!({ "kind": "texture", "text": "asphalt", "source": "polyhaven", "limit": 5 }),
        ),
        (
            "assets.library_download",
            json!({
                "source": "polyhaven", "kind": "texture", "id": "aerial_asphalt_01",
                "resolution": "1k", "into": "library", "place_at": [0.0, 0.0, 0.0],
                "set_sky": false,
            }),
        ),
    ];
    for (tool, arguments) in calls {
        let result = harness.call(tool, arguments);
        assert_eq!(result["isError"], false, "{tool}: {}", text(&result));
    }
    let unread: Vec<String> = harness
        .server
        .unread_arguments()
        .into_iter()
        .filter(|name| name.starts_with("assets."))
        .collect();
    assert_eq!(unread, Vec::<String>::new());
}

#[test]
fn the_import_tools_are_in_the_table_and_the_listing() {
    let (_dir, _session, mut harness) = harness("import_table");
    let names = tool_names(&mut harness);
    for expected in [
        "assets.import",
        "assets.reimport",
        "assets.settings_get",
        "assets.settings_set",
        "assets.report",
        "assets.presets",
        "assets.library_search",
        "assets.library_download",
    ] {
        assert!(
            names.contains(&expected.to_owned()),
            "{expected} in {names:?}"
        );
    }
    let tools: Vec<_> = ackee_mcp::tools::assets::TOOLS.iter().collect();
    assert_eq!(ackee_mcp::desc::check_table(&tools), Vec::<String>::new());
}
