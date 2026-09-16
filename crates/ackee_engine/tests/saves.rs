//! Saves go through a [`SaveStore`], so a platform without a save directory can still save.
//!
//! The web player has no file system to write to and keeps saves in IndexedDB. That store is
//! only reachable from a browser, but the seam it plugs into is not: a game with a `Saves`
//! resource writes to whatever store it holds, and nothing else in the save path touches a
//! path. This runs the demo's own quicksave keys (F5, F9) against an in-memory store.

mod support;

use std::sync::Arc;

use ackee_engine::game::{GameAssets, GamePlugin, GameReport, InputReplay, Saves};
use ackee_engine::platform::{InputRecording, KeyCode, KeyEvent};
use ackee_engine::prelude::*;
use ackee_engine::vfs::{MemorySaveStore, SaveStore};

fn quicksave_then_load() -> InputRecording {
    let key = |frame, key, down| KeyEvent { frame, key, down };
    InputRecording {
        events: vec![
            key(20, KeyCode::F5, true),
            key(21, KeyCode::F5, false),
            key(25, KeyCode::KeyW, true),
            key(160, KeyCode::KeyW, false),
            key(200, KeyCode::F9, true),
            key(201, KeyCode::F9, false),
        ],
    }
}

#[test]
fn a_game_with_a_save_store_never_touches_the_save_directory() {
    let assets = support::root().join("samples/demo_assets");
    let save_dir = support::scratch("saves", "store").join("unused");
    let store = Arc::new(MemorySaveStore::new());

    let mut app = App::new();
    app.load_module(support::rust_module("demo_rust"))
        .unwrap_or_else(|e| panic!("{e}"));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets.clone(),
            scene: assets.join("level.ron"),
            save_dir: save_dir.clone(),
        },
        input_map: Some(assets.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.world_mut()
        .insert_resource(Saves(store.clone() as Arc<dyn SaveStore>));
    app.world_mut()
        .insert_resource(InputReplay(quicksave_then_load()));

    // Frames 0-189: the player quicksaves at 20 and collects two pickups.
    let world = app.run_simulation(190).unwrap();
    let before = GameReport::capture(&world);
    assert_eq!(before.globals["score"], 2.0);
    assert_eq!(store.slots().unwrap(), ["quicksave"]);
    assert!(
        !save_dir.exists(),
        "the save directory was written to anyway: {}",
        save_dir.display()
    );

    let saved = String::from_utf8(store.read("quicksave").unwrap()).unwrap();
    assert!(saved.contains("Player"), "the save holds the scene");

    // The same run, long enough to reach the load at frame 200: the save comes back.
    let mut app = App::new();
    app.load_module(support::rust_module("demo_rust"))
        .unwrap_or_else(|e| panic!("{e}"));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets.clone(),
            scene: assets.join("level.ron"),
            save_dir,
        },
        input_map: Some(assets.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.world_mut()
        .insert_resource(Saves(store as Arc<dyn SaveStore>));
    app.world_mut()
        .insert_resource(InputReplay(quicksave_then_load()));
    let after = GameReport::capture(&app.run_simulation(240).unwrap());
    assert_eq!(after.globals["score"], 0.0, "{after:?}");
    assert!(
        after.positions["Player"].z > 7.0,
        "the player is back at the start"
    );
}
