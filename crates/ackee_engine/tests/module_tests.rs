//! Phase 44d: tests written in modules, run by `ackee_engine::testing` as `ackee test` runs
//! them, in Rust and C++.
//!
//! The probes' tests: one that fails on its fifth frame, whose failure names the test, the frame
//! and the message; one that passes by saying nothing; and two that save into a slot of the same
//! name and read it back side by side, each finding its own. Breachline's own suite passes,
//! and its scripted run unlocks its achievements against the recording backend.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::testing::{TestSetup, list_tests, run_test};

fn assets(name: &str) -> PathBuf {
    let dir = support::scratch("module_tests", name);
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(name: Some("Camera"), camera: Some(()))])"#,
    )
    .unwrap();
    dir
}

fn setup(module: &Path, assets: &Path) -> TestSetup {
    TestSetup {
        modules: vec![module.to_owned()],
        asset_root: assets.to_owned(),
        ..TestSetup::default()
    }
}

/// The probe's failing and passing tests, by their names in that language.
fn failing_and_passing(module: &Path, failing: &str, passing: &str, scratch: &str) {
    let assets = assets(scratch);
    let setup = setup(module, &assets);
    let tests = list_tests(&setup).unwrap();
    let find = |name: &str| {
        tests
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("no {name} in {tests:?}"))
    };
    let failed = run_test(&setup, find(failing), &assets.join("saves").join(failing)).unwrap();
    let (frame, message) = failed.failure.clone().expect("it fails");
    assert_eq!(message, "the door is shut");
    assert!((4..=6).contains(&frame), "on its fifth frame: {frame}");
    assert!(failed.frames < 30, "and stops there: {}", failed.frames);
    let summary = failed.summary();
    assert!(
        summary.contains(failing) && summary.contains(&format!("frame {frame}")),
        "{summary}"
    );
    let passed = run_test(&setup, find(passing), &assets.join("saves").join(passing)).unwrap();
    assert!(passed.passed(), "{}", passed.summary());
    assert_eq!(passed.frames, 10, "it ran all its frames");
}

#[test]
fn a_failing_rust_test_names_itself_and_its_frame() {
    let module = support::rust_module("probe_rust");
    failing_and_passing(&module, "fails_on_frame", "passes_quietly", "rust");
}

#[test]
fn a_failing_cpp_test_names_itself_and_its_frame() {
    let Some(module) = support::cpp_module_from(
        &support::root().join("crates/ackee_script_host/test_modules/probe_cpp"),
        "cpp",
        "probe_cpp20",
    ) else {
        return;
    };
    failing_and_passing(&module, "CppFailsOnFrame", "CppPassesQuietly", "cpp");
}

#[test]
fn tests_side_by_side_do_not_share_save_slots() {
    let module = support::rust_module("probe_rust");
    let assets = assets("saves");
    let setup = setup(&module, &assets);
    let tests = list_tests(&setup).unwrap();
    // As `ackee test` lays them out: a save directory a test, under one run's directory.
    let run = assets.join("run");
    let results: Vec<_> = std::thread::scope(|scope| {
        ["saves_first", "saves_second"]
            .map(|name| {
                let test = tests.iter().find(|t| t.name == name).unwrap();
                let (setup, dir) = (&setup, run.join(name));
                scope.spawn(move || run_test(setup, test, &dir).unwrap())
            })
            .map(|thread| thread.join().unwrap())
            .to_vec()
    });
    for result in results {
        assert!(result.passed(), "{}", result.summary());
    }
}

#[test]
fn breachline_passes_its_own_tests() {
    let module = support::rust_module("breachline_rust");
    let assets = support::root().join("samples/breachline_assets");
    let mut setup = setup(&module, &assets);
    setup.input_map = Some(assets.join("input.ron"));
    let layers = ackee_project::Project::load(&support::root().join("samples/breachline_rust"))
        .unwrap()
        .manifest
        .physics
        .layers;
    setup.physics_layers =
        ackee_engine::physics::CollisionLayers::new(&layers.names, &layers.ignore).unwrap();
    let tests = list_tests(&setup).unwrap();
    let names: Vec<&str> = tests.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "clears_the_ring",
            "rebinds_on_the_context",
            "starts_at_the_menu"
        ]
    );
    let scratch = support::scratch("module_tests", "breachline");
    for test in &tests {
        let result = run_test(&setup, test, &scratch.join(&test.name)).unwrap();
        assert!(result.passed(), "{}", result.summary());
        if test.name == "clears_the_ring" {
            // What the run unlocked is in its report, as a replay checks it.
            assert!(
                result.report.contains("\"first_kill\"") && result.report.contains("\"breach\""),
                "{}",
                result.report
            );
        }
    }
}

#[test]
fn breachline_unlocks_its_achievements_against_the_recording_backend() {
    use ackee_engine::game::{GameAssets, GamePlugin, InputReplay};
    use ackee_engine::platform::InputRecording;
    use ackee_engine::platform_services::{self, RecordingServices, Services};

    let module = support::rust_module("breachline_rust");
    let assets = support::root().join("samples/breachline_assets");
    let layers = ackee_project::Project::load(&support::root().join("samples/breachline_rust"))
        .unwrap()
        .manifest
        .physics
        .layers;
    let mut app = ackee_engine::App::new();
    app.load_module(&module).unwrap();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets.clone(),
            scene: assets.join("level.ron"),
            save_dir: support::scratch("module_tests", "breachline_store").join("saves"),
        },
        input_map: Some(assets.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: ackee_engine::physics::CollisionLayers::new(&layers.names, &layers.ignore)
            .unwrap(),
        net: Default::default(),
    });
    app.world_mut().insert_resource(InputReplay(
        InputRecording::load(&assets.join("replays/clear_ring.ron")).unwrap(),
    ));
    let mut sim = app.into_simulation().unwrap();
    // A replay cannot aim, so it plays in Breachline's dev mode, as its own test does; the
    // `dev_replay` global outlives New Game's reload.
    sim.world_mut()
        .resource_mut::<ackee_engine::scene::Globals>()
        .unwrap()
        .0
        .insert("dev_replay".into(), 1.0);
    // The store knows Breachline's achievements, as Steam does once the game declares them.
    platform_services::install(
        sim.world_mut(),
        Box::new(RecordingServices::new(&[
            "first_kill",
            "breach",
            "warden",
            "escape",
        ])),
        None,
    );
    for _ in 0..1600 {
        sim.step().unwrap();
    }
    let services = sim.world().resource::<Services>().unwrap();
    let store = format!("{:?}", services.backend);
    assert!(
        store.contains(r#"unlocked: {"breach", "first_kill"}"#),
        "the store has what the run unlocked: {store}"
    );
    assert!(store.contains("presence status Cargo Bay"), "{store}");
    // The ring's two machines.
    assert!(services.stats["kills"] >= 2.0);
}

/// Phase 44f: `ACKEE_FAKE_DLC` reaches a module's test as it reaches `ackee test`'s: the probe's
/// `owns_the_faked_dlc` finds DLC 1001 owned on the null backend a test runs on, and the DLC it
/// asked about and the store page it opened are in its report. The variable is the process's, so
/// the test runs again in a child process with it set, as `ackee test` runs each test.
#[test]
fn a_test_owns_the_dlc_ackee_fake_dlc_names() {
    const NAME: &str = "a_test_owns_the_dlc_ackee_fake_dlc_names";
    if std::env::var("ACKEE_FAKE_DLC").as_deref() != Ok("1001") {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([NAME, "--exact", "--nocapture", "--test-threads", "1"])
            .env("ACKEE_FAKE_DLC", "1001")
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && out.contains("1 passed"),
            "{out}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let module = support::rust_module("probe_rust");
    let assets = assets("fake_dlc");
    let setup = setup(&module, &assets);
    let tests = list_tests(&setup).unwrap();
    let test = tests
        .iter()
        .find(|t| t.name == "owns_the_faked_dlc")
        .unwrap();
    let result = run_test(&setup, test, &assets.join("saves")).unwrap();
    assert!(result.passed(), "{}", result.summary());
    assert!(
        result.report.contains("\"1001\": true") && result.report.contains("\"1002\": false"),
        "{}",
        result.report
    );
    assert!(
        result.report.contains("\"store\": [\"1002\"]"),
        "{}",
        result.report
    );
}
