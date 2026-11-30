//! Shared helpers for tests that build and run the sample gameplay modules.
//!
//! C++ modules are skipped when CMake is unavailable, unless `ACKEE_REQUIRE_CPP=1`.

#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

pub mod arena;

use ackee_engine::game::{GameAssets, GamePlugin, GameReport, InputReplay};
use ackee_engine::platform::InputRecording;
use ackee_engine::prelude::*;

pub fn root() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    match path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(stripped) => PathBuf::from(stripped),
        None => path,
    }
}

/// Builds a Rust sample module (a workspace package) once per test process.
pub fn rust_module(package: &str) -> PathBuf {
    static BUILT: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
    let mut built = BUILT.get_or_init(Default::default).lock().unwrap();
    built
        .entry(package.to_owned())
        .or_insert_with(|| {
            let target = root().join("target/ackee-test-modules").join(package);
            let status = Command::new(env!("CARGO"))
                .args(["build", "-p", package, "--target-dir"])
                .arg(&target)
                .current_dir(root())
                .status()
                .unwrap();
            assert!(status.success(), "building {package} failed");
            target.join("debug").join(format!(
                "{}{package}{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            ))
        })
        .clone()
}

/// Builds a test module whose variant is chosen by the environment variable `env` (as
/// `data_rust`'s `ACKEE_DATA_VARIANT`) into `target/ackee-test-modules/<package>_<variant>`.
pub fn rust_module_variant_env(package: &str, env: &str, variant: &str) -> PathBuf {
    static BUILT: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
    let mut built = BUILT.get_or_init(Default::default).lock().unwrap();
    built
        .entry(format!("{package}/{variant}"))
        .or_insert_with(|| {
            let target = root()
                .join("target/ackee-test-modules")
                .join(format!("{package}_{variant}"));
            let status = Command::new(env!("CARGO"))
                .args(["build", "-p", package, "--target-dir"])
                .arg(&target)
                .env(env, variant)
                .current_dir(root())
                .status()
                .unwrap();
            assert!(status.success(), "building {package} ({variant}) failed");
            target.join("debug").join(format!(
                "{}{package}{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            ))
        })
        .clone()
}

/// Builds a test module that takes a variant (`ACKEE_PROBE_VARIANT`, as
/// `ackee_script_host`'s probes do) into `target/ackee-test-modules/<variant>`, the directory
/// the script host's own tests build it in, once per test process.
pub fn rust_module_variant(package: &str, variant: &str) -> PathBuf {
    static BUILT: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
    let mut built = BUILT.get_or_init(Default::default).lock().unwrap();
    built
        .entry(format!("{package}/{variant}"))
        .or_insert_with(|| {
            let target = root().join("target/ackee-test-modules").join(variant);
            let status = Command::new(env!("CARGO"))
                .args(["build", "-p", package, "--target-dir"])
                .arg(&target)
                .env("ACKEE_PROBE_VARIANT", variant)
                .current_dir(root())
                .status()
                .unwrap();
            assert!(status.success(), "building {package} ({variant}) failed");
            target.join("debug").join(format!(
                "{}{package}{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            ))
        })
        .clone()
}

/// Builds a C++ sample module from `samples/<name>` once per test process.
pub fn cpp_module(name: &str) -> Option<PathBuf> {
    cpp_module_from(&root().join("samples").join(name), name, name)
}

/// Builds the CMake project in `source` (in `target/ackee-test-modules/<build>`) once per test
/// process, and returns its module `name`.
#[allow(dead_code)]
pub fn cpp_module_from(source: &Path, build: &str, name: &str) -> Option<PathBuf> {
    static BUILT: OnceLock<Mutex<HashMap<String, Option<PathBuf>>>> = OnceLock::new();
    let mut built = BUILT.get_or_init(Default::default).lock().unwrap();
    built
        .entry(format!("{build}/{name}"))
        .or_insert_with(|| {
            let required = std::env::var_os("ACKEE_REQUIRE_CPP").is_some();
            if Command::new("cmake").arg("--version").output().is_err() {
                assert!(!required, "cmake is required for the C++ samples");
                eprintln!("skipping C++ sample {name}: cmake not found");
                return None;
            }
            let build = root().join("target/ackee-test-modules").join(build);
            // One CMake build of a directory at a time across processes (cargo-nextest runs each test as
            // a process of its own); whoever waited finds the build up to date.
            std::fs::create_dir_all(&build).unwrap();
            let lock = std::fs::File::create(build.with_extension("lock")).unwrap();
            lock.lock().unwrap();
            let ok = |cmd: &mut Command| cmd.status().is_ok_and(|s| s.success());
            let configured = ok(Command::new("cmake")
                .arg("-S")
                .arg(source)
                .arg("-B")
                .arg(&build));
            let built = configured
                && ok(Command::new("cmake").arg("--build").arg(&build).args([
                    "--config",
                    "Debug",
                    "--parallel",
                ]));
            assert!(built || !required, "building {name} failed");
            built.then(|| {
                build
                    .join("bin")
                    .join(format!("{name}{}", std::env::consts::DLL_SUFFIX))
            })
        })
        .clone()
}

/// The entity with this `Name`, which the scene must have.
pub fn named(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

/// A fresh directory under `target/ackee-test-scratch`.
pub fn scratch(group: &str, name: &str) -> PathBuf {
    let dir = root()
        .join("target/ackee-test-scratch")
        .join(group)
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs a sample scene (`level.ron` and `input.ron` in `assets`) headless (no GPU) with
/// recorded input and reports the outcome.
pub fn simulate(
    module: &Path,
    assets: &Path,
    recording: InputRecording,
    frames: u64,
    save_dir: &Path,
) -> GameReport {
    simulate_scene(
        Some(module),
        &[],
        &assets.join("level.ron"),
        Some(&assets.join("input.ron")),
        recording,
        frames,
        save_dir,
    )
}

/// Runs a scene headless with recorded input, with a module and graph modules (name and
/// directory); assets resolve relative to the scene.
pub fn simulate_scene(
    module: Option<&Path>,
    graphs: &[(String, PathBuf)],
    scene: &Path,
    input_map: Option<&Path>,
    recording: InputRecording,
    frames: u64,
    save_dir: &Path,
) -> GameReport {
    simulate_scene_with_layers(
        module,
        graphs,
        scene,
        input_map,
        Default::default(),
        recording,
        frames,
        save_dir,
    )
}

/// [`simulate_scene`] with a project's collision layers.
#[allow(clippy::too_many_arguments)]
pub fn simulate_scene_with_layers(
    module: Option<&Path>,
    graphs: &[(String, PathBuf)],
    scene: &Path,
    input_map: Option<&Path>,
    physics_layers: ackee_engine::physics::CollisionLayers,
    recording: InputRecording,
    frames: u64,
    save_dir: &Path,
) -> GameReport {
    simulate_full(
        module,
        graphs,
        scene,
        input_map,
        physics_layers,
        &Default::default(),
        &Default::default(),
        recording,
        frames,
        save_dir,
        false,
    )
}

/// [`simulate`] with the asset watchers on, as `ackee run` has them: the scene file is
/// checked for changes twice a second and reloaded cold when it has. A test of what a game
/// does across `load_scene` needs the watcher, because that is where a loaded scene can be
/// mistaken for an edited one.
#[allow(dead_code)]
pub fn simulate_watching(
    module: &Path,
    assets: &Path,
    recording: InputRecording,
    frames: u64,
    save_dir: &Path,
) -> GameReport {
    simulate_full(
        Some(module),
        &[],
        &assets.join("level.ron"),
        Some(&assets.join("input.ron")),
        Default::default(),
        &Default::default(),
        &Default::default(),
        recording,
        frames,
        save_dir,
        true,
    )
}

/// [`simulate_scene_with_layers`] with graphics settings by name in force from the first
/// frame, as a parity row's `graphics` are: gameplay's overrides, set before it runs. Without
/// a GPU there is no renderer for `render_scale` to reach, so it is left out. The project's
/// `[audio]` mix is set up as the player sets it up (Phase 40: impact sounds, occlusion,
/// ducking), so its report has the sound lines a player's run has.
#[allow(clippy::too_many_arguments)]
pub fn simulate_scene_with_graphics(
    module: Option<&Path>,
    graphs: &[(String, PathBuf)],
    scene: &Path,
    input_map: Option<&Path>,
    physics_layers: ackee_engine::physics::CollisionLayers,
    graphics: &std::collections::BTreeMap<String, f32>,
    audio: &ackee_project::AudioSection,
    recording: InputRecording,
    frames: u64,
    save_dir: &Path,
) -> GameReport {
    simulate_full(
        module,
        graphs,
        scene,
        input_map,
        physics_layers,
        graphics,
        audio,
        recording,
        frames,
        save_dir,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn simulate_full(
    module: Option<&Path>,
    graphs: &[(String, PathBuf)],
    scene: &Path,
    input_map: Option<&Path>,
    physics_layers: ackee_engine::physics::CollisionLayers,
    graphics: &std::collections::BTreeMap<String, f32>,
    audio: &ackee_project::AudioSection,
    recording: InputRecording,
    frames: u64,
    save_dir: &Path,
    hot_reload: bool,
) -> GameReport {
    let mut app = App::new();
    if !graphics.is_empty() {
        let overrides = graphics
            .iter()
            .filter(|(name, _)| name.as_str() != "render_scale")
            .map(|(name, value)| (name.clone(), *value))
            .collect();
        app.world_mut()
            .insert_resource(ackee_engine::scene::GraphicsOverrides(overrides));
    }
    if let Some(module) = module {
        app.load_module(module).unwrap_or_else(|e| panic!("{e}"));
    }
    for (name, dir) in graphs {
        app.load_graph_module(name, dir)
            .unwrap_or_else(|e| panic!("{e}"));
    }
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: scene.parent().unwrap().to_owned(),
            scene: scene.to_owned(),
            save_dir: save_dir.to_owned(),
        },
        input_map: input_map.map(Path::to_owned),
        audio_output: false,
        hot_reload,
        physics_layers,
        net: Default::default(),
    });
    // After the plugin, which made the physics and the audio, and before the first frame:
    // where the player does it.
    ackee_engine::audio::set_stream_over_kb(app.world_mut(), audio.stream_over_kb);
    ackee_engine::audio::configure_mix(app.world_mut(), audio)
        .unwrap_or_else(|error| panic!("the project's [audio]: {error}"));
    app.world_mut().insert_resource(InputReplay(recording));
    let world = app.run_simulation(frames).unwrap();
    GameReport::capture(&world)
}
