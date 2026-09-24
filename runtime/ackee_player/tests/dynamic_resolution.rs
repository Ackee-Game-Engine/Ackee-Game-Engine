//! Phase 22h: dynamic resolution in the player. Only a window outside a replay lets the GPU's
//! timer choose the render scale: a headless screenshot with it asked for is the screenshot
//! without it, and a windowed replay holds the fixed scale and writes the report it writes
//! without it.
//!
//! The demo runs as graphs (`samples/demo_graph`), which needs no module built. The windowed
//! tests open a real window for a few seconds, so they are ignored by default: run them with
//! `cargo test -p ackee_player --test dynamic_resolution -- --ignored` on a machine with a
//! display. All skip (pass with a message) where the player cannot make a renderer, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("ackee_player_dynamic_resolution");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// The demo as graphs, for `frames` frames, replaying its recorded input at a fixed step where
/// `replay` says so.
fn demo(frames: u32, replay: bool) -> Command {
    let repo = repo();
    let samples = repo.join("samples");
    let mut command = Command::new(env!("CARGO_BIN_EXE_ackee_player"));
    command
        .arg("--graph")
        .arg(format!(
            "demo_graph={}",
            samples.join("demo_graph/graphs").display()
        ))
        .arg("--scene")
        .arg(samples.join("demo_assets/level.ron"))
        .arg("--input")
        .arg(samples.join("demo_assets/input.ron"))
        .args(["--frames", &frames.to_string(), "--no-hot-reload", "--mute"])
        .current_dir(&repo);
    if replay {
        command
            .arg("--replay")
            .arg(samples.join("demo_assets/replays/collect.ron"));
    }
    command
}

/// Runs the player; `None` (with a message) where it could not make a renderer.
fn run(mut command: Command) -> Option<String> {
    let output = command.output().expect("the player runs");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        let no_gpu = stderr.contains("adapter") || stderr.contains("surface");
        if no_gpu && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() {
            eprintln!("skipping: the player could not make a renderer:\n{stderr}");
            return None;
        }
        panic!("the player failed:\n{stdout}\n{stderr}");
    }
    Some(stdout)
}

/// A budget of a millisecond, which a frame of the demo misses on all but the fastest GPUs:
/// were the controller to run there, the scale would fall to the floor.
const IMPOSSIBLE: &str = "1,0.25,1";

/// A screenshot run with dynamic resolution asked for writes the screenshot and report it
/// writes without: a headless run never lets a timer choose its scale.
#[test]
fn a_headless_screenshot_is_unchanged_by_the_setting() {
    let mut images = Vec::new();
    let mut reports = Vec::new();
    for flags in [
        &["--no-dynamic-resolution"][..],
        &["--dynamic-resolution", IMPOSSIBLE][..],
    ] {
        let name = flags.join("_").replace(',', "-");
        let screenshot = scratch(&format!("screenshot{name}.png"));
        let report = scratch(&format!("screenshot_report{name}.json"));
        let mut command = demo(90, true);
        command
            .args(flags)
            .arg("--screenshot")
            .arg(&screenshot)
            .args(["--headless-size", "320x180"])
            .arg("--report")
            .arg(&report);
        if run(command).is_none() {
            return;
        }
        images.push(std::fs::read(&screenshot).expect("the screenshot is written"));
        reports.push(std::fs::read(&report).expect("the report is written"));
    }
    assert!(
        images[0] == images[1],
        "the screenshot changed with the setting"
    );
    assert!(
        reports[0] == reports[1],
        "the report changed with the setting"
    );
}

/// A bad budget or bound is refused before anything runs.
#[test]
fn bad_settings_are_refused() {
    for bad in ["0", "16.6,0.1,1", "16.6,0.9,0.8", "16.6,0.5", "fast"] {
        let output = demo(1, false)
            .args(["--dynamic-resolution", bad, "--simulate"])
            .output()
            .expect("the player runs");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "`{bad}` was taken");
        assert!(stderr.contains("--dynamic-resolution"), "{stderr}");
    }
}

/// A windowed replay holds the fixed scale with dynamic resolution on: the controller never
/// runs, and the report is byte for byte the report with it off.
#[test]
#[ignore = "opens a window"]
fn a_windowed_replay_holds_the_scale_and_the_game_is_unchanged() {
    let mut reports = Vec::new();
    for flags in [
        &["--no-dynamic-resolution"][..],
        &["--dynamic-resolution", IMPOSSIBLE][..],
    ] {
        let name = flags.join("_").replace(',', "-");
        let report = scratch(&format!("replay_report{name}.json"));
        let _ = std::fs::remove_file(&report);
        let mut command = demo(180, true);
        command.args(flags).arg("--report").arg(&report);
        let Some(stdout) = run(command) else {
            return;
        };
        assert!(
            !stdout.contains("dynamic resolution:"),
            "the controller ran in a replay:\n{stdout}"
        );
        reports.push(std::fs::read(&report).expect("the report is written"));
    }
    assert!(
        reports[0] == reports[1],
        "the report changed with dynamic resolution"
    );
}

/// Outside a replay, the window's scale follows the GPU's timestamps: with a budget of a
/// millisecond it falls to the floor wherever the demo's frame costs more than that, and with
/// a budget every frame meets it stays at the top. (On a GPU that draws the demo in under a
/// millisecond at the window's size, the first case can only check that the controller ran.)
#[test]
#[ignore = "opens a window"]
fn the_window_moves_its_scale_to_the_budget() {
    for setting in [IMPOSSIBLE, "1000,0.5,1"] {
        let mut command = demo(240, false);
        command.args(["--dynamic-resolution", setting, "--no-vsync"]);
        let Some(stdout) = run(command) else {
            return;
        };
        let line = stdout
            .lines()
            .find(|line| line.starts_with("dynamic resolution:"))
            .unwrap_or_else(|| panic!("no dynamic resolution line in:\n{stdout}"));
        eprintln!("{setting}: {line}");
        let number_after = |word: &str| -> f32 {
            let rest = &line[line.find(word).expect("the line names it") + word.len()..];
            rest.split(|c: char| c != '.' && !c.is_ascii_digit())
                .find(|part| !part.is_empty())
                .and_then(|part| part.parse().ok())
                .unwrap_or_else(|| panic!("no number after `{word}` in {line}"))
        };
        let (scale, measured) = (number_after("scale "), number_after("last measured "));
        if setting == IMPOSSIBLE {
            if measured > 1.0 {
                assert_eq!(scale, 0.25, "{line}");
            } else {
                eprintln!("the demo costs under a millisecond here, so the scale stays up");
                assert_eq!(scale, 1.0, "{line}");
            }
        } else {
            assert_eq!(scale, 1.0, "{line}");
        }
    }
}
