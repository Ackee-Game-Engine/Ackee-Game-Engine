//! The asset database through the headless editor core (Phase 73a-73c, 73e): a rename that
//! updates every material and scene as one undo step, the registry kept up to date by the file
//! watcher, the reference viewer, the size map, collections, filters, bulk edits undone in one
//! step, "find unused", and the project's rules reaching the Problems panel.

use std::path::{Path, PathBuf};

use ackee_editor_core::asset_db::{BulkEdit, Collection};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::assetdb::{Query, Rule};
use ackee_engine::ecs::World;

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != "saves" {
                copy_dir(&entry.path(), &target);
            }
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn png() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(32, 32, image::Rgba([90, 90, 200, 255]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

/// A project around a copy of the demo: two materials and a second scene that use the grid
/// texture beside the level that does, and `[assets]` rules.
fn project(name: &str) -> PathBuf {
    let dir = root()
        .join("target/ackee-test-scratch/asset_database")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    let assets = dir.join("assets");
    copy_dir(&root().join("samples/demo_assets"), &assets);
    for name in ["stone", "tiles"] {
        std::fs::write(
            assets.join(format!("materials/{name}.material.ron")),
            format!("// The {name}.\n(\n    texture: Some(\"textures/grid.png\"),\n)\n"),
        )
        .unwrap();
    }
    std::fs::write(
        assets.join("arena.ron"),
        "(\n    entities: [\n        (name: Some(\"Floor\"), mesh: Some(Plane), material: Some((texture: Some(\"textures/grid.png\")))),\n    ],\n)\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("ackee.toml"),
        "[project]\nname = \"asset_db\"\nlanguage = \"rust\"\n\n[game]\nscene = \"assets/level.ron\"\ninput = \"assets/input.ron\"\n\n[assets]\ntexture_max_size = 16\n\n[assets.naming.patterns]\nmaterial = \"*.material.ron\"\nsound = \"sfx_*\"\n",
    )
    .unwrap();
    dir
}

fn open(dir: &Path) -> Editor {
    Editor::new(
        World::new(),
        EditorOptions {
            project: Some(dir.to_owned()),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

fn read(path: PathBuf) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// 73a's test: renaming a texture updates every material and scene in one undo step.
#[test]
fn renaming_a_texture_updates_every_material_and_scene_in_one_undo_step() {
    let dir = project("rename");
    let assets = dir.join("assets");
    let mut editor = open(&dir);
    let before: Vec<(PathBuf, String)> = [
        "materials/stone.material.ron",
        "materials/tiles.material.ron",
        "arena.ron",
    ]
    .iter()
    .map(|name| (assets.join(name), read(assets.join(name))))
    .collect();
    let id = editor
        .asset_registry()
        .unwrap()
        .get("textures/grid.png")
        .unwrap()
        .id;
    assert_eq!(editor.scene_references("textures/grid.png"), 1);

    let renamed = editor
        .rename_asset(&assets.join("textures/grid.png"), "checker.png")
        .unwrap();
    assert!(renamed.path.ends_with("textures/checker.png"));
    let mut updated: Vec<String> = renamed
        .updated
        .iter()
        .map(|p| {
            p.strip_prefix(&assets)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    updated.sort();
    assert_eq!(
        updated,
        [
            "arena.ron",
            "materials/stone.material.ron",
            "materials/tiles.material.ron"
        ]
    );
    for (path, _) in &before {
        let text = read(path.clone());
        assert!(
            text.contains("\"textures/checker.png\""),
            "{}: {text}",
            path.display()
        );
        assert!(!text.contains("\"textures/grid.png\""));
    }
    // The open scene, in memory, and nothing to fix by hand.
    assert_eq!(editor.scene_references("textures/checker.png"), 1);
    assert_eq!(editor.scene_references("textures/grid.png"), 0);
    assert!(assets.join("textures/grid.png.redirect.ron").is_file());
    let registry = editor.asset_registry().unwrap();
    assert_eq!(
        registry.get("textures/checker.png").unwrap().id,
        id,
        "the id moved"
    );
    assert_eq!(editor.history().undo_label(), Some("Rename Asset"));

    // One undo puts all of it back; one redo does it again.
    editor.undo().unwrap();
    assert!(assets.join("textures/grid.png").is_file());
    assert!(!assets.join("textures/checker.png").exists());
    assert!(!assets.join("textures/grid.png.redirect.ron").exists());
    assert!(!assets.join("textures/checker.png.meta.ron").exists());
    for (path, text) in &before {
        assert_eq!(&read(path.clone()), text, "{}", path.display());
    }
    assert_eq!(editor.scene_references("textures/grid.png"), 1);
    editor.redo().unwrap();
    assert!(assets.join("textures/checker.png").is_file());
    assert_eq!(editor.scene_references("textures/checker.png"), 1);

    // A move into a folder of its own, then the redirects fixed: nothing left pointing back.
    editor
        .move_asset(
            &assets.join("textures/checker.png"),
            &assets.join("art/floors/checker.png"),
        )
        .unwrap();
    assert_eq!(editor.history().undo_label(), Some("Move Asset"));
    assert!(read(assets.join("arena.ron")).contains("\"art/floors/checker.png\""));
    editor.save().unwrap();
    let removed = editor.fix_redirects().unwrap();
    assert_eq!(removed, 2, "grid -> checker -> art/floors/checker");
    assert!(!assets.join("textures/grid.png.redirect.ron").exists());
    assert!(
        editor.asset_problems().iter().all(|p| !p.error),
        "{:?}",
        editor.asset_problems()
    );
    // The open scene cannot be moved out from under the editor.
    assert!(
        editor
            .move_asset(&assets.join("level.ron"), &assets.join("levels/level.ron"))
            .is_err()
    );
}

#[test]
fn the_file_watcher_keeps_the_registry_current_and_the_viewers_follow_it() {
    let dir = project("watcher");
    let assets = dir.join("assets");
    let mut editor = open(&dir);
    assert!(
        editor
            .asset_registry()
            .unwrap()
            .get("textures/new.png")
            .is_none()
    );
    std::fs::write(assets.join("textures/new.png"), png()).unwrap();
    std::fs::write(
        assets.join("materials/new.material.ron"),
        "(texture: Some(\"textures/new.png\"))",
    )
    .unwrap();
    // The watcher is the poll; a refresh is what it does when it is due.
    editor.refresh_asset_db().unwrap();
    let registry = editor.asset_registry().unwrap();
    assert_eq!(
        registry.get("materials/new.material.ron").unwrap().hard,
        ["textures/new.png"]
    );

    // The reference viewer, both ways.
    let graph = editor
        .reference_graph(&assets.join("textures/grid.png"), 2)
        .unwrap();
    let referencers: Vec<&str> = graph.referencers.iter().map(|n| n.path.as_str()).collect();
    assert!(referencers.contains(&"level.ron"), "{referencers:?}");
    assert!(referencers.contains(&"materials/stone.material.ron"));
    let graph = editor
        .reference_graph(&assets.join("level.ron"), 1)
        .unwrap();
    assert!(
        graph
            .dependencies
            .iter()
            .any(|n| n.path == "textures/grid.png" && n.hard)
    );

    // The size map of a level: the texture and the model under it, estimated until a cook.
    let map = editor.asset_size_map(&assets.join("level.ron")).unwrap();
    assert!(
        map.children.iter().any(|c| c.path == "models/robot.gltf"),
        "{map:?}"
    );
    assert!(map.total_video_memory >= map.children.iter().map(|c| c.total_video_memory).sum());
    assert!(!map.measured);

    // Find unused: the new texture is used by a material nothing uses.
    let unused = editor.unused_assets().unwrap();
    assert!(
        unused.contains(&"materials/new.material.ron".to_owned()),
        "{unused:?}"
    );
    assert!(unused.contains(&"textures/new.png".to_owned()));
    assert!(!unused.contains(&"textures/grid.png".to_owned()));
    assert!(!unused.contains(&"level.ron".to_owned()));
}

#[test]
fn collections_and_filters() {
    let dir = project("collections");
    let mut editor = open(&dir);
    editor
        .set_collection(
            "Floors",
            Collection::Fixed(vec!["textures/grid.png".into(), "arena.ron".into()]),
        )
        .unwrap();
    editor
        .set_collection(
            "Materials",
            Collection::Saved(Query {
                kinds: vec!["Material".into()],
                ..Query::default()
            }),
        )
        .unwrap();
    assert!(
        dir.join("collections.ron").is_file(),
        "kept beside ackee.toml"
    );
    assert_eq!(
        editor.collection_assets("Floors").unwrap(),
        ["textures/grid.png", "arena.ron"]
    );
    let materials = editor.collection_assets("Materials").unwrap();
    assert!(materials.contains(&"materials/stone.material.ron".to_owned()));
    assert!(materials.contains(&"materials/gold.material.ron".to_owned()));
    // A saved search sees an asset that arrives later.
    std::fs::write(
        dir.join("assets/materials/late.material.ron"),
        "(roughness: 0.5)",
    )
    .unwrap();
    editor.refresh_asset_db().unwrap();
    assert!(
        editor
            .collection_assets("Materials")
            .unwrap()
            .contains(&"materials/late.material.ron".to_owned())
    );
    editor.remove_collection("Floors").unwrap();
    assert!(editor.collection_assets("Floors").is_err());

    // Filters by tag and licence.
    let assets = dir.join("assets");
    editor
        .edit_assets(
            &[assets.join("textures/grid.png")],
            &BulkEdit::SetLicence(Some("CC0-1.0".into())),
        )
        .unwrap();
    let cc0 = editor
        .find_assets(&Query {
            licences: vec!["cc0-1.0".into()],
            ..Query::default()
        })
        .unwrap();
    assert_eq!(cc0.len(), 1);
    assert_eq!(cc0[0].path, "textures/grid.png");
    assert!(
        editor
            .edit_assets(
                &[assets.join("textures/grid.png")],
                &BulkEdit::SetLicence(Some("free for anything".into())),
            )
            .is_err(),
        "an SPDX expression is checked"
    );
}

/// 73c's test: bulk edits undo in one step.
#[test]
fn bulk_edits_undo_in_one_step() {
    let dir = project("bulk");
    let assets = dir.join("assets");
    std::fs::write(assets.join("textures/a.png"), png()).unwrap();
    std::fs::write(assets.join("textures/b.png"), png()).unwrap();
    let mut editor = open(&dir);
    let selected = [
        assets.join("textures/a.png"),
        assets.join("textures/b.png"),
        assets.join("materials/stone.material.ron"),
    ];
    let stone = read(assets.join("materials/stone.material.ron"));
    let changed = editor
        .edit_assets(&selected, &BulkEdit::AddTag("floor".into()))
        .unwrap();
    assert_eq!(changed, 3);
    assert_eq!(editor.history().undo_label(), Some("Edit 3 Assets"));
    let tagged = editor
        .find_assets(&Query {
            tags: vec!["floor".into()],
            ..Query::default()
        })
        .unwrap();
    assert_eq!(tagged.len(), 3);

    let changed = editor
        .edit_assets(
            &selected[..2],
            &BulkEdit::TextureSetting {
                field: "max_size".into(),
                value: serde_json::json!({ "full": 8 }),
            },
        )
        .unwrap();
    assert_eq!(changed, 2);
    assert!(read(assets.join("textures/a.png.texture.ron")).contains("full: Some(8)"));

    editor.undo().unwrap();
    assert!(!assets.join("textures/a.png.texture.ron").exists());
    assert!(!assets.join("textures/b.png.texture.ron").exists());
    editor.undo().unwrap();
    assert_eq!(read(assets.join("materials/stone.material.ron")), stone);
    assert!(!assets.join("textures/a.png.meta.ron").exists());
    editor.refresh_asset_db().unwrap();
    assert!(
        editor
            .find_assets(&Query {
                tags: vec!["floor".into()],
                ..Query::default()
            })
            .unwrap()
            .is_empty()
    );
}

/// 73e's test, through the editor: each rule's failure reaches the Problems panel with the
/// asset and the fix.
#[test]
fn the_rules_reach_the_problems_panel() {
    let dir = project("rules");
    let assets = dir.join("assets");
    let mut editor = open(&dir);
    let problems = editor.asset_problems();
    let size = problems
        .iter()
        .find(|p| p.rule == Rule::TextureSize && p.asset == "textures/grid.png")
        .unwrap_or_else(|| panic!("{problems:#?}"));
    assert!(
        size.message.contains("over the project's limit of 16"),
        "{size:?}"
    );
    assert!(size.fix.contains("textures/grid.png.texture.ron"));
    let sound = problems
        .iter()
        .find(|p| p.rule == Rule::Naming && p.asset == "sounds/jump.wav")
        .unwrap();
    assert!(sound.fix.contains("sfx_jump.wav"), "{sound:?}");
    assert!(!sound.error);

    // Saving a texture settings side-car that limits it settles it, on its next look.
    std::fs::write(
        assets.join("textures/grid.png.texture.ron"),
        "(max_size: (full: Some(16)))",
    )
    .unwrap();
    let now = editor
        .validate_asset(&assets.join("textures/grid.png"))
        .unwrap();
    assert!(now.iter().all(|p| p.rule != Rule::TextureSize), "{now:?}");
}
