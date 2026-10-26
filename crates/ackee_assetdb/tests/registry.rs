//! The registry against a small project on disk: dependencies both ways, an incremental refresh
//! equal to a full rebuild, renames that leave redirects and keep ids, reference checks with
//! their lines, the size map and the validation rules.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ackee_assetdb::ops;
use ackee_assetdb::validate::{self, Rule};
use ackee_assetdb::{AssetId, AssetMeta, Query, Registry, Resolution};

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/assetdb")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn png(size: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(size, size, image::Rgba([200, 80, 40, 255]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

fn write(root: &Path, name: &str, bytes: impl AsRef<[u8]>) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// A level that uses a material that uses a texture; a glTF whose buffer and image sit beside
/// it and above it; a graph that names a sound; an orphan texture.
fn project(name: &str) -> PathBuf {
    let root = scratch(name);
    write(&root, "textures/brick.png", png(8));
    write(&root, "textures/orphan.png", png(4));
    write(&root, "sounds/hit.wav", b"RIFF....WAVE");
    write(
        &root,
        "materials/brick.material.ron",
        "(\n    base_color_texture: Some(\"textures/brick.png\"),\n)\n",
    );
    write(&root, "models/crate.bin", [0u8; 72]);
    write(
        &root,
        "models/crate.gltf",
        r#"{"asset":{"version":"2.0"},
"buffers":[{"uri":"crate.bin","byteLength":72}],
"bufferViews":[{"buffer":0,"byteLength":72}],
"accessors":[{"count":3}],
"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
"images":[{"uri":"../textures/brick.png"}]}"#,
    );
    write(
        &root,
        "level.ron",
        "(\n    entities: [\n        (name: Some(\"Wall\"), material: Some(File(\"materials/brick.material.ron\"))),\n        (name: Some(\"Crate\"), mesh: Some(Gltf(\"models/crate.gltf\"))),\n    ],\n)\n",
    );
    write(
        &root,
        "logic.graph.ron",
        "(nodes: [(play: \"sounds/hit.wav\")])",
    );
    root
}

#[test]
fn dependencies_are_found_both_ways() {
    let root = project("dependencies");
    let registry = Registry::build(&root).unwrap();
    let level = registry.get("level.ron").unwrap();
    assert_eq!(level.kind, "Scene");
    assert_eq!(
        level.hard,
        ["materials/brick.material.ron", "models/crate.gltf"]
    );
    let model = registry.get("models/crate.gltf").unwrap();
    assert_eq!(model.hard, ["models/crate.bin", "textures/brick.png"]);
    assert_eq!(model.facts.triangles, Some(1));
    // A graph's references are soft: it loads what it names when it runs.
    assert_eq!(
        registry.get("logic.graph.ron").unwrap().soft,
        ["sounds/hit.wav"]
    );
    let mut users: Vec<String> = registry
        .dependents("textures/brick.png")
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    users.sort();
    assert_eq!(users, ["materials/brick.material.ron", "models/crate.gltf"]);
    let everything = registry.closure("level.ron", false);
    assert!(everything.contains(&"textures/brick.png".to_owned()));
    assert!(
        registry
            .dependents_closure("textures/brick.png")
            .contains(&"level.ron".to_owned())
    );
    // Nothing reaches the orphan, unless code builds its name.
    let unused = registry.unused(&BTreeSet::new());
    assert_eq!(unused, ["textures/orphan.png"]);
    let code: BTreeSet<String> = ["textures/orph*.png".to_owned()].into();
    assert!(registry.unused(&code).is_empty());
    // Search by words, type and tag.
    let found: Vec<&str> = registry
        .find(&Query {
            kinds: vec!["texture".into()],
            ..Query::text("brick")
        })
        .iter()
        .map(|r| r.path.as_str())
        .collect();
    assert_eq!(found, ["textures/brick.png"]);
    // Ids are derived until they are written, the same on every build.
    assert_eq!(
        registry.get("level.ron").unwrap().id,
        AssetId::derived("level.ron")
    );
    assert!(!registry.get("level.ron").unwrap().id_stored);
}

/// The registry's own test (73b): after edits -- a file changed, one added, one removed, a
/// side-car written -- a refresh of the old index gives what a full rebuild does.
#[test]
fn the_index_after_an_edit_equals_a_full_rebuild() {
    let root = project("incremental");
    let index = root.join(".ackee/assets/registry.ron");
    let registry = Registry::open(&root, Some(&index)).unwrap();
    registry.save(&index).unwrap();

    // Edits, a little after the first look so the modification times move.
    std::thread::sleep(std::time::Duration::from_millis(20));
    write(
        &root,
        "materials/brick.material.ron",
        "(base_color_texture: Some(\"textures/orphan.png\"))",
    );
    write(&root, "textures/new.png", png(2));
    std::fs::remove_file(root.join("sounds/hit.wav")).unwrap();
    write(
        &root,
        "textures/new.png.meta.ron",
        AssetMeta {
            tags: vec!["ui".into()],
            licence: Some("CC0-1.0".into()),
            ..AssetMeta::default()
        }
        .to_ron(),
    );

    let mut incremental = Registry::open(&root, Some(&index)).unwrap();
    let changes = incremental.refresh().unwrap();
    assert!(
        changes.is_empty(),
        "a second refresh finds nothing: {changes:?}"
    );
    let rebuilt = Registry::build(&root).unwrap();
    assert_eq!(incremental.assets, rebuilt.assets);
    let new = rebuilt.get("textures/new.png").unwrap();
    assert_eq!(new.tags, ["ui"]);
    assert_eq!(new.licence.as_deref(), Some("CC0-1.0"));
    assert_eq!(
        rebuilt.get("materials/brick.material.ron").unwrap().hard,
        ["textures/orphan.png"]
    );
    assert!(rebuilt.get("sounds/hit.wav").is_none());
    assert!(rebuilt.get("logic.graph.ron").unwrap().soft.is_empty());
}

#[test]
fn a_rename_rewrites_references_leaves_a_redirect_and_keeps_its_id() {
    let root = project("rename");
    let registry = Registry::build(&root).unwrap();
    let id = registry.get("textures/brick.png").unwrap().id;
    let plan = ops::plan_move(&registry, "textures/brick.png", "art/walls/brick.png", &[]).unwrap();
    assert_eq!(
        plan.renamed,
        [(
            "textures/brick.png".to_owned(),
            "art/walls/brick.png".to_owned()
        )]
    );
    let mut updated = plan.updated();
    updated.sort();
    assert_eq!(
        updated,
        ["materials/brick.material.ron", "models/crate.gltf"]
    );
    ops::apply(&root, &plan).unwrap();

    let material = std::fs::read_to_string(root.join("materials/brick.material.ron")).unwrap();
    assert!(material.contains("\"art/walls/brick.png\""), "{material}");
    let model = std::fs::read_to_string(root.join("models/crate.gltf")).unwrap();
    assert!(model.contains("\"../art/walls/brick.png\""), "{model}");
    assert!(model.contains("\"crate.bin\""), "{model}");

    let registry = Registry::build(&root).unwrap();
    let moved = registry.get("art/walls/brick.png").unwrap();
    assert_eq!(moved.id, id, "the id moved with it");
    assert!(moved.id_stored);
    assert_eq!(
        registry.resolve_path("textures/brick.png"),
        Resolution::Redirected {
            to: "art/walls/brick.png".into()
        }
    );
    assert!(validate::check_references(&registry).is_empty());

    // A file that arrives later naming the old path is caught, with its line.
    write(
        &root,
        "materials/late.material.ron",
        "(\n  base_color_texture: Some(\"textures/brick.png\"),\n)",
    );
    let registry = Registry::build(&root).unwrap();
    let problems = validate::check_references(&registry);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].rule, Rule::RedirectedReference);
    assert_eq!(problems[0].asset, "materials/late.material.ron");
    assert_eq!(problems[0].line, Some(2));
    assert!(problems[0].error);

    // fix-redirects rewrites it and takes the redirect away.
    let fix = ops::plan_fix_redirects(&registry, None);
    assert_eq!(fix.removed, ["textures/brick.png"]);
    ops::apply_fix(&root, &fix).unwrap();
    let late = std::fs::read_to_string(root.join("materials/late.material.ron")).unwrap();
    assert!(late.contains("\"art/walls/brick.png\""), "{late}");
    let registry = Registry::build(&root).unwrap();
    assert!(registry.redirects.is_empty());
    assert!(validate::check_references(&registry).is_empty());

    // Renaming back replaces nothing and leads the chain on.
    let plan = ops::plan_move(&registry, "art/walls/brick.png", "textures/brick.png", &[]).unwrap();
    ops::apply(&root, &plan).unwrap();
    let registry = Registry::build(&root).unwrap();
    assert_eq!(registry.get("textures/brick.png").unwrap().id, id);
}

#[test]
fn a_reference_to_a_missing_id_names_the_file_and_line() {
    let root = project("missing");
    let registry = Registry::build(&root).unwrap();
    // Every asset's id and every reference's id written down.
    for change in ops::plan_assign_ids(&registry) {
        ops::write_change(&root, &change).unwrap();
    }
    let registry = Registry::build(&root).unwrap();
    assert!(registry.assets.values().all(|r| r.id_stored));
    let material = registry.get("materials/brick.material.ron").unwrap();
    assert_eq!(
        material.refs.get("textures/brick.png"),
        Some(&registry.get("textures/brick.png").unwrap().id)
    );
    // The texture goes, outside any tool.
    std::fs::remove_file(root.join("textures/brick.png")).unwrap();
    std::fs::remove_file(root.join("textures/brick.png.meta.ron")).unwrap();
    let registry = Registry::build(&root).unwrap();
    let problems: Vec<_> = validate::check_references(&registry)
        .into_iter()
        .filter(|p| p.asset == "materials/brick.material.ron")
        .collect();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].rule, Rule::MissingReference);
    // The header takes lines at the top; the line is the reference's in the file as it is.
    let text = std::fs::read_to_string(root.join("materials/brick.material.ron")).unwrap();
    let line = text
        .lines()
        .position(|l| l.contains("textures/brick.png") && !l.starts_with("//@"))
        .unwrap() as u32
        + 1;
    assert_eq!(problems[0].line, Some(line));
    assert!(problems[0].error);

    // Moved outside any tool, with its id kept: the reference finds where it went.
    write(&root, "elsewhere/brick.png", png(8));
    write(
        &root,
        "elsewhere/brick.png.meta.ron",
        AssetMeta {
            id: material.refs.get("textures/brick.png").copied(),
            ..AssetMeta::default()
        }
        .to_ron(),
    );
    let registry = Registry::build(&root).unwrap();
    let problems: Vec<_> = validate::check_references(&registry)
        .into_iter()
        .filter(|p| p.asset == "materials/brick.material.ron")
        .collect();
    assert_eq!(problems[0].rule, Rule::MovedReference);
    assert!(
        problems[0].message.contains("elsewhere/brick.png"),
        "{problems:?}"
    );
}

/// A terrain's tiles and a character's side-cars are found by name, not by a quoted path.
#[test]
fn files_loaded_by_name_are_dependencies() {
    let root = scratch("implied");
    write(
        &root,
        "terrain/island.terrain.ron",
        "(version: 1, tiles: (1, 1))",
    );
    write(&root, "terrain/island_tiles/0_0.tile", [1u8; 16]);
    write(&root, "terrain/island.expo", [2u8; 16]);
    write(&root, "Ada.character.ron", "(model: \"Ada.glb\")");
    write(&root, "Ada.glb", b"glTF");
    write(&root, "Ada.lods.ron", "(levels: [])");
    let registry = Registry::build(&root).unwrap();
    assert_eq!(
        registry.get("terrain/island.terrain.ron").unwrap().hard,
        ["terrain/island.expo", "terrain/island_tiles/0_0.tile"]
    );
    assert_eq!(
        registry.get("Ada.character.ron").unwrap().hard,
        ["Ada.glb", "Ada.lods.ron"]
    );
}

#[test]
fn the_size_map_adds_up_what_a_level_brings_in() {
    let root = project("size");
    let mut registry = Registry::build(&root).unwrap();
    let map = registry.size_map("level.ron").unwrap();
    assert_eq!(map.path, "level.ron");
    let paths: Vec<&str> = map.children.iter().map(|c| c.path.as_str()).collect();
    assert!(paths.contains(&"models/crate.gltf"), "{paths:?}");
    // The texture is counted once, under the first asset that reached it.
    let texture_nodes = count(&map, "textures/brick.png");
    assert_eq!(texture_nodes, 1);
    // An 8x8 texture with its mips, and the model's geometry, before any cook.
    assert_eq!(map.total_video_memory, 64 + 21 + 72);
    // A cook's measurements replace the estimates.
    registry.record_cook("textures/brick.png", 120, 100);
    let map = registry.size_map("level.ron").unwrap();
    assert_eq!(map.total_video_memory, 100 + 72);
}

fn count(node: &ackee_assetdb::SizeNode, path: &str) -> usize {
    usize::from(node.path == path) + node.children.iter().map(|c| count(c, path)).sum::<usize>()
}

/// Each rule's failure names the asset and the fix (73e).
#[test]
fn each_validation_rule_names_the_asset_and_the_fix() {
    let root = project("validation");
    write(&root, "ui/Big Icon.png", png(64));
    write(
        &root,
        "LICENSES.md",
        "| File | What it is |\n|---|---|\n| `textures/brick.png` | Imported from `brick.zip`. By A. From <https://ambientcg.com/a/Bricks>. |\n",
    );
    // A heavy model, and one marked virtual.
    write(
        &root,
        "models/heavy.gltf",
        r#"{"accessors":[{"count":3000}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]}"#,
    );
    write(
        &root,
        "models/statue.gltf",
        r#"{"accessors":[{"count":3000}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]}"#,
    );
    write(&root, "models/statue.gltf.model.ron", "(virtual: true)");
    let mut rules = ackee_project::AssetsSection {
        lod_triangles: 500,
        ..Default::default()
    };
    rules.texture_groups.insert("ui".into(), 32);
    rules.naming.lowercase = true;
    rules.naming.no_spaces = true;
    rules
        .naming
        .patterns
        .insert("material".into(), "m_*".into());
    let registry = Registry::build(&root).unwrap();
    let problems = validate::validate(&registry, &rules);
    let find = |asset: &str, rule: Rule| {
        problems
            .iter()
            .filter(|p| p.asset == asset && p.rule == rule)
            .collect::<Vec<_>>()
    };
    let size = find("ui/Big Icon.png", Rule::TextureSize);
    assert_eq!(size.len(), 1, "{problems:#?}");
    assert!(size[0].message.contains("64x64") && size[0].message.contains("32"));
    assert!(size[0].fix.contains("max_size"));
    assert_eq!(find("ui/Big Icon.png", Rule::Naming).len(), 2);
    let lods = find("models/heavy.gltf", Rule::MissingLods);
    assert_eq!(lods.len(), 1);
    assert!(lods[0].fix.contains("import.lods"));
    assert!(find("models/statue.gltf", Rule::MissingLods).is_empty());
    let licence = find("textures/brick.png", Rule::NoLicence);
    assert_eq!(licence.len(), 1);
    assert!(licence[0].message.contains("ambientcg.com"));
    let naming = find("materials/brick.material.ron", Rule::Naming);
    assert_eq!(naming.len(), 1);
    assert!(naming[0].fix.contains("m_brick.material.ron"), "{naming:?}");
    assert!(problems.iter().all(|p| !p.error));
    // A side-car that limits the texture settles its size.
    write(
        &root,
        "ui/Big Icon.png.texture.ron",
        "(max_size: (full: Some(32)))",
    );
    let registry = Registry::build(&root).unwrap();
    assert!(
        validate::validate_asset(&registry, "ui/Big Icon.png", &rules)
            .iter()
            .all(|p| p.rule != Rule::TextureSize)
    );
}
