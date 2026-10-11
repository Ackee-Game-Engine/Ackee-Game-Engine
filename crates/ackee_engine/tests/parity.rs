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
