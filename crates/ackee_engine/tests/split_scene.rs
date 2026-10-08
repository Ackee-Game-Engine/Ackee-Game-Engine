//! Phase 43e: the net arena split into sub-levels replays exactly as the whole scene does.
//!
//! `samples/net_arena_assets/level_split.ron` holds the arena's shell and lists its pillars,
//! crates and pickups as sub-levels loaded with it. The net arena's replay is simulated headless
//! with each scene, in Rust and in C++ (skipped without CMake, unless `ACKEE_REQUIRE_CPP=1`):
//! the reports -- every named entity's position, the globals, the sounds -- must be the same
//! to the byte, and the same in both languages.

mod support;

use ackee_engine::platform::InputRecording;
use ackee_project::Project;

const FRAMES: u64 = 600;

#[test]
fn the_split_net_arena_replays_byte_identically_to_the_whole_scene() {
    let samples = support::root().join("samples");
    let assets = samples.join("net_arena_assets");
    let recording = InputRecording::load(&assets.join("replays/play.ron")).unwrap();
    let mut compared = Vec::new();
    for language in ["rust", "cpp"] {
        let project = Project::load(&samples.join(format!("net_arena_{language}"))).unwrap();
        let name = project.manifest.project.name.clone();
        let module = match language {
            "rust" => Some(support::rust_module(&name)),
            _ => support::cpp_module(&name),
        };
        let Some(module) = module else {
            continue;
        };
        let layers = &project.manifest.physics.layers;
        let layers =
            ackee_engine::physics::CollisionLayers::new(&layers.names, &layers.ignore).unwrap();
        let mut reports = Vec::new();
        for scene in ["level.ron", "level_split.ron"] {
            let dir = support::scratch("split_scene", &format!("{language}_{scene}"));
            let report = support::simulate_scene_with_layers(
                Some(&module),
                &[],
                &assets.join(scene),
                Some(&assets.join("input.ron")),
                layers.clone(),
                recording.clone(),
                FRAMES,
                &dir,
            );
            assert_eq!(report.frames, FRAMES, "{name} {scene}");
            std::fs::write(dir.join("report.json"), report.to_json()).unwrap();
            reports.push(report.to_json());
        }
        assert!(
            reports[0].contains("Crate6") && reports[0].contains("Pickup3"),
            "the report names the sub-levels' entities"
        );
        assert_eq!(
            reports[0], reports[1],
            "{name}: the split scene plays differently"
        );
        compared.push(reports.remove(0));
    }
    if let [rust, cpp] = compared.as_slice() {
        assert_eq!(rust, cpp, "Rust and C++ differ");
    }
    if std::env::var_os("ACKEE_REQUIRE_CPP").is_some() {
        assert_eq!(compared.len(), 2);
    }
}
