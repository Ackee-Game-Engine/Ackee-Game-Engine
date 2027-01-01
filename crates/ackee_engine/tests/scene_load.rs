//! `load_scene` (ABI 1.16) in a stepped headless run: another scene file in the running one's
//! place, the globals it does not name carried over, the file becoming what a reload puts
//! back, and the scene watcher of a hot-reloading run not taking the loaded file for an edit
//! of the startup one.
//!
//! No module: the requests a module's `load_scene` and `reload_scene` make are written into
//! [`EngineRequests`] directly, which is all the host's calls do.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use ackee_engine::game::{GameAssets, GamePlugin, GameReport};
use ackee_engine::scene::EngineRequests;
use ackee_engine::{App, Simulation};

const ONE: &str = r#"(
    globals: { "level": 0.0 },
    entities: [
        (name: Some("Camera"), camera: Some(())),
        (name: Some("GateOne")),
    ],
)"#;

const TWO: &str = r#"(
    globals: { "level": 1.0 },
    entities: [
        (name: Some("Camera"), camera: Some(())),
        (name: Some("GateTwo")),
    ],
)"#;

/// Two levels in a fresh directory. The second is older on disk than the first, as a level
/// written before the one the game starts on is: the watcher compares times, and any time
/// that is not the startup scene's own is one it could take for an edit.
fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/scene_load")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::create_dir_all(dir.join("levels")).unwrap();
    std::fs::write(dir.join("level.ron"), ONE).unwrap();
    std::fs::write(dir.join("levels/two.ron"), TWO).unwrap();
    let file = std::fs::File::options()
        .write(true)
        .open(dir.join("levels/two.ron"))
        .unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    dir
}

fn run(name: &str, hot_reload: bool) -> Simulation {
    let dir = assets(name);
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.into_simulation().expect("the scene starts")
}

fn requests(sim: &mut Simulation) -> &mut EngineRequests {
    sim.world_mut()
        .resource_mut::<EngineRequests>()
        .expect("the game plugin keeps the requests")
}

fn set_global(sim: &mut Simulation, name: &str, value: f64) {
    sim.world_mut()
        .resource_mut::<ackee_engine::scene::Globals>()
        .expect("the scene has globals")
        .0
        .insert(name.to_owned(), value);
}

fn steps(sim: &mut Simulation, frames: u32) {
    for _ in 0..frames {
        sim.step().unwrap();
    }
}

fn has(report: &GameReport, name: &str) -> bool {
    report.positions.contains_key(name)
}

#[test]
fn a_loaded_scene_replaces_the_running_one_and_carries_what_it_does_not_name() {
    let mut sim = run("replaces", false);
    steps(&mut sim, 2);
    set_global(&mut sim, "carried", 7.0);
    requests(&mut sim).load_scene = Some("levels/two.ron".to_owned());
    steps(&mut sim, 1);

    let report = GameReport::capture(sim.world());
    assert!(has(&report, "GateTwo"), "{:?}", report.positions);
    assert!(!has(&report, "GateOne"), "the first level went");
    assert_eq!(report.globals.get("level").copied(), Some(1.0));
    assert_eq!(
        report.globals.get("carried").copied(),
        Some(7.0),
        "a global the new scene does not name is carried over: {:?}",
        report.globals
    );
    let assets = sim.world().resource::<GameAssets>().expect("kept");
    assert!(assets.scene.ends_with("levels/two.ron"), "{assets:?}");

    // A reload now puts back the level being played, not the one the game started on.
    set_global(&mut sim, "level", 5.0);
    requests(&mut sim).reload = true;
    steps(&mut sim, 1);
    let report = GameReport::capture(sim.world());
    assert!(has(&report, "GateTwo"), "{:?}", report.positions);
    assert_eq!(report.globals.get("level").copied(), Some(1.0));
}

#[test]
fn a_missing_scene_file_leaves_the_scene_as_it_was() {
    let mut sim = run("missing", false);
    steps(&mut sim, 2);
    requests(&mut sim).load_scene = Some("levels/nowhere.ron".to_owned());
    steps(&mut sim, 1);
    let report = GameReport::capture(sim.world());
    assert!(has(&report, "GateOne"), "{:?}", report.positions);
    let assets = sim.world().resource::<GameAssets>().expect("kept");
    assert!(assets.scene.ends_with("level.ron"), "{assets:?}");
}

/// With hot reload on, as `ackee run` plays, the watcher checks the scene file twice a second.
/// It knew the startup scene by its modified time and took the loaded file's other time for
/// an edit, reloading it cold and without the globals the game had carried across.
#[test]
fn the_scene_watcher_does_not_take_a_loaded_scene_for_an_edited_one() {
    let mut sim = run("watched", true);
    // Past the watcher's first check, so that it has a baseline to compare with.
    steps(&mut sim, 40);
    set_global(&mut sim, "carried", 3.0);
    requests(&mut sim).load_scene = Some("levels/two.ron".to_owned());
    steps(&mut sim, 1);
    // Something that only the running level knows, which a cold reload would lose.
    sim.world_mut()
        .resource_mut::<ackee_engine::scene::Globals>()
        .expect("the scene has globals")
        .0
        .insert("level".to_owned(), 9.0);
    // Two seconds: four more checks.
    steps(&mut sim, 120);

    let report = GameReport::capture(sim.world());
    assert!(has(&report, "GateTwo"), "{:?}", report.positions);
    assert_eq!(
        report.globals.get("level").copied(),
        Some(9.0),
        "the loaded level was not reloaded under the game: {:?}",
        report.globals
    );
    assert_eq!(report.globals.get("carried").copied(), Some(3.0));
}

/// Phase 39a: a save slot carries the project's save version, a damaged slot loads the save
/// before it, and the version is peeked without loading.
#[test]
fn a_damaged_save_slot_loads_its_backup_and_its_version_is_peeked() {
    // The log the editor's Problems panel lists errors from, installed before the app installs
    // its own. Another test in this process may have installed one first, in which case there
    // is nothing here to read.
    let log = ackee_engine::core::log::init_with_capture(1000);
    let mut sim = run("save_slots", false);
    sim.world_mut()
        .insert_resource(ackee_engine::game::SaveSettings {
            version: 4,
            world_edits: false,
        });
    steps(&mut sim, 2);
    for score in [1.0, 2.0] {
        set_global(&mut sim, "score", score);
        requests(&mut sim).save = Some("slot1".to_owned());
        steps(&mut sim, 1);
    }
    let path = sim
        .world()
        .resource::<GameAssets>()
        .expect("kept")
        .save_path("slot1");
    let peek = |sim: &Simulation, name: &str| {
        let peek = sim
            .world()
            .resource::<ackee_engine::scene::SavePeek>()
            .expect("the game plugin peeks saves");
        (peek.0)("slot1", name)
    };
    assert_eq!(peek(&sim, "score"), Some(2.0));
    assert_eq!(peek(&sim, "@version"), Some(4.0));

    // A flipped byte in the slot: loading takes the backup, the save before.
    let mut bytes = std::fs::read(&path).unwrap();
    let at = bytes.len() / 2;
    bytes[at] ^= 0x20;
    std::fs::write(&path, &bytes).unwrap();
    set_global(&mut sim, "score", 9.0);
    requests(&mut sim).load = Some("slot1".to_owned());
    steps(&mut sim, 1);
    let report = GameReport::capture(sim.world());
    assert_eq!(
        report.globals.get("score").copied(),
        Some(1.0),
        "{:?}",
        report.globals
    );
    // The Problems output says the slot was damaged, which slot, and why.
    match log {
        Some(log) => {
            let lines = log.lines();
            let problem = lines
                .iter()
                .find(|line| line.contains("ERROR") && line.contains("loaded its backup"))
                .unwrap_or_else(|| panic!("no error was logged: {lines:#?}"));
            assert!(problem.contains("slot1"), "{problem}");
            assert!(
                problem.contains("the save is damaged: its checksum is"),
                "the reason is given: {problem}"
            );
        }
        None => eprintln!("skipping the log check: a logger was already installed"),
    }
}
