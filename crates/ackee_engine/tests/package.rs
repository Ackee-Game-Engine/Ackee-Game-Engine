//! Cooked content packs: a game run from its `.ackpak` plays and renders exactly like the same
//! game run from loose files.
//!
//! GPU comparisons are skipped when no adapter is available, unless `ACKEE_REQUIRE_GPU=1`.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::cook::{CookKind, CookOptions, cook_to_file};
use ackee_engine::game::{GameAssets, GamePlugin, InputReplay};
use ackee_engine::platform::InputRecording;
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::vfs;

/// Cooks `samples/<assets>` and mounts the pack at a directory that doesn't exist on disk.
/// Returns the mount root.
fn cook_and_mount(assets: &str, scratch: &Path) -> PathBuf {
    let root = support::root().join("samples").join(assets);
    let pack_path = scratch.join(format!("{assets}.ackpak"));
    let report = cook_to_file(
        &CookOptions {
            root: root.clone(),
            scene: Some(root.join("level.ron")),
            input: Some(root.join("input.ron")),
        },
        &pack_path,
    )
    .unwrap();
    assert_eq!(report.count(CookKind::Scene), 1);
    assert_eq!(report.count(CookKind::InputMap), 1);
    assert!(
        report
            .skipped
            .iter()
            .all(|(name, _)| !name.ends_with(".ron") || name.starts_with("saves")),
        "{:?}",
        report.skipped
    );

    let mount_root = scratch.join(format!("{assets}_content"));
    assert!(!mount_root.exists());
    vfs::mount(&mount_root, vfs::Pack::open(&pack_path).unwrap());
    mount_root
}

fn game(module: &Path, assets: &Path, save_dir: &Path, replay: InputRecording) -> App {
    let mut app = App::new();
    app.load_module(module).unwrap_or_else(|e| panic!("{e}"));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets.to_owned(),
            scene: assets.join("level.ron"),
            save_dir: save_dir.to_owned(),
        },
        input_map: Some(assets.join("input.ron")),
        audio_output: false,
        hot_reload: false,
    });
    app.world_mut().insert_resource(InputReplay(replay));
    app
}

fn screenshot(app: App, frames: u64) -> Option<ImageData> {
    match app.run_headless(640, 360, frames) {
        Ok(image) => Some(image),
        Err(EngineError::Render(RenderError::NoAdapter(error)))
            if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
        {
            eprintln!("skipping GPU comparison: {error}");
            None
        }
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn packaged_blaster_matches_loose_files() {
    let scratch = support::scratch("package", "blaster");
    let packed = cook_and_mount("blaster_assets", &scratch);
    let loose = support::root().join("samples/blaster_assets");
    let replay = InputRecording::load(&loose.join("replays/play.ron")).unwrap();
    assert!(
        vfs::is_packed(packed.join("replays/play.ron")),
        "replays are packed too"
    );

    let module = support::rust_module("blaster_rust");
    let from_disk = support::simulate(&module, &loose, replay.clone(), 900, &scratch.join("a"));
    let from_pack = support::simulate(&module, &packed, replay.clone(), 900, &scratch.join("b"));
    assert!(from_disk.globals["score"] >= 50.0, "{from_disk:?}");
    assert_eq!(from_pack.to_json(), from_disk.to_json());
    assert!(
        scratch.join("b/start.ron").is_file(),
        "save games are written to the disk, not the pack"
    );

    let loose_image = screenshot(
        game(&module, &loose, &scratch.join("c"), replay.clone()),
        240,
    );
    let packed_image = screenshot(game(&module, &packed, &scratch.join("d"), replay), 240);
    if let (Some(loose_image), Some(packed_image)) = (loose_image, packed_image) {
        assert!(
            loose_image.rgba8 == packed_image.rgba8,
            "packed and loose frames differ"
        );
    }
}

#[test]
fn packaged_demo_uses_cooked_models() {
    let scratch = support::scratch("package", "demo");
    let packed = cook_and_mount("demo_assets", &scratch);
    let loose = support::root().join("samples/demo_assets");

    // The robot comes out of the pack as a cooked model identical to the imported glTF.
    let robot = packed.join("models/robot.gltf");
    let cooked = vfs::read_packed(&robot).unwrap().unwrap();
    assert!(ackee_engine::asset::cooked::is_cooked_model(&cooked));
    let from_pack = load_gltf(&robot).unwrap();
    let from_disk = load_gltf(loose.join("models/robot.gltf")).unwrap();
    assert!(from_pack.skeleton.is_some() && !from_pack.animations.is_empty());
    assert!(from_pack == from_disk, "cooked model differs from the glTF");

    let replay = InputRecording::load(&loose.join("replays/collect.ron")).unwrap();
    let module = support::rust_module("demo_rust");
    let from_disk = support::simulate(&module, &loose, replay.clone(), 900, &scratch.join("a"));
    let from_pack = support::simulate(&module, &packed, replay.clone(), 900, &scratch.join("b"));
    assert_eq!(from_pack.to_json(), from_disk.to_json());

    let loose_image = screenshot(
        game(&module, &loose, &scratch.join("c"), replay.clone()),
        180,
    );
    let packed_image = screenshot(game(&module, &packed, &scratch.join("d"), replay), 180);
    if let (Some(loose_image), Some(packed_image)) = (loose_image, packed_image) {
        assert!(
            loose_image.rgba8 == packed_image.rgba8,
            "packed and loose frames differ"
        );
    }
}

#[test]
fn cooking_rejects_broken_scenes() {
    let scratch = support::scratch("package", "broken");
    let assets = scratch.join("assets");
    std::fs::create_dir_all(assets.join("prefabs")).unwrap();
    std::fs::write(
        assets.join("level.ron"),
        "(entities: [(prefab: Some(\"prefabs/missing.ron\"))])",
    )
    .unwrap();
    std::fs::write(assets.join("notes.xyz"), "skipped").unwrap();
    let options = CookOptions {
        root: assets.clone(),
        scene: Some(assets.join("level.ron")),
        input: None,
    };
    let error = cook_to_file(&options, &scratch.join("out.ackpak")).unwrap_err();
    assert!(error.contains("missing.ron"), "{error}");

    std::fs::write(assets.join("level.ron"), "(entities: [(name: \"A\"").unwrap();
    let error = cook_to_file(&options, &scratch.join("out.ackpak")).unwrap_err();
    assert!(error.contains("level.ron"), "{error}");

    std::fs::write(
        assets.join("prefabs/rock.ron"),
        "(mesh: Some(Gltf(\"../../elsewhere/rock.gltf\")))",
    )
    .unwrap();
    std::fs::write(
        assets.join("level.ron"),
        "(entities: [(prefab: Some(\"prefabs/rock.ron\"))])",
    )
    .unwrap();
    let error = cook_to_file(&options, &scratch.join("out.ackpak")).unwrap_err();
    assert!(error.contains("outside the asset directory"), "{error}");
    std::fs::write(
        assets.join("prefabs/rock.ron"),
        "(sprite: Some((texture: Some(\"rock.png\"))))",
    )
    .unwrap();
    let error = cook_to_file(&options, &scratch.join("out.ackpak")).unwrap_err();
    assert!(
        error.contains("`rock.png`, which does not exist"),
        "{error}"
    );
    std::fs::write(
        assets.join("prefabs/rock.ron"),
        "(mesh: Some(Cube), material: Some((normal_map: Some(\"rock_normal.png\"))))",
    )
    .unwrap();
    let error = cook_to_file(&options, &scratch.join("out.ackpak")).unwrap_err();
    assert!(
        error.contains("`rock_normal.png`, which does not exist"),
        "material maps are checked too: {error}"
    );
    std::fs::remove_file(assets.join("prefabs/rock.ron")).unwrap();

    std::fs::write(
        assets.join("level.ron"),
        "(entities: [(name: Some(\"A\"))])",
    )
    .unwrap();
    let report = cook_to_file(&options, &scratch.join("out.ackpak")).unwrap();
    assert_eq!(report.files.len(), 1);
    assert_eq!(
        report.skipped,
        [("notes.xyz".to_string(), "unknown file type")]
    );

    let outside = CookOptions {
        scene: Some(scratch.join("elsewhere.ron")),
        ..options
    };
    assert!(
        cook_to_file(&outside, &scratch.join("out.ackpak"))
            .unwrap_err()
            .contains("inside")
    );
}
