//! Tests written in gameplay modules (Phase 44d): what `ackee test` runs.
//!
//! A module lists its tests (ABI 1.30, `AckeeModuleExt::tests`; `#[ackee::test]` in Rust,
//! `ACKEE_TEST` in C++): each names a component, a scene, an optional input recording and a
//! number of frames. [`run_test`] loads the scene headless, as `--simulate` does, with the
//! recording replayed, spawns an entity with the test's component, and steps it until the
//! component calls `test_fail` or `test_pass`, or the frames run out. The first failure is the
//! test's, with the frame it came in; running out of frames without one is a pass.
//!
//! Each test has a save directory of its own, so tests that run side by side in separate
//! processes never read each other's save slots, and the platform services are the null
//! backend, whose record of achievements and stats the test can still read.

use std::path::{Path, PathBuf};

use ackee_platform::InputRecording;
use ackee_script_host::{ModuleTest, ScriptHost, TestState};

use crate::App;
use crate::game::{GameAssets, GamePlugin, GameReport, InputReplay};

/// What every test of a project runs with.
#[derive(Debug, Clone, Default)]
pub struct TestSetup {
    /// Module libraries, loaded in order.
    pub modules: Vec<PathBuf>,
    /// Graph modules: names and directories.
    pub graphs: Vec<(String, PathBuf)>,
    /// The asset directory test scenes and recordings are relative to.
    pub asset_root: PathBuf,
    pub input_map: Option<PathBuf>,
    pub physics_layers: crate::physics::CollisionLayers,
}

/// How a test went.
#[derive(Debug, Clone, PartialEq)]
pub struct TestResult {
    pub name: String,
    /// Frames it ran.
    pub frames: u64,
    /// Its first failure: the frame and the message.
    pub failure: Option<(u64, String)>,
    /// The game report at its end, as a replay compares it.
    pub report: String,
}

impl TestResult {
    pub fn passed(&self) -> bool {
        self.failure.is_none()
    }

    /// One line: `ok name (N frames)` or `FAILED name at frame N: message`.
    pub fn summary(&self) -> String {
        match &self.failure {
            None => format!("ok {} ({} frames)", self.name, self.frames),
            Some((frame, message)) => {
                format!("FAILED {} at frame {frame}: {message}", self.name)
            }
        }
    }
}

/// An app with the setup's modules loaded.
fn app_with_modules(setup: &TestSetup) -> Result<App, String> {
    let mut app = App::new();
    for module in &setup.modules {
        app.load_module(module).map_err(|e| e.to_string())?;
    }
    for (name, dir) in &setup.graphs {
        app.load_graph_module(name, dir)
            .map_err(|e| e.to_string())?;
    }
    Ok(app)
}

/// Every test the setup's modules have, in module order and then by name.
pub fn list_tests(setup: &TestSetup) -> Result<Vec<ModuleTest>, String> {
    let app = app_with_modules(setup)?;
    Ok(app
        .world()
        .resource::<ScriptHost>()
        .map(|host| {
            host.modules()
                .flat_map(|(_, info)| info.tests.iter().cloned())
                .collect()
        })
        .unwrap_or_default())
}

/// Runs one test, saving in `save_dir` (which it empties first).
pub fn run_test(
    setup: &TestSetup,
    test: &ModuleTest,
    save_dir: &Path,
) -> Result<TestResult, String> {
    let _ = std::fs::remove_dir_all(save_dir);
    std::fs::create_dir_all(save_dir)
        .map_err(|e| format!("cannot create `{}`: {e}", save_dir.display()))?;
    let scene = setup.asset_root.join(&test.scene);
    if !scene.is_file() {
        return Err(format!(
            "test `{}`: no scene `{}`",
            test.name,
            scene.display()
        ));
    }
    let mut app = app_with_modules(setup)?;
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: setup.asset_root.clone(),
            scene,
            save_dir: save_dir.to_owned(),
        },
        input_map: setup.input_map.clone(),
        audio_output: false,
        hot_reload: false,
        physics_layers: setup.physics_layers.clone(),
        net: Default::default(),
    });
    if let Some(replay) = &test.replay {
        let path = setup.asset_root.join(replay);
        let recording = InputRecording::load(&path)
            .map_err(|e| format!("test `{}`: recording `{}`: {e}", test.name, path.display()))?;
        app.world_mut().insert_resource(InputReplay(recording));
    }
    let mut sim = app.into_simulation().map_err(|e| e.to_string())?;
    crate::platform_services::install(
        sim.world_mut(),
        Box::new(crate::platform_services::NullServices {
            reason: Some("a test".into()),
        }),
        None,
    );
    sim.world_mut().insert_resource(TestState {
        name: test.name.clone(),
        ..TestState::default()
    });
    let world = sim.world_mut();
    let entity = world.spawn_bundle((crate::scene::Transform::default(),));
    let added = world.resource_scope::<ScriptHost, _>(|world, host| {
        host.add_script(world, entity, &test.component)
    });
    added.map_err(|e| format!("test `{}`: {e}", test.name))?;
    let mut frames = 0;
    while frames < u64::from(test.frames) {
        sim.step().map_err(|e| e.to_string())?;
        frames += 1;
        let state = sim.world().resource::<TestState>().expect("inserted above");
        if state.failure.is_some() || state.passed {
            break;
        }
    }
    let state = sim.world().resource::<TestState>().expect("inserted above");
    Ok(TestResult {
        name: test.name.clone(),
        frames,
        failure: state.failure.clone(),
        report: GameReport::capture(sim.world()).to_json(),
    })
}
