//! The Phase 3 demo in both languages: same scene, same input, same outcome.
//!
//! Builds `samples/demo_rust` (Cargo) and `samples/demo_cpp` (CMake), then simulates
//! each without a GPU. The C++ test is skipped when CMake is unavailable, unless
//! `ACKEE_REQUIRE_CPP=1`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use ackee_engine::game::{GameAssets, GamePlugin, GameReport, InputReplay};
use ackee_engine::platform::{InputRecording, KeyCode, KeyEvent};
use ackee_engine::prelude::*;

const FRAMES: u64 = 360;

fn root() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    match path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(stripped) => PathBuf::from(stripped),
        None => path,
    }
}

fn assets() -> PathBuf {
    root().join("samples/demo_assets")
}

fn rust_module() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target = root().join("target/ackee-test-modules/demo_rust");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "demo_rust", "--target-dir"])
            .arg(&target)
            .current_dir(root())
            .status()
            .unwrap();
        assert!(status.success(), "building demo_rust failed");
        target.join("debug").join(format!(
            "{}demo_rust{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ))
    })
    .clone()
}

fn cpp_module() -> Option<PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        let required = std::env::var_os("ACKEE_REQUIRE_CPP").is_some();
        if Command::new("cmake").arg("--version").output().is_err() {
            assert!(!required, "cmake is required for the C++ demo");
            eprintln!("skipping C++ demo: cmake not found");
            return None;
        }
        let build = root().join("target/ackee-test-modules/demo_cpp");
        let ok = |cmd: &mut Command| cmd.status().is_ok_and(|s| s.success());
        let built = ok(Command::new("cmake")
            .arg("-S")
            .arg(root().join("samples/demo_cpp"))
            .arg("-B")
            .arg(&build))
            && ok(Command::new("cmake").arg("--build").arg(&build).args([
                "--config",
                "Debug",
                "--parallel",
            ]));
        assert!(built || !required, "building demo_cpp failed");
        built.then(|| {
            build
                .join("bin")
                .join(format!("demo_cpp{}", std::env::consts::DLL_SUFFIX))
        })
    })
    .clone()
}

fn simulate(module: &Path, recording: InputRecording, frames: u64, save_dir: &Path) -> GameReport {
    let mut app = App::new();
    app.load_module(module).unwrap_or_else(|e| panic!("{e}"));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets(),
            scene: assets().join("level.ron"),
            save_dir: save_dir.to_owned(),
        },
        input_map: Some(assets().join("input.ron")),
        audio_output: false,
        hot_reload: false,
    });
    app.world_mut().insert_resource(InputReplay(recording));
    let world = app.run_simulation(frames).unwrap();
    GameReport::capture(&world)
}

fn scratch(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/demo").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn assert_played_the_level(report: &GameReport, language: &str) {
    assert_eq!(report.frames, FRAMES, "{language}");
    let score = report.globals.get("score").copied().unwrap_or_default();
    assert_eq!(
        score, 2.0,
        "{language}: collected the two pickups on the path ({report:?})"
    );
    assert!(
        !report.positions.contains_key("PickupPath1")
            && !report.positions.contains_key("PickupPath2")
    );
    assert!(
        report.positions.contains_key("PickupPlatform"),
        "other pickups remain"
    );
    let player = report.positions["Player"];
    assert!(
        player.z < -1.0,
        "{language}: walked forward past the pickups, at {player}"
    );
    assert!(
        (player.y - 0.9).abs() < 0.15,
        "{language}: standing on the floor, at {player}"
    );
    assert!(
        report
            .sounds
            .iter()
            .filter(|s| *s == "sounds/pickup.wav")
            .count()
            == 2,
        "{:?}",
        report.sounds
    );
    assert!(
        report.sounds.iter().any(|s| s == "sounds/jump.wav"),
        "{:?}",
        report.sounds
    );
    let crate3 = report.positions["Crate3"];
    assert!(
        (crate3.y - 1.5).abs() < 0.05,
        "{language}: stacked crate settled in place, at {crate3}"
    );
}

#[test]
fn rust_demo_plays_the_recorded_route() {
    let recording = InputRecording::load(&assets().join("replays/collect.ron")).unwrap();
    let report = simulate(&rust_module(), recording, FRAMES, &scratch("rust"));
    assert_played_the_level(&report, "Rust");
}

#[test]
fn cpp_and_rust_demos_behave_identically() {
    let Some(cpp) = cpp_module() else { return };
    let recording = InputRecording::load(&assets().join("replays/collect.ron")).unwrap();
    let rust_dir = scratch("parity_rust");
    let cpp_dir = scratch("parity_cpp");
    let rust_report = simulate(&rust_module(), recording.clone(), FRAMES, &rust_dir);
    let cpp_report = simulate(&cpp, recording, FRAMES, &cpp_dir);
    std::fs::write(rust_dir.join("report.json"), rust_report.to_json()).unwrap();
    std::fs::write(cpp_dir.join("report.json"), cpp_report.to_json()).unwrap();
    assert_played_the_level(&cpp_report, "C++");

    assert_eq!(
        cpp_report.globals.keys().collect::<Vec<_>>(),
        rust_report.globals.keys().collect::<Vec<_>>()
    );
    for (name, value) in &rust_report.globals {
        assert!(
            (cpp_report.globals[name] - value).abs() < 1e-4,
            "global {name}: C++ {} vs Rust {value}",
            cpp_report.globals[name]
        );
    }
    assert_eq!(
        cpp_report.positions.keys().collect::<Vec<_>>(),
        rust_report.positions.keys().collect::<Vec<_>>()
    );
    for (name, position) in &rust_report.positions {
        let difference = (cpp_report.positions[name] - *position).length();
        assert!(
            difference < 1e-3,
            "{name}: C++ {} vs Rust {position} (difference {difference})",
            cpp_report.positions[name]
        );
    }
    assert_eq!(cpp_report.sounds, rust_report.sounds);
}

#[test]
fn save_and_load_restore_the_level() {
    let key = |frame, key, down| KeyEvent { frame, key, down };
    let recording = InputRecording {
        events: vec![
            key(20, KeyCode::F5, true),
            key(21, KeyCode::F5, false),
            key(25, KeyCode::KeyW, true),
            key(160, KeyCode::KeyW, false),
            key(200, KeyCode::F9, true),
            key(201, KeyCode::F9, false),
        ],
    };
    let dir = scratch("save_load");

    // Before loading: two pickups collected.
    let before = simulate(&rust_module(), recording.clone(), 190, &dir);
    assert_eq!(before.globals["score"], 2.0);
    assert!(dir.join("quicksave.ron").is_file(), "the game was saved");

    // After loading the save from frame 20: score, pickups and player position are back.
    let after = simulate(&rust_module(), recording, 240, &dir);
    assert_eq!(after.globals["score"], 0.0, "{after:?}");
    assert!(
        after.positions.contains_key("PickupPath1") && after.positions.contains_key("PickupPath2")
    );
    let player = after.positions["Player"];
    assert!(
        player.z > 7.0,
        "player restored near the start, at {player}"
    );

    let saved = ackee_engine::scene::format::SceneFile::load(&dir.join("quicksave.ron")).unwrap();
    assert!(
        saved
            .entities
            .iter()
            .any(|e| e.name.as_deref() == Some("Player"))
    );
}
