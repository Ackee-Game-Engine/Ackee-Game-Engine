//! The frame rate limit in the player (ADR 0058): `--frame-rate-limit 60` holds the window to 60
//! rendered frames a second, twice as many presented with frame generation on, and the replay's
//! report is byte for byte the report without a limit, since a limit changes when frames happen
//! and never what they compute.
//!
//! The demo runs as graphs (`samples/demo_graph`), which needs no module built. It opens a real
//! window for a few seconds, so it is ignored by default: run it with
//! `cargo test -p ackee_player --test frame_rate_limit -- --ignored` on a machine with a display.
//! It skips (passes with a message) where the player cannot make a renderer, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("ackee_player_frame_rate_limit");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// The demo as graphs, replaying its recorded input at a fixed step, without V-Sync so only the
/// limit holds the rate.
fn demo(frames: u32) -> Command {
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
        .arg("--replay")
        .arg(samples.join("demo_assets/replays/collect.ron"))
        .args(["--frames", &frames.to_string(), "--no-hot-reload", "--mute"])
        .args(["--no-vsync", "--window-size", "640x360"])
        .current_dir(&repo);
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

/// The presented and rendered rates from `presented N frames (...): P fps presented, R fps
/// rendered after W warm-up presents`, and whether any were generated.
fn rates(stdout: &str) -> (f64, f64, bool, String) {
    let line = stdout
        .lines()
        .find(|line| line.starts_with("presented "))
        .unwrap_or_else(|| panic!("no present count in:\n{stdout}"))
        .to_owned();
    let number_before = |word: &str| -> f64 {
        let at = line
            .find(word)
            .unwrap_or_else(|| panic!("no `{word}` in {line}"));
        line[..at]
            .trim_end()
            .rsplit(' ')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("no number before `{word}` in {line}"))
    };
    let presented = number_before("fps presented");
    let rendered = number_before("fps rendered");
    let generated = !line.contains("(0 generated");
    (presented, rendered, generated, line)
}

#[test]
#[ignore = "opens a window"]
fn a_limit_holds_the_rendered_rate_and_changes_nothing_the_game_computes() {
    const FRAMES: u32 = 240;
    let mut reports = Vec::new();
    for (name, flags) in [
        ("unlimited", &[][..]),
        (
            "limit 60",
            &["--frame-rate-limit", "60", "--no-frame-generation"][..],
        ),
        (
            "limit 60, frame generation",
            &["--frame-rate-limit", "60", "--frame-generation"][..],
        ),
    ] {
        let report = scratch(&format!("report-{}.json", name.replace([' ', ','], "_")));
        let _ = std::fs::remove_file(&report);
        let mut command = demo(FRAMES);
        command.args(flags).arg("--report").arg(&report);
        let Some(stdout) = run(command) else {
            return;
        };
        let (presented, rendered, generated, line) = rates(&stdout);
        eprintln!("{name}: {line}");
        if name != "unlimited" {
            // The mean over some 200 frames, measured from when each was presented: well within a
            // frame a second of the limit (the limiter itself is far closer; see its tests).
            assert!(
                (rendered - 60.0).abs() < 1.0,
                "{name}: {rendered} fps rendered, not 60"
            );
            let shown = if generated { 120.0 } else { 60.0 };
            assert!(
                (presented - shown).abs() < 2.0,
                "{name}: {presented} fps presented, not {shown}"
            );
        }
        reports.push((name, std::fs::read(&report).expect("the report is written")));
    }
    for (name, report) in &reports[1..] {
        assert!(
            *report == reports[0].1,
            "the report changed with {name}: a limit must not change the game"
        );
    }
}
