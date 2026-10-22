//! Cooked content packs: a game run from its `.ackpak` plays exactly like the same game run
//! from loose files, and renders exactly like them unless its textures are block-compressed.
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
fn cook_and_mount(assets: &str, scratch: &Path, compress_textures: bool) -> PathBuf {
    let root = support::root().join("samples").join(assets);
    let pack_path = scratch.join(format!("{assets}.ackpak"));
    let report = cook_to_file(
        &CookOptions {
            root: root.clone(),
            scene: Some(root.join("level.ron")),
            input: Some(root.join("input.ron")),
            compress_textures,
            cache: None,
            ..Default::default()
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
        physics_layers: Default::default(),
        net: Default::default(),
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
    let packed = cook_and_mount("blaster_assets", &scratch, true);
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
fn packaged_demo_uses_cooked_models_and_textures() {
    use ackee_engine::asset::{TextureData, TextureEncoding, cooked};

    let loose = support::root().join("samples/demo_assets");
    let replay = InputRecording::load(&loose.join("replays/collect.ron")).unwrap();
    let module = support::rust_module("demo_rust");
    let scratch = support::scratch("package", "demo");
    let loose_image = screenshot(
        game(&module, &loose, &scratch.join("loose"), replay.clone()),
        180,
    );

    for compress in [false, true] {
        let scratch = support::scratch("package", &format!("demo_compress_{compress}"));
        let packed = cook_and_mount("demo_assets", &scratch, compress);
        assert!(
            vfs::is_packed(packed.join("materials/gold.material.ron")),
            "material files are packed"
        );

        // Models come out of the pack as cooked models: the imported glTF, with their
        // textures cooked.
        let robot = packed.join("models/robot.gltf");
        assert!(cooked::is_cooked_model(
            &vfs::read_packed(&robot).unwrap().unwrap()
        ));
        let from_pack = load_gltf(&robot).unwrap();
        let from_disk = load_gltf(loose.join("models/robot.gltf")).unwrap();
        assert!(from_pack.skeleton.is_some() && !from_pack.animations.is_empty());
        let encoding = if compress {
            TextureEncoding::Bc7
        } else {
            TextureEncoding::Rgba8
        };
        let cooked_encoding = |model: &ModelData| match &model.images[0] {
            TextureData::Cooked(texture) => texture.encoding,
            TextureData::Streamed(texture) => texture.encoding,
            TextureData::Image(_) => panic!("the model's texture is cooked"),
        };
        // The robot's 4x1 palette isn't a whole number of blocks, so it stays RGBA8.
        assert_eq!(cooked_encoding(&from_pack), TextureEncoding::Rgba8);
        let crate_model = load_gltf(packed.join("models/cube.gltf")).unwrap();
        assert_eq!(cooked_encoding(&crate_model), encoding);
        assert!(
            from_pack.primitives == from_disk.primitives
                && from_pack.materials == from_disk.materials
                && from_pack.skeleton == from_disk.skeleton
                && from_pack.animations == from_disk.animations,
            "cooked model differs from the glTF"
        );

        // The floor texture is a cooked texture under its own name. At 256² its top level
        // streams (Phase 28i): a side entry beside it, which a renderer without a texture
        // budget reads as the texture loads.
        let grid_name = packed.join("textures/grid.png");
        let grid = vfs::read_packed(&grid_name).unwrap().unwrap();
        let TextureData::Streamed(grid) =
            cooked::decode_texture_data(&grid, &grid_name.to_string_lossy()).unwrap()
        else {
            panic!("a 256² material texture streams");
        };
        assert_eq!(grid.encoding, encoding);
        assert_eq!(grid.streamed(), 1);
        assert!(vfs::is_packed(packed.join("textures/grid.png.m0")));
        assert_eq!(grid.to_cooked().unwrap().levels.len(), 9);

        let from_disk = support::simulate(&module, &loose, replay.clone(), 900, &scratch.join("a"));
        let from_pack =
            support::simulate(&module, &packed, replay.clone(), 900, &scratch.join("b"));
        assert_eq!(from_pack.to_json(), from_disk.to_json());

        let packed_image = screenshot(
            game(&module, &packed, &scratch.join("d"), replay.clone()),
            180,
        );
        if let (Some(loose_image), Some(packed_image)) = (&loose_image, packed_image) {
            if compress {
                // Block compression is lossy, but only slightly.
                let error = loose_image
                    .rgba8
                    .iter()
                    .zip(&packed_image.rgba8)
                    .map(|(a, b)| u64::from(a.abs_diff(*b)))
                    .sum::<u64>() as f64
                    / loose_image.rgba8.len() as f64;
                assert!(error < 1.5, "mean error {error}");
                assert!(
                    loose_image.rgba8 != packed_image.rgba8,
                    "BC textures were used"
                );
            } else {
                assert!(
                    loose_image.rgba8 == packed_image.rgba8,
                    "uncompressed cooked textures render exactly like the loose files"
                );
            }
        }
    }
}

/// Writes a 32x16 equirectangular sky: bright above the horizon, dark below.
fn write_sky(path: &Path) {
    let (width, height) = (32, 16);
    let pixels: Vec<image::Rgb<f32>> = (0..width * height)
        .map(|i| {
            if i / width < height / 2 {
                image::Rgb([2.0, 1.5, 1.0])
            } else {
                image::Rgb([0.05, 0.05, 0.05])
            }
        })
        .collect();
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    image::codecs::hdr::HdrEncoder::new(file)
        .encode(&pixels, width as usize, height as usize)
        .unwrap();
}

#[test]
fn skies_are_cooked_into_environments() {
    use ackee_engine::asset::cooked;
    use ackee_engine::asset::environment::{Environment, HdrImage};

    let scratch = support::scratch("package", "sky");
    let assets = scratch.join("assets");
    std::fs::create_dir_all(assets.join("skies")).unwrap();
    std::fs::write(
        assets.join("level.ron"),
        "(environment: (skybox: Some(\"skies/missing.hdr\")), entities: [(name: Some(\"A\"))])",
    )
    .unwrap();
    let options = CookOptions {
        root: assets.clone(),
        scene: Some(assets.join("level.ron")),
        input: None,
        compress_textures: true,
        cache: None,
        ..Default::default()
    };
    let error = cook_to_file(&options, &scratch.join("out.ackpak")).unwrap_err();
    assert!(
        error.contains("`skies/missing.hdr`, which does not exist"),
        "the scene's sky is checked: {error}"
    );

    write_sky(&assets.join("skies/day.hdr"));
    std::fs::write(
        assets.join("level.ron"),
        "(environment: (skybox: Some(\"skies/day.hdr\")), entities: [(name: Some(\"A\"))])",
    )
    .unwrap();
    let pack_path = scratch.join("sky.ackpak");
    let report = cook_to_file(&options, &pack_path).unwrap();
    assert_eq!(report.count(CookKind::Environment), 1);

    let mount_root = scratch.join("sky_content");
    vfs::mount(&mount_root, vfs::Pack::open(&pack_path).unwrap());
    let packed = vfs::read_packed(mount_root.join("skies/day.hdr"))
        .unwrap()
        .unwrap();
    assert!(cooked::is_cooked_environment(&packed));
    let source = HdrImage::decode(&std::fs::read(assets.join("skies/day.hdr")).unwrap()).unwrap();
    let expected = Environment::from_equirectangular(&source, Default::default());
    assert_eq!(
        ackee_engine::asset::load_environment(mount_root.join("skies/day.hdr")).unwrap(),
        expected,
        "the packed environment is the one the loose sky gives"
    );
    assert_eq!(
        ackee_engine::asset::load_environment(assets.join("skies/day.hdr")).unwrap(),
        expected
    );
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
        compress_textures: true,
        cache: None,
        ..Default::default()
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
    std::fs::write(
        assets.join("prefabs/rock.ron"),
        "(mesh: Some(Cube), material: Some((asset: Some(\"rock.material.ron\"))))",
    )
    .unwrap();
    let error = cook_to_file(&options, &scratch.join("out.ackpak")).unwrap_err();
    assert!(
        error.contains("`rock.material.ron`, which does not exist"),
        "material files are checked: {error}"
    );
    std::fs::write(
        assets.join("rock.material.ron"),
        "(texture: Some(\"rock_color.png\"))",
    )
    .unwrap();
    let error = cook_to_file(&options, &scratch.join("out.ackpak")).unwrap_err();
    assert!(
        error.contains("`rock.material.ron` uses `rock_color.png`, which does not exist"),
        "and so are their textures: {error}"
    );
    std::fs::remove_file(assets.join("rock.material.ron")).unwrap();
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

/// Phase 15k: `ackee cook` runs on the worker pool, and the pack it writes must not depend on
/// how many workers there were. The two runs are separate processes, because the pool's size is
/// fixed for the life of one.
/// A post effect's WGSL goes into the pack with its `*.post.ron`, so a packaged game runs its
/// effects (the playground's `dusk` did not, and its packaged frames lost it).
#[test]
fn a_post_effects_shader_is_packed_with_it() {
    let scratch = support::scratch("package", "post_effect");
    let assets = scratch.join("assets");
    std::fs::create_dir_all(assets.join("effects")).unwrap();
    let sample = support::root().join("samples/ragdoll_playground_assets/effects");
    for file in ["dusk.post.ron", "dusk.wgsl"] {
        std::fs::copy(sample.join(file), assets.join("effects").join(file)).unwrap();
    }
    std::fs::write(
        assets.join("level.ron"),
        "(environment: (post_effects: [\"effects/dusk.post.ron\"]), entities: [])",
    )
    .unwrap();
    let pack_path = scratch.join("post.ackpak");
    let report = cook_to_file(
        &CookOptions {
            root: assets.clone(),
            scene: Some(assets.join("level.ron")),
            cache: None,
            ..Default::default()
        },
        &pack_path,
    )
    .unwrap();
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert_eq!(report.count(CookKind::PostEffect), 1);

    let mount_root = scratch.join("post_content");
    assert!(!mount_root.exists());
    vfs::mount(&mount_root, vfs::Pack::open(&pack_path).unwrap());
    let (desc, shader) =
        ackee_engine::render_extras::load_post_effect(&mount_root, "effects/dusk.post.ron")
            .unwrap();
    assert_eq!(desc.shader, "effects/dusk.wgsl");
    assert_eq!(
        shader,
        std::fs::read_to_string(sample.join("dusk.wgsl")).unwrap()
    );
}

#[test]
fn a_pack_is_identical_however_many_threads_cooked_it() {
    if std::env::var("ACKEE_COOK_THREAD_CHILD").is_ok() {
        let scratch =
            std::env::temp_dir().join(format!("ackee-cook-threads-{}", std::process::id()));
        std::fs::create_dir_all(&scratch).unwrap();
        let root = support::root().join("samples").join("demo_assets");
        let pack_path = scratch.join("demo.ackpak");
        cook_to_file(
            &CookOptions {
                root: root.clone(),
                scene: Some(root.join("level.ron")),
                input: Some(root.join("input.ron")),
                compress_textures: true,
                cache: None,
                ..Default::default()
            },
            &pack_path,
        )
        .unwrap();
        let bytes = std::fs::read(&pack_path).unwrap();
        let _ = std::fs::remove_dir_all(&scratch);
        // A digest rather than the bytes: the pack is megabytes and only equality matters.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in &bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        println!("PACK {} {hash:#018x}", bytes.len());
        return;
    }

    let exe = std::env::current_exe().expect("the test binary's path");
    let pack_with = |threads: &str| -> String {
        let output = std::process::Command::new(&exe)
            .args([
                "a_pack_is_identical_however_many_threads_cooked_it",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_COOK_THREAD_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("running this test binary again");
        assert!(
            output.status.success(),
            "the {threads}-thread cook failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("PACK ").map(str::to_owned))
            .unwrap_or_else(|| panic!("the {threads}-thread cook printed nothing"))
    };

    let one = pack_with("1");
    let many = pack_with("8");
    assert_eq!(one, many, "the thread count changed the pack");
    println!("pack on 1 and on 8 threads: {one}");
}
