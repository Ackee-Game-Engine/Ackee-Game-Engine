//! Every sample in `samples/parity.toml` that has a replay, simulated headless in C++ and
//! Rust (and graphs, for samples with a graph version) with the same input: the reports must
//! be identical. `ackee parity` checks the same
//! samples in the player with screenshots and packaged builds. A row's `graphics` are in force
//! from the first frame here too, as gameplay's overrides.
//!
//! C++ samples are skipped when CMake is unavailable, unless `ACKEE_REQUIRE_CPP=1`.

mod support;

use ackee_engine::platform::InputRecording;
use ackee_project::Project;
use ackee_project::parity::{GRAPH, ParityTable};

#[test]
fn samples_simulate_identically_in_every_language() {
    let samples = support::root().join("samples");
    let table = ParityTable::load(&samples.join("parity.toml")).unwrap();
    let mut compared = 0;
    // `ACKEE_PARITY_ONLY=name` simulates one row, for working on a sample.
    let only = std::env::var("ACKEE_PARITY_ONLY").ok();
    for sample in &table.samples {
        if only.as_deref().is_some_and(|only| only != sample.name) {
            continue;
        }
        let (Some(frames), Some(replay)) = (sample.simulate_frames, sample.replay_path(&samples))
        else {
            continue;
        };
        let recording = InputRecording::load(&replay).unwrap();
        let mut reports = Vec::new();
        for language in sample.languages() {
            let project = Project::load(&sample.project_dir(&samples, language)).unwrap();
            let name = project.manifest.project.name.clone();
            let module = match language {
                "rust" => Some(Some(support::rust_module(&name))),
                GRAPH => Some(None),
                _ => support::cpp_module(&name).map(Some),
            };
            let Some(module) = module else {
                continue;
            };
            let game = project
                .manifest
                .game
                .as_ref()
                .unwrap_or_else(|| panic!("{name}: a replayed sample needs a [game] scene"));
            let scene = ackee_project::normalize(&project.dir.join(&game.scene)).unwrap();
            let input = game
                .input
                .as_ref()
                .map(|input| ackee_project::normalize(&project.dir.join(input)).unwrap());
            // The row's name rather than the project's: two rows can share a project.
            let dir = support::scratch("parity", &format!("{}_{language}", sample.name));
            let layers = &project.manifest.physics.layers;
            let layers =
                ackee_engine::physics::CollisionLayers::new(&layers.names, &layers.ignore).unwrap();
            let report = support::simulate_scene_with_graphics(
                module.as_deref(),
                &project.graph_modules(),
                &scene,
                input.as_deref(),
                layers,
                &sample.graphics,
                &project.manifest.audio,
                recording.clone(),
                frames,
                &dir,
            );
            assert_eq!(report.frames, frames, "{name}");
            std::fs::write(dir.join("report.json"), report.to_json()).unwrap();
            reports.push((name, report.to_json()));
        }
        if sample.name == "reach"
            && let Some((name, report)) = reports.first()
        {
            // The hit is compared by its entity and its position as well as its distance, and a
            // velocity taken while the crate slides is in the report, so a zero cannot pass.
            for global in ["ray_on_crate", "ray_x", "ray_y", "ray_z", "crate_vz_moving"] {
                assert!(
                    report.contains(&format!("\"{global}\"")),
                    "{name}: {report}"
                );
            }
            assert!(
                !report.contains("\"crate_vz_moving\": 0,"),
                "{name}: the sliding crate's velocity is not zero: {report}"
            );
        }
        // Two languages that both ignored the fingers would agree too (Phase 100A14).
        if sample.name == "platformer_touch" {
            for (name, report) in &reports {
                assert!(
                    report.contains("\"coins\": 11"),
                    "{name}: the touches play the level: {report}"
                );
            }
        }
        if sample.name == "demo_opening"
            && let Some((name, report)) = reports.first()
        {
            // Caught inside the opening: its time and the sun it dims are in the report.
            assert!(
                report
                    .contains("\"cutscenes/opening.sequence.ron Sun DirectionalLight.intensity\""),
                "{name}: {report}"
            );
        }
        if let [(first, first_report), others @ ..] = reports.as_slice()
            && !others.is_empty()
        {
            for (other, other_report) in others {
                assert_eq!(first_report, other_report, "{first} and {other} differ");
            }
            compared += 1;
        }
    }
    if std::env::var_os("ACKEE_REQUIRE_CPP").is_some() {
        let wanted = if only.is_some() { 1 } else { 2 };
        assert!(compared >= wanted, "compared {compared} samples");
    }
}

/// The table and the engine agree on how a row's graphics settings travel: one variable name,
/// the same names, and text the engine reads back as the numbers the table wrote.
#[test]
fn parity_graphics_reach_the_engine_as_written() {
    use ackee_engine::render_volumes::{GRAPHICS_ENV, GRAPHICS_ENV_NAMES, parse_graphics_settings};
    use ackee_project::parity::GRAPHICS_SETTINGS;

    assert_eq!(ackee_project::parity::GRAPHICS_ENV, GRAPHICS_ENV);
    let table: Vec<&str> = GRAPHICS_SETTINGS.iter().map(|(name, _)| *name).collect();
    assert_eq!(table, GRAPHICS_ENV_NAMES);

    let samples = support::root().join("samples");
    let table = ParityTable::load(&samples.join("parity.toml")).unwrap();
    let mut rows = 0;
    for sample in &table.samples {
        let Some(text) = sample.graphics_env() else {
            continue;
        };
        let parsed = parse_graphics_settings(&text).unwrap();
        let written: Vec<(String, f32)> = sample
            .graphics
            .iter()
            .map(|(name, value)| (name.clone(), *value))
            .collect();
        assert_eq!(parsed, written, "{}", sample.name);
        rows += 1;
    }
    assert!(rows > 0, "the table has rows with graphics settings");
    // An awkward number survives the trip exactly.
    let awkward = std::collections::BTreeMap::from([("sharpness".to_owned(), 0.1_f32 + 0.2)]);
    let text = ackee_project::parity::graphics_env_value(&awkward);
    assert_eq!(parse_graphics_settings(&text).unwrap()[0].1, 0.1_f32 + 0.2);
}

/// Whether anything under an asset directory is an image or a model: all a cook could
/// block-compress.
fn has_images_or_models(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir).unwrap().flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            return has_images_or_models(&path);
        }
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        ackee_engine::asset::is_texture_file(&path) || matches!(extension.as_str(), "gltf" | "glb")
    })
}

/// `ackee parity` holds a packaged row's frame to its loose one byte for byte, and block
/// compression is lossy: the starter shooter's BC7 and BC5 maps moved a fifth of its pixels,
/// by up to eight levels. So a packaged row's pack holds no block-compressed texture, on its
/// own or in a model.
///
/// A project that says `[cook] compress_textures = false` stores RGBA8 and half floats, which
/// `tests/package.rs` holds to the loose frame, so its row is counted and not cooked; nor is a
/// row with no image and no model among its assets. Every other packaged row is cooked here
/// as `ackee package` cooks it and its pack read back: a row that gains a material texture
/// without the setting fails here in seconds, with the texture's name, rather than at the end
/// of a parity run with two screenshots that differ. `ACKEE_PARITY_ONLY=name` checks one row.
#[test]
fn packaged_rows_cook_no_block_compressed_textures() {
    use ackee_engine::asset::{TextureData, cooked};
    use ackee_engine::cook::{CookOptions, cook_to_file};

    let encoding = |texture: &TextureData| match texture {
        TextureData::Cooked(texture) => Some(texture.encoding),
        TextureData::Streamed(texture) => Some(texture.encoding),
        TextureData::Image(_) => None,
    };
    let samples = support::root().join("samples");
    let table = ParityTable::load(&samples.join("parity.toml")).unwrap();
    let only = std::env::var("ACKEE_PARITY_ONLY").ok();
    // Built virtual geometry and baked navigation, kept between runs as `ackee package` keeps
    // them under the project.
    let cache = support::root().join("target/ackee-test-scratch/parity_cook_cache");
    // The languages of a row cook the same assets, mostly with the same settings.
    let mut cooked_already = std::collections::HashSet::new();
    let (mut uncompressed, mut cooked_rows) = (0, 0);
    for sample in table
        .samples
        .iter()
        .filter(|sample| sample.package || sample.static_link)
        .filter(|sample| only.as_deref().is_none_or(|only| only == sample.name))
    {
        for language in sample.languages() {
            let project = Project::load(&sample.project_dir(&samples, language)).unwrap();
            let name = &project.manifest.project.name;
            let cook = &project.manifest.cook;
            if !cook.compress_textures {
                uncompressed += 1;
                continue;
            }
            // Without a scene there is nothing to cook.
            let Some(game) = project.manifest.game.as_ref() else {
                continue;
            };
            let scene = ackee_project::normalize(&project.dir.join(&game.scene)).unwrap();
            let input = game
                .input
                .as_ref()
                .map(|input| ackee_project::normalize(&project.dir.join(input)).unwrap());
            if !cooked_already.insert((scene.clone(), input.clone(), format!("{cook:?}"))) {
                continue;
            }
            if !has_images_or_models(scene.parent().unwrap()) {
                continue;
            }
            let scratch = support::scratch("parity_cook", &format!("{}_{language}", sample.name));
            let pack_path = scratch.join("game.ackpak");
            cook_to_file(
                &CookOptions {
                    root: scene.parent().unwrap().to_owned(),
                    scene: Some(scene),
                    input,
                    compress_textures: cook.compress_textures,
                    small_textures: cook.small_textures,
                    quantize_meshes: cook.quantize_meshes,
                    compress_animations: cook.compress_animations,
                    stream_textures: cook.stream_textures,
                    stream_min_size: cook.stream_min_size,
                    cache: Some(cache.clone()),
                    ..Default::default()
                },
                &pack_path,
            )
            .unwrap_or_else(|error| panic!("{name}: {error}"));
            cooked_rows += 1;

            let pack = ackee_engine::vfs::Pack::open(&pack_path).unwrap();
            let mut lossy = Vec::new();
            for entry in pack.entries() {
                let bytes = pack.read(&entry.name).unwrap().unwrap();
                let mut check = |what: String, texture: &TextureData| {
                    if let Some(encoding) = encoding(texture).filter(|e| e.is_block_compressed()) {
                        lossy.push(format!("{what} ({})", encoding.label()));
                    }
                };
                if cooked::is_cooked_texture(&bytes) {
                    let texture = cooked::decode_texture_data(&bytes, &entry.name).unwrap();
                    check(entry.name.clone(), &texture);
                } else if cooked::is_cooked_model(&bytes) {
                    let model = cooked::decode_model_at(&bytes, &entry.name).unwrap();
                    for (index, image) in model.images.iter().enumerate() {
                        check(format!("{} image {index}", entry.name), image);
                    }
                }
            }
            assert!(
                lossy.is_empty(),
                "{name} (row `{}`) is packaged with block-compressed textures, so its packaged \
                 frame cannot be its loose one: {}. Block compression is lossy; a textured \
                 sample with a packaged row says `[cook] compress_textures = false` in its \
                 ackee.toml, in every language.",
                sample.name,
                lossy.join(", ")
            );
        }
    }
    if only.is_none() {
        // The textured rows and the untextured ones: both arms above are taken.
        assert!(
            uncompressed >= 12 && cooked_rows >= 2,
            "{uncompressed} projects keep their textures uncompressed, {cooked_rows} were cooked"
        );
    }
}
