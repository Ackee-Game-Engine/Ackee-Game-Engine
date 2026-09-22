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
const MISSIONS: (f32, f32) = (640.0, 481.0);
const OPTIONS: (f32, f32) = (640.0, 537.0);
/// The second and third rows of the mission list.
const MISSION_TWO: (f32, f32) = (640.0, 170.0);
const MISSION_THREE: (f32, f32) = (640.0, 216.0);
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
    // and begins the run. A mission opens on its briefing, so Enter deploys before W walks.
    let played = InputRecording {
        // In frame order: the briefing's Deploy, and then the walk.
        events: [hold(KeyCode::Enter, 40, 42), hold(KeyCode::KeyW, 60, 150)].concat(),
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

/// The campaign is more than one scene, and going to another one is `load_scene` (ABI 1.15).
/// Mission two is started from the mission list, which needs it unlocked: `campaign_unlocked`
/// is a player setting, so the scratch directory is written with one before the run.
#[test]
fn starting_a_mission_from_the_list_loads_that_level() {
    let dir = support::scratch("breachline", "missions");
    std::fs::write(
        dir.join("player_settings.ron"),
        "{\"campaign_unlocked\": 1.0}",
    )
    .expect("the scratch settings can be written");

    let pick = InputRecording {
        mouse: [
            click(20, MISSIONS.0, MISSIONS.1),
            click(50, MISSION_TWO.0, MISSION_TWO.1),
        ]
        .concat(),
        ..Default::default()
    };
    let report = simulate(pick, 140, &dir);
    assert_eq!(
        report.globals.get("level").copied(),
        Some(1.0),
        "the second mission's scene is the one that is loaded: {:?}",
        report.globals
    );
    assert_eq!(
        report.globals.get("boot").copied(),
        Some(0.0),
        "and the run it was loaded for has taken `boot`: {:?}",
        report.globals
    );
}

/// The same, with the scene watcher on, which is how `ackee run` plays. A `load_scene` puts a
/// different file behind the watcher's baseline, and the watcher took that for an edit: half a
/// second into the new mission it reloaded the scene cold, without `boot`, and the player was
/// back at the main menu. Enter at the briefing and a walk forward then happen in the mission
/// that was loaded, or, on the main menu, start mission one instead.
#[test]
fn a_loaded_mission_is_not_taken_for_an_edited_scene() {
    let dir = support::scratch("breachline", "watched");
    std::fs::write(
        dir.join("player_settings.ron"),
        "{\"campaign_unlocked\": 1.0}",
    )
    .expect("the scratch settings can be written");
    let play = InputRecording {
        mouse: [
            click(20, MISSIONS.0, MISSIONS.1),
            click(50, MISSION_TWO.0, MISSION_TWO.1),
        ]
        .concat(),
        events: [
            hold(KeyCode::Enter, 130, 132),
            hold(KeyCode::KeyW, 150, 230),
        ]
        .concat(),
        ..Default::default()
    };
    let module = support::rust_module("breachline_rust");
    let report = support::simulate_watching(&module, &assets(), play, 240, &dir);
    assert_eq!(
        report.globals.get("level").copied(),
        Some(1.0),
        "the second mission is still the one being played: {:?}",
        report.globals
    );
    let player = report
        .positions
        .get("Player")
        .copied()
        .expect("the player is in the report");
    assert!(
        player.z < -5.0,
        "and the walk forward happened in it, from its start at z = -4: {player:?}"
    );
}

/// Cinder Plain has a sky (ABI 1.15's weather): the report carries the weather's hash, the
/// game reads the clock and the wind out of it every tick, and the mission's own bed is
/// started for the mixer. The tests of what the storm does as the dishes come down are the
/// game's own (`weather.rs`); this is that the engine, the scene and the game agree.
#[test]
fn a_planet_mission_has_weather_and_the_game_reads_it() {
    let dir = support::scratch("breachline", "weather");
    std::fs::write(
        dir.join("player_settings.ron"),
        "{\"campaign_unlocked\": 2.0}",
    )
    .expect("the scratch settings can be written");
    let pick = InputRecording {
        mouse: [
            click(20, MISSIONS.0, MISSIONS.1),
            click(50, MISSION_THREE.0, MISSION_THREE.1),
        ]
        .concat(),
        events: hold(KeyCode::Enter, 130, 132).to_vec(),
        ..Default::default()
    };
    let report = simulate(pick, 260, &dir);
    assert_eq!(
        report.globals.get("level").copied(),
        Some(2.0),
        "{:?}",
        report.globals
    );
    assert!(
        report.weather.is_some(),
        "the scene has a weather section, so the report hashes it"
    );
    assert!(report.surface.is_some(), "and a surface grid to go with it");
    let wind = report.globals.get("wind").copied().unwrap_or(0.0);
    assert!(
        wind > 0.0,
        "the game read the wind out of the weather: {:?}",
        report.globals
    );
    assert!(
        report.globals.get("hour").copied().unwrap_or(0.0) > 15.0,
        "and the clock: {:?}",
        report.globals
    );
    assert!(
        report
            .sounds
            .iter()
            .any(|line| line.contains("dust_bed.wav")),
        "the mission's bed was started: {:?}",
        report.sounds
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
    assert_eq!(stored("opt_bind_6_0"), 101.0, "fire is still mouse 1");
    assert!(
        !dir.join("settings.ron").exists(),
        "and no save slot was spent on them"
    );

    // A second run of the same clicks starts from what the first one stored.
    simulate(apply_one_step(), 100, &dir);
    assert_eq!(stored("opt_render_target"), 2.0, "one more step, from one");
}
