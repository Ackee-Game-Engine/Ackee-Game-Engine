//! Breachline's menus, driven by a recorded mouse: what ABI 1.13 and mouse recordings are for.
//!
//! Builds `samples/breachline_rust` and simulates it without a GPU. The cursor positions are in
//! UI units (720 tall, and 1280 wide where nothing says otherwise), which is what the menus
//! are laid out in.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::game::GameReport;
use ackee_engine::platform::{
    InputRecording, KeyCode, KeyEvent, MouseButton, MouseEvent, MouseInput,
};

fn assets() -> PathBuf {
    support::root().join("samples/breachline_assets")
}

fn simulate(recording: InputRecording, frames: u64, save_dir: &Path) -> GameReport {
    let module = support::rust_module("breachline_rust");
    support::simulate(&module, &assets(), recording, frames, save_dir)
}

/// The cursor goes somewhere, and two frames later the left button goes down and up.
fn click(frame: u64, x: f32, y: f32) -> [MouseEvent; 3] {
    let button = |frame, down| MouseEvent {
        frame,
        input: MouseInput::Button {
            button: MouseButton::Left,
            down,
        },
    };
    [
        MouseEvent {
            frame,
            input: MouseInput::Move { x, y },
        },
        button(frame + 2, true),
        button(frame + 4, false),
    ]
}

fn hold(key: KeyCode, from: u64, to: u64) -> [KeyEvent; 2] {
    [
        KeyEvent {
            frame: from,
            key,
            down: true,
        },
        KeyEvent {
            frame: to,
            key,
            down: false,
        },
    ]
}

// Where the menus put things (menus.rs), in UI units.
const NEW_GAME: (f32, f32) = (640.0, 369.0);
const OPTIONS: (f32, f32) = (640.0, 481.0);
const GRAPHICS_TAB: (f32, f32) = (640.0, 103.0);
const RENDER_RESOLUTION_NEXT: (f32, f32) = (944.0, 226.0);
const APPLY: (f32, f32) = (640.0, 683.0);

#[test]
fn a_recorded_click_on_new_game_reloads_the_scene_and_starts_the_run() {
    let dir = support::scratch("breachline", "new_game");

    // W held from the main menu walks nowhere: nobody is playing yet.
    let idle = InputRecording {
        events: hold(KeyCode::KeyW, 60, 150).to_vec(),
        ..Default::default()
    };
    let at_menu = simulate(idle, 160, &dir);
    let start = at_menu.positions["Player"];

    // The same, after a click on New Game. The click asks for the scene to be reloaded and
    // leaves `boot` behind to say why; the component that wakes up in the fresh scene reads it
    // and begins the run, so now W walks.
    let played = InputRecording {
        events: hold(KeyCode::KeyW, 60, 150).to_vec(),
        mouse: click(20, NEW_GAME.0, NEW_GAME.1).to_vec(),
        ..Default::default()
    };
    let report = simulate(played, 160, &dir);
    let player = report.positions["Player"];
    assert!(
        player.z < start.z - 4.0,
        "walked down the docking ring after the click: {start} to {player}"
    );
    assert!(
        report.sounds.iter().any(|s| s == "sounds/click.wav"),
        "the button was clicked: {:?}",
        report.sounds
    );
    assert_eq!(
        report.globals.get("boot").copied(),
        Some(0.0),
        "the reload carried `boot` over, and the run took it: {:?}",
        report.globals
    );
    assert_eq!(
        report.globals["saved"], 0.0,
        "the scene's own globals are the file's"
    );
}

#[test]
fn applied_options_are_player_settings_and_are_there_next_time() {
    let dir = support::scratch("breachline", "settings");
    let file = dir.join("player_settings.ron");
    let _ = std::fs::remove_file(&file);

    // Options, the graphics tab, the render resolution on one, Apply.
    let apply_one_step = || InputRecording {
        mouse: [
            click(20, OPTIONS.0, OPTIONS.1),
            click(40, GRAPHICS_TAB.0, GRAPHICS_TAB.1),
            click(60, RENDER_RESOLUTION_NEXT.0, RENDER_RESOLUTION_NEXT.1),
            click(80, APPLY.0, APPLY.1),
        ]
        .concat(),
        ..Default::default()
    };
    let stored = |name: &str| -> f64 {
        let text = std::fs::read_to_string(&file).expect("the settings were written");
        let settings = ackee_engine::scene::PlayerSettings::parse(&text).expect("and they parse");
        settings.values[name]
    };

    simulate(apply_one_step(), 100, &dir);
    assert_eq!(stored("opt_render_target"), 1.0, "one step on from native");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        !text.contains("opt_bind_"),
        "the bindings are the engine's input context's now (Phase 54d), not settings"
    );
    assert!(
        !dir.join("settings.ron").exists(),
        "and no save slot was spent on them"
    );

    // A second run of the same clicks starts from what the first one stored.
    simulate(apply_one_step(), 100, &dir);
    assert_eq!(stored("opt_render_target"), 2.0, "one more step, from one");
}

// The pause menu's Save Game, the first slot in the save list, and the main menu's Continue.
const PAUSE_SAVE: (f32, f32) = (640.0, 295.0);
const SLOT_ONE: (f32, f32) = (640.0, 240.0);
const CONTINUE: (f32, f32) = (640.0, 313.0);

/// A new game, W held for `walk` frames, then Escape, Save Game and the first slot.
fn walk_and_save(walk: u64) -> InputRecording {
    let paused = 70 + walk;
    InputRecording {
        events: [
            hold(KeyCode::KeyW, 60, 60 + walk),
            hold(KeyCode::Escape, paused, paused + 2),
        ]
        .concat(),
        mouse: [
            click(20, NEW_GAME.0, NEW_GAME.1),
            click(paused + 20, PAUSE_SAVE.0, PAUSE_SAVE.1),
            click(paused + 40, SLOT_ONE.0, SLOT_ONE.1),
        ]
        .concat(),
        ..Default::default()
    }
}

/// Phase 39a's "Done when": Breachline's save slots survive a killed write. A game is saved
/// to the first slot; a later save to the same slot is killed half way through writing it, and
/// again between moving the old slot aside and putting the new one in its place. Each time the
/// next start's Continue loads the save before, with the player where it was saved.
#[test]
fn breachline_save_slots_survive_a_killed_write() {
    use ackee_engine::scene::save_slot::{Step, stop_next_write};
    for step in [Step::HalfWritten, Step::BackedUp] {
        let name = format!("killed_write_{step:?}");
        let dir = support::scratch("breachline", &name);
        let slot = dir.join("slot1.ron");

        let first = simulate(walk_and_save(30), 160, &dir);
        assert!(slot.exists(), "{step:?}: the first save was written");
        let saved = first.positions["Player"];

        // A longer walk, and the save of it killed.
        stop_next_write(Path::new(&name).join("slot1.ron"), step);
        let second = simulate(walk_and_save(90), 220, &dir);
        let lost = second.positions["Player"];
        assert!(
            (lost - saved).length() > 3.0,
            "{step:?}: the second save is of somewhere else: {saved} and {lost}"
        );
        assert!(
            dir.join("slot1.ron.tmp").exists(),
            "{step:?}: the killed save left its `.tmp`"
        );

        // The next start: Continue finds the slot and loads the save before the killed one.
        let resumed = simulate(
            InputRecording {
                mouse: click(20, CONTINUE.0, CONTINUE.1).to_vec(),
                ..Default::default()
            },
            60,
            &dir,
        );
        let player = resumed.positions["Player"];
        assert!(
            (player - saved).length() < 0.25,
            "{step:?}: back where the first save was: {saved}, not {player}"
        );
        assert_eq!(resumed.globals["saved"], 1.0, "{step:?}: a save was loaded");
    }
}

/// A replay repeats to the bit: the same recording simulated twice in one process, and once in
/// another process, gives the same report, the loose barrels and crates included. The replay's
/// New Game reloads the scene, and the physics bodies of the one it unloads used to leave
/// rapier in the order of a map whose hashing differs from one `Physics` to the next, so the
/// reloaded scene's bodies got other handles, the solver another order, and the props drifted
/// apart by tenths of a millimetre a second.
#[test]
fn a_replay_repeats_in_one_process_and_in_another() {
    const CHILD: &str = "ACKEE_BREACHLINE_REPEAT_CHILD";
    let run = |name: &str| {
        let dir = support::scratch("breachline", name);
        let recording = InputRecording::load(&assets().join("replays/clear_ring.ron")).unwrap();
        simulate(recording, 1600, &dir).to_json()
    };
    // The other process: simulate, write the report, stop.
    if let Some(out) = std::env::var_os(CHILD) {
        std::fs::write(out, run("repeat_child")).unwrap();
        return;
    }

    let first = run("repeat_first");
    let differing = |other: &str| -> Vec<String> {
        first
            .lines()
            .zip(other.lines())
            .filter(|(a, b)| a != b)
            .map(|(a, b)| format!("{} became {}", a.trim(), b.trim()))
            .collect()
    };
    assert!(first.contains("\"Crate01\""), "the props are in the report");
    let second = run("repeat_second");
    assert!(
        first == second,
        "the second run in this process differs: {:#?}",
        differing(&second)
    );

    let out = support::scratch("breachline", "repeat_report").join("report.json");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "a_replay_repeats_in_one_process_and_in_another",
            "--exact",
            "--nocapture",
        ])
        .env(CHILD, &out)
        .output()
        .expect("running this test binary again");
    assert!(
        output.status.success(),
        "the other process failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let other = std::fs::read_to_string(&out).expect("the other process wrote its report");
    assert!(
        first == other,
        "the run in another process differs: {:#?}",
        differing(&other)
    );
}
