//! Every sample in `samples/parity.toml` that has a replay, simulated headless in C++ and
//! Rust with the same input: the reports must be identical. `ackee parity` checks the same
//! samples in the player with screenshots and packaged builds.
//!
//! C++ samples are skipped when CMake is unavailable, unless `ACKEE_REQUIRE_CPP=1`.

mod support;

use ackee_engine::platform::InputRecording;
use ackee_project::Project;
use ackee_project::parity::{LANGUAGES, ParityTable};

#[test]
fn samples_simulate_identically_in_cpp_and_rust() {
    let samples = support::root().join("samples");
    let table = ParityTable::load(&samples.join("parity.toml")).unwrap();
    let mut compared = 0;
    for sample in &table.samples {
        let (Some(frames), Some(replay)) = (sample.simulate_frames, sample.replay_path(&samples))
        else {
            continue;
        };
        let recording = InputRecording::load(&replay).unwrap();
        let mut reports = Vec::new();
        for language in LANGUAGES {
            let project = Project::load(&sample.project_dir(&samples, language)).unwrap();
            let name = project.manifest.project.name.clone();
            let module = match language {
                "rust" => Some(support::rust_module(&name)),
                _ => support::cpp_module(&name),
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
            let dir = support::scratch("parity", &name);
            let layers = &project.manifest.physics.layers;
            let layers =
                ackee_engine::physics::CollisionLayers::new(&layers.names, &layers.ignore).unwrap();
            let report = support::simulate_scene_with_layers(
                &module,
                &project.graph_modules(),
                &scene,
                input.as_deref(),
                layers,
                recording.clone(),
                frames,
                &dir,
            );
            assert_eq!(report.frames, frames, "{name}");
            std::fs::write(dir.join("report.json"), report.to_json()).unwrap();
            reports.push((name, report.to_json()));
        }
        if let [(cpp, cpp_report), (rust, rust_report)] = reports.as_slice() {
            assert_eq!(cpp_report, rust_report, "{cpp} and {rust} differ");
            compared += 1;
        }
    }
    if std::env::var_os("ACKEE_REQUIRE_CPP").is_some() {
        assert!(compared >= 2, "compared {compared} samples");
    }
}
