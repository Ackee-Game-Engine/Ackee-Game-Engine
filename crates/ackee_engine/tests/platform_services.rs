//! Phase 44b: platform services in a real headless run.
//!
//! A stand-in for gameplay unlocks achievements, sets a stat, submits scores and saves. On the
//! recording backend every call reaches the store, batched once a frame; on the null backend
//! none does; and the game report -- which replays compare -- is the same on both. A save is
//! written to the cloud, and a cloud save the save directory lacks is fetched into it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ackee_engine::game::{GameAssets, GamePlugin, GameReport};
use ackee_engine::platform_services::{
    self, NullServices, PlatformServices, RecordingServices, Services,
};
use ackee_engine::prelude::*;
use ackee_engine::scene::EngineRequests;
use ackee_engine::{App, Simulation};

fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/platform_services")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(name: Some("Camera"), camera: Some(()))])"#,
    )
    .unwrap();
    dir
}

/// A recording backend the test can still read once the world owns it.
#[derive(Debug, Clone, Default)]
struct Shared(Arc<Mutex<RecordingServices>>);

impl PlatformServices for Shared {
    fn backend(&self) -> &str {
        "recording"
    }
    fn unlock_achievement(&mut self, id: &str) -> bool {
        self.0.lock().unwrap().unlock_achievement(id)
    }
    fn achievement(&self, id: &str) -> Option<bool> {
        self.0.lock().unwrap().achievement(id)
    }
    fn clear_achievement(&mut self, id: &str) -> bool {
        self.0.lock().unwrap().clear_achievement(id)
    }
    fn set_stat(&mut self, name: &str, value: f64) -> bool {
        self.0.lock().unwrap().set_stat(name, value)
    }
    fn stat(&self, name: &str) -> Option<f64> {
        self.0.lock().unwrap().stat(name)
    }
    fn store_stats(&mut self) -> bool {
        self.0.lock().unwrap().store_stats()
    }
    fn submit_score(&mut self, board: &str, score: i64) -> bool {
        self.0.lock().unwrap().submit_score(board, score)
    }
    fn set_presence(&mut self, key: &str, value: &str) -> bool {
        self.0.lock().unwrap().set_presence(key, value)
    }
    fn clear_presence(&mut self) {
        self.0.lock().unwrap().clear_presence();
    }
    fn cloud_write(&mut self, name: &str, data: &[u8]) -> bool {
        self.0.lock().unwrap().cloud_write(name, data)
    }
    fn cloud_read(&self, name: &str) -> Option<Vec<u8>> {
        self.0.lock().unwrap().cloud_read(name)
    }
    fn cloud_files(&self) -> Vec<String> {
        self.0.lock().unwrap().cloud_files()
    }
}

fn run(dir: &Path, backend: Box<dyn PlatformServices>) -> Simulation {
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    // What gameplay does, on fixed frames.
    let mut frame = 0;
    app.add_system(move |world: &mut World| {
        frame += 1;
        match frame {
            5 => {
                platform_services::unlock_achievement(world, "first_blood");
                platform_services::set_stat(world, "kills", 1.0);
            }
            6 => {
                platform_services::set_stat(world, "kills", 2.0);
                platform_services::submit_score(world, "arena", 40);
                platform_services::submit_score(world, "arena", 25);
            }
            8 => {
                // Unlocking twice is once; a misspelt id is in the record the store refused.
                platform_services::unlock_achievement(world, "first_blood");
                platform_services::unlock_achievement(world, "frist_blood");
                world.resource_mut::<EngineRequests>().unwrap().save = Some("slot1".into());
            }
            _ => {}
        }
    });
    let mut sim = app.into_simulation().unwrap();
    platform_services::install(sim.world_mut(), backend, Some(&dir.join("saves")));
    sim
}

#[test]
fn the_report_is_the_same_on_every_backend_and_the_store_hears_every_call() {
    let recording = Shared(Arc::new(Mutex::new(RecordingServices::new(&[
        "first_blood",
    ]))));
    let dir = assets("recording");
    let mut sim = run(&dir, Box::new(recording.clone()));
    for _ in 0..12 {
        sim.step().unwrap();
    }
    let report = GameReport::capture(sim.world()).to_json();
    assert!(
        report.contains("\"achievements\": [\"first_blood\", \"frist_blood\"]"),
        "{report}"
    );
    assert!(report.contains("\"kills\": 2"), "{report}");
    assert!(report.contains("\"arena\": 40"), "{report}");
    let store = recording.0.lock().unwrap().clone();
    assert_eq!(store.unlocked.iter().collect::<Vec<_>>(), ["first_blood"]);
    assert_eq!(store.stats["kills"], 2.0);
    // One store a frame that changed something: frames 5, 6 and 8.
    assert_eq!(store.stores, 3, "{:?}", store.calls);
    // The save went to the cloud too.
    let saved = std::fs::read(
        sim.world()
            .resource::<GameAssets>()
            .unwrap()
            .save_path("slot1"),
    )
    .unwrap();
    let cloud_name = format!(
        "saves/{}",
        sim.world()
            .resource::<GameAssets>()
            .unwrap()
            .save_path("slot1")
            .file_name()
            .unwrap()
            .to_string_lossy()
    );
    assert_eq!(store.cloud.get(&cloud_name), Some(&saved));

    let dir = assets("null");
    let mut sim = run(&dir, Box::new(NullServices::default()));
    for _ in 0..12 {
        sim.step().unwrap();
    }
    let null_report = GameReport::capture(sim.world()).to_json();
    assert_eq!(
        null_report, report,
        "the backend does not change the report"
    );
    assert!(
        sim.world()
            .resource::<Services>()
            .unwrap()
            .backend
            .backend()
            == "null"
    );
}

#[test]
fn a_cloud_save_the_save_directory_lacks_is_fetched() {
    let dir = assets("fetch");
    std::fs::write(dir.join("saves/mine.ron"), "local").unwrap();
    let mut store = RecordingServices::new(&[]);
    store
        .cloud
        .insert("saves/other_machine.ron".into(), b"from the cloud".to_vec());
    store
        .cloud
        .insert("saves/mine.ron".into(), b"older".to_vec());
    store
        .cloud
        .insert("saves/../escape.ron".into(), b"no".to_vec());
    store
        .cloud
        .insert("settings.ron".into(), b"not a save".to_vec());
    let _sim = run(&dir, Box::new(store));
    assert_eq!(
        std::fs::read_to_string(dir.join("saves/other_machine.ron")).unwrap(),
        "from the cloud"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("saves/mine.ron")).unwrap(),
        "local"
    );
    assert!(!dir.join("escape.ron").exists() && !dir.join("saves/settings.ron").exists());
}

/// Phase 39a: a cloud save is put in place the way a save slot is written, so a fetch killed
/// half way leaves no half a slot behind: the slot is still missing, and the next start fetches
/// it whole.
#[test]
fn a_cloud_fetch_killed_half_way_is_fetched_again_whole() {
    let dir = assets("fetch_killed");
    let slot = ackee_engine::scene::format::SceneFile::default();
    let text = ackee_engine::scene::save_slot::encode(&slot, 3);
    let store = || {
        let mut store = RecordingServices::new(&[]);
        store
            .cloud
            .insert("saves/elsewhere.ron".into(), text.as_bytes().to_vec());
        store
    };
    ackee_engine::scene::save_slot::stop_next_write(
        Path::new("fetch_killed").join("saves/elsewhere.ron"),
        ackee_engine::scene::save_slot::Step::HalfWritten,
    );
    drop(run(&dir, Box::new(store())));
    assert!(
        !dir.join("saves/elsewhere.ron").exists(),
        "half a slot is not a slot"
    );
    assert!(
        dir.join("saves/elsewhere.ron.tmp").exists(),
        "only a stale `.tmp`"
    );

    drop(run(&dir, Box::new(store())));
    assert_eq!(
        std::fs::read_to_string(dir.join("saves/elsewhere.ron")).unwrap(),
        text
    );
    assert!(!dir.join("saves/elsewhere.ron.tmp").exists());
}
