//! Phase 87e: typed saves in a real headless run.
//!
//! A campaign's progress is a typed record. One written by an older version of the game (with
//! `gold`) is read by this one (with `coins` and a `level`) through its migration; a record
//! written on the save worker is byte for byte the one written inline; and a record saved on one
//! machine goes to the store's cloud storage (the recording backend) and comes back on another
//! machine whose save directory lacks it. No GPU.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::platform_services::{self, PlatformServices, RecordingServices};
use ackee_engine::typed_saves::{
    self, RecordSchema, SaveRecord, flush_typed_saves, load_record, record_path, save_record,
    save_record_now,
};
use ackee_engine::{App, Simulation};
use serde::{Deserialize, Serialize};

/// The game before this version: gold, and nothing about levels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ProgressV1 {
    gold: i32,
    visited: Vec<String>,
}

impl SaveRecord for ProgressV1 {
    const KIND: &'static str = "progress";
    const VERSION: u32 = 1;
}

/// This version: coins, the levels visited and the furthest one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Progress {
    coins: i32,
    visited: Vec<String>,
    level: u32,
}

impl SaveRecord for Progress {
    const KIND: &'static str = "progress";
    const VERSION: u32 = 2;

    fn migrate(from: u32, value: ron::Value) -> Result<ron::Value, String> {
        let ron::Value::Map(mut map) = value else {
            return Err("not a structure".into());
        };
        match from {
            1 => {
                let key = |k: &str| ron::Value::String(k.to_owned());
                let gold = map.remove(&key("gold")).ok_or("no gold")?;
                let visited = match map.get(&key("visited")) {
                    Some(ron::Value::Seq(levels)) => levels.len() as i64,
                    _ => 0,
                };
                map.insert(key("coins"), gold);
                map.insert(key("level"), ron::Value::Number(visited.into()));
                Ok(ron::Value::Map(map))
            }
            other => Err(format!("no step from {other}")),
        }
    }
}

fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/typed_saves")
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

fn game(dir: &Path) -> Simulation {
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
    app.into_simulation().unwrap()
}

fn progress() -> Progress {
    Progress {
        coins: 120,
        visited: vec!["docks".into(), "lighthouse".into()],
        level: 2,
    }
}

#[test]
fn a_record_from_version_n_is_read_as_version_n_plus_one() {
    let dir = assets("migration");
    let mut sim = game(&dir);
    sim.step().unwrap();
    // What the older game left in the save directory.
    let old = ProgressV1 {
        gold: 75,
        visited: vec!["docks".into()],
    };
    let path = record_path(&dir.join("saves"), "campaign");
    ackee_engine::scene::save_records::write_text(&path, &typed_saves::encode(&old).unwrap())
        .unwrap();
    let (progress, written) = load_record::<Progress>(sim.world(), "campaign").unwrap();
    assert_eq!(written, 1);
    assert_eq!(
        progress,
        Progress {
            coins: 75,
            visited: vec!["docks".into()],
            level: 1
        }
    );
    // Saved again it is a version 2 record, and the old game will not misread it.
    save_record(sim.world_mut(), "campaign", &progress).unwrap();
    flush_typed_saves(sim.world_mut());
    assert_eq!(
        load_record::<Progress>(sim.world(), "campaign").unwrap().1,
        2
    );
    assert!(matches!(
        load_record::<ProgressV1>(sim.world(), "campaign"),
        Err(typed_saves::RecordError::TooNew { found: 2, known: 1 })
    ));
    // A schema written as data migrates the same way.
    let schema = RecordSchema::parse(
        r#"(kind: "progress", version: 2, fields: [
            (name: "coins", type: Int), (name: "visited", type: TextList), (name: "level", type: Int)],
            migrations: [(from: 1, steps: [Rename(from: "gold", to: "coins"), Add(field: "level", value: 1)])])"#,
    )
    .unwrap();
    std::fs::write(&path, typed_saves::encode(&old).unwrap()).unwrap();
    let (value, from) = typed_saves::load_schema_record(sim.world(), &schema, "campaign").unwrap();
    assert_eq!(from, 1);
    assert_eq!(value.into_rust::<Progress>().unwrap().coins, 75);
}

#[test]
fn a_record_written_on_the_worker_equals_one_written_inline() {
    let dir = assets("worker");
    let mut sim = game(&dir);
    sim.step().unwrap();
    let inline = save_record_now(sim.world_mut(), "inline", &progress()).unwrap();
    let ticket = save_record(sim.world_mut(), "worker", &progress()).unwrap();
    // The frame goes on while the worker writes.
    sim.step().unwrap();
    let done = flush_typed_saves(sim.world_mut());
    let finished = &sim
        .world()
        .resource::<typed_saves::SaveWorker>()
        .unwrap()
        .finished;
    assert!(
        finished
            .iter()
            .any(|d| d.ticket == ticket && d.result.is_ok()),
        "{finished:?} {done:?}"
    );
    let worker = record_path(&dir.join("saves"), "worker");
    assert_eq!(
        std::fs::read(&inline).unwrap(),
        std::fs::read(&worker).unwrap(),
        "the same bytes"
    );
    // Written again, the first becomes the backup.
    let mut more = progress();
    more.coins = 300;
    save_record(sim.world_mut(), "worker", &more).unwrap();
    flush_typed_saves(sim.world_mut());
    assert_eq!(
        load_record::<Progress>(sim.world(), "worker").unwrap().0,
        more
    );
    assert!(ackee_engine::scene::save_slot::backup_path(&worker).exists());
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

#[test]
fn a_record_goes_to_the_cloud_and_comes_back_on_another_machine() {
    let store = Shared::default();
    let here = assets("cloud_here");
    let mut sim = game(&here);
    platform_services::install(
        sim.world_mut(),
        Box::new(store.clone()),
        Some(&here.join("saves")),
    );
    sim.step().unwrap();
    save_record(sim.world_mut(), "campaign", &progress()).unwrap();
    // The worker's write is collected and uploaded once a frame.
    for _ in 0..200 {
        sim.step().unwrap();
        if !store.0.lock().unwrap().cloud.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let name = "saves/campaign.record.ron".to_owned();
    let uploaded = store.0.lock().unwrap().cloud.get(&name).cloned();
    let local = std::fs::read(record_path(&here.join("saves"), "campaign")).unwrap();
    assert_eq!(
        uploaded.as_deref(),
        Some(local.as_slice()),
        "the same bytes"
    );

    // Another machine, its save directory empty: the services fetch the record.
    let there = assets("cloud_there");
    let mut other = game(&there);
    platform_services::install(
        other.world_mut(),
        Box::new(store.clone()),
        Some(&there.join("saves")),
    );
    other.step().unwrap();
    assert_eq!(
        load_record::<Progress>(other.world(), "campaign").unwrap(),
        (progress(), 2)
    );
}

/// ABI 1.51's `record_save` / `record_load` through the script bridge: a schema's record saved
/// on the worker is waited for and read back typed, in the schema's order; an older record
/// migrates; a record the schema refuses, a missing schema and a missing slot are refused.
#[test]
fn the_script_bridge_saves_and_loads_a_schemas_record() {
    use ackee_engine::game_rules_api::EngineGameRules;
    use ackee_script_host::{GameRulesApi, RecordValue};
    let dir = assets("bridge");
    std::fs::write(
        dir.join("progress.schema.ron"),
        r#"(kind: "progress", version: 2, fields: [
            (name: "coins", type: Int), (name: "visited", type: TextList),
            (name: "speed", type: Float), (name: "hard", type: Bool), (name: "hero", type: Text)],
            migrations: [(from: 1, steps: [Rename(from: "gold", to: "coins"),
                Add(field: "speed", value: 1.5), Add(field: "hard", value: false),
                Add(field: "hero", value: "Ada")])])"#,
    )
    .unwrap();
    let mut sim = game(&dir);
    sim.step().unwrap();
    let api = EngineGameRules;
    let world = sim.world_mut();
    let fields = vec![
        ("hero".to_owned(), RecordValue::Text("Bo".into())),
        ("hard".to_owned(), RecordValue::Bool(true)),
        ("coins".to_owned(), RecordValue::Int(42)),
        ("speed".to_owned(), RecordValue::Float(2.25)),
        (
            "visited".to_owned(),
            RecordValue::TextList(vec!["docks".into(), "mill".into()]),
        ),
    ];
    assert!(api.save_record(world, "progress.schema.ron", "slot1", &fields));
    let loaded = api
        .load_record(world, "progress.schema.ron", "slot1")
        .expect("waited for and read back");
    assert_eq!(loaded.written_at, 2);
    let names: Vec<&str> = loaded.fields.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["coins", "visited", "speed", "hard", "hero"]);
    assert_eq!(loaded.fields[0].1, RecordValue::Int(42));
    assert_eq!(loaded.fields[2].1, RecordValue::Float(2.25));
    assert_eq!(
        loaded.fields[1].1,
        RecordValue::TextList(vec!["docks".into(), "mill".into()])
    );
    // A version 1 record migrates.
    let path = record_path(&dir.join("saves"), "old");
    let old = ron::from_str::<ron::Value>(r#"{"gold": 9, "visited": []}"#).unwrap();
    std::fs::write(
        &path,
        ackee_engine::scene::save_records::encode_value("progress", 1, &old).unwrap(),
    )
    .unwrap();
    let migrated = api
        .load_record(world, "progress.schema.ron", "old")
        .unwrap();
    assert_eq!(migrated.written_at, 1);
    assert_eq!(migrated.fields[0].1, RecordValue::Int(9));
    assert_eq!(migrated.fields[4].1, RecordValue::Text("Ada".into()));
    // Refused: a float where an int goes, a missing field, no schema, no record.
    let mut wrong = fields.clone();
    wrong[2].1 = RecordValue::Float(1.0);
    assert!(!api.save_record(world, "progress.schema.ron", "slot2", &wrong));
    assert!(!api.save_record(world, "progress.schema.ron", "slot2", &fields[1..]));
    assert!(!api.save_record(world, "missing.schema.ron", "slot2", &fields));
    assert!(
        api.load_record(world, "progress.schema.ron", "slot2")
            .is_none()
    );
    assert!(
        api.load_record(world, "missing.schema.ron", "slot1")
            .is_none()
    );
}
