//! Phase 82's "done when", in this repository: Ackee Blaster's HUD, rebuilt from a layout
//! (`samples/blaster_assets/ui/hud.ui.ron`) in both languages, draws exactly what the
//! hand-written HUD drew. Every frame of the parity replay's UI commands is hashed, and the hash
//! was recorded from the hand-written HUD before it was replaced, so a change of one bit in one
//! rectangle on one frame fails.
//!
//! C++ is skipped when CMake is unavailable, unless `ACKEE_REQUIRE_CPP=1`.

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use ackee_engine::game::{GameAssets, GamePlugin, InputReplay};
use ackee_engine::platform::InputRecording;
use ackee_engine::prelude::*;
use ackee_engine::scene::ui::{UiCanvas, UiCommand};

/// What one replayed run's HUD drew.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Drawn {
    /// FNV-1a over every frame's commands, as `Debug` prints them, frame by frame.
    hash: u64,
    commands: usize,
    /// Frames that showed the title, and frames that showed "GAME OVER".
    title_frames: usize,
    game_over_frames: usize,
}

fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Plays Blaster's parity replay through `module` and hashes what its UI drew each frame.
fn replay_hud(module: &std::path::Path, frames: u64) -> Drawn {
    let samples = support::root().join("samples");
    let assets = samples.join("blaster_assets");
    let recording = InputRecording::load(&assets.join("replays/play.ron")).unwrap();
    let mut app = App::new();
    app.load_module(module).unwrap_or_else(|e| panic!("{e}"));
    let dir = support::scratch("ui_layouts", &module.file_stem().unwrap().to_string_lossy());
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets.clone(),
            scene: assets.join("level.ron"),
            save_dir: dir,
        },
        input_map: Some(assets.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.world_mut().insert_resource(InputReplay(recording));
    let drawn = Rc::new(RefCell::new(Drawn {
        hash: 0xcbf2_9ce4_8422_2325,
        ..Default::default()
    }));
    let seen = drawn.clone();
    // After the scripts drew, before the frame's end clears the canvas.
    app.add_system_to(Stage::PostUpdate, move |world: &mut World| {
        let Some(canvas) = world.resource::<UiCanvas>() else {
            return;
        };
        let mut drawn = seen.borrow_mut();
        drawn.hash = fnv(drawn.hash, format!("{:?}", canvas.commands).as_bytes());
        drawn.hash = fnv(drawn.hash, b";");
        drawn.commands += canvas.commands.len();
        let shows = |wanted: &str| {
            canvas
                .commands
                .iter()
                .any(|c| matches!(c, UiCommand::Text { text, .. } if text == wanted))
        };
        drawn.title_frames += usize::from(shows("ACKEE BLASTER"));
        drawn.game_over_frames += usize::from(shows("GAME OVER"));
    });
    let _world = app.run_simulation(frames).unwrap();
    drawn.borrow().clone()
}

/// The parity replay (900 frames, `samples/parity.toml`), then nothing pressed until the ship has
/// long been destroyed: the title, the score, the lives counting down and the game over screen.
const FRAMES: u64 = 7200;

/// What the hand-written HUD drew over the replay, recorded before it was rebuilt.
const TODAY: Drawn = Drawn {
    hash: 0xbb13_d9e7_eb02_5a36,
    commands: 34_024,
    title_frames: 180,
    game_over_frames: 5_364,
};

#[test]
fn blaster_s_hud_from_a_layout_draws_what_the_hand_written_one_did() {
    let rust = replay_hud(&support::rust_module("blaster_rust"), FRAMES);
    let cpp = support::cpp_module("blaster_cpp").map(|cpp| replay_hud(&cpp, FRAMES));
    assert_eq!(rust, TODAY, "Rust: {:#x}", rust.hash);
    if let Some(cpp) = cpp {
        assert_eq!(cpp, TODAY, "C++: {:#x}", cpp.hash);
    }
}
