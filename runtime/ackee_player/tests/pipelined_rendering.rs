//! Phase 23, step 5: the render thread in the player. The windowed player draws each frame on a
//! render thread while it simulates the next (`[window] pipelined_rendering`, on by default);
//! nothing the game computes may change with it, and every frame is still presented, with frame
//! generation's generated frames between them where it is on.
//!
//! The demo runs as graphs (`samples/demo_graph`), which needs no module built, replaying its
//! recorded input at a fixed step. The test opens a real window for a few seconds, so it is
//! ignored by default: run it with `cargo test -p ackee_player --test pipelined_rendering --
//! --ignored` on a machine with a display. It skips (passes with a message) where the player
//! cannot make a renderer, unless `ACKEE_REQUIRE_GPU=1` is set.

use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("ackee_player_pipelined_rendering");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// The demo as graphs, replaying its recorded input at a fixed step.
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
        .arg("--no-vsync")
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

/// `presented N frames (G generated, ...)`, as the player says at the end of a windowed run.
fn presents(stdout: &str) -> (u64, u64, String) {
    let line = stdout
        .lines()
        .find(|line| line.starts_with("presented "))
        .unwrap_or_else(|| panic!("no present count in:\n{stdout}"));
    let numbers: Vec<u64> = line
        .split(|c: char| !c.is_ascii_digit())
        .filter(|word| !word.is_empty())
        .take(2)
        .map(|word| word.parse().unwrap())
        .collect();
    (numbers[0], numbers[1], line.to_owned())
}

/// A windowed replay writes the same report with the render thread as without it, presents
/// every frame, and with frame generation presents a generated frame between every two.
#[test]
#[ignore = "opens a window"]
fn a_windowed_replay_is_the_same_game_on_the_render_thread() {
    const FRAMES: u64 = 180;
    let mut reports = Vec::new();
    for (name, flags) in [
        ("synchronous", &["--no-pipelined-rendering"][..]),
        ("pipelined", &["--pipelined-rendering"][..]),
        (
            "synchronous, frame generation",
            &["--no-pipelined-rendering", "--frame-generation"][..],
        ),
        (
            "pipelined, frame generation",
            &["--pipelined-rendering", "--frame-generation"][..],
        ),
    ] {
        let report = scratch(&format!("report-{}.json", name.replace([' ', ','], "_")));
        let _ = std::fs::remove_file(&report);
        let mut command = demo(FRAMES as u32);
        command.args(flags).arg("--report").arg(&report);
        let Some(stdout) = run(command) else {
            return;
        };
        let (presented, generated, line) = presents(&stdout);
        eprintln!("{name}: {line}");
        let expected = match name.contains("frame generation") {
            true => (2 * FRAMES - 1, FRAMES - 1),
            false => (FRAMES, 0),
        };
        assert_eq!((presented, generated), expected, "{name}");
        reports.push((name, std::fs::read(&report).expect("the report is written")));
    }
    for (name, report) in &reports[1..] {
        assert!(
            *report == reports[0].1,
            "the report changed {name}: the render thread must not change the game"
        );
    }
}
