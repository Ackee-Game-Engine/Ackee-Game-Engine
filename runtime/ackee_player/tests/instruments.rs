//! Phase 85 in the player: a trace written for a run, a performance run's report on a sample,
//! console variables refused by a shipping build, and a console session that replays.
//!
//! The demo runs as graphs from a `game.toml` of its own, so it needs no module built. The
//! performance run needs a GPU: without one it skips, unless `ACKEE_REQUIRE_GPU` is set.

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_engine::core::trace::Capture;
use ackee_engine::perf_run::PerfReport;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("ackee_player_instruments")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A packaged game's `game.toml` for the demo, with `debug` added to its `[debug]`.
fn game(dir: &Path, debug: &str) -> PathBuf {
    let samples = repo().join("samples");
    let path = |p: &str| samples.join(p).to_string_lossy().replace('\\', "/");
    let text = format!(
        "[game]\nname = \"instruments_test\"\nscene = \"{}\"\ninput = \"{}\"\n\n\
         [[game.graphs]]\nname = \"demo_graph\"\ndir = \"{}\"\n\n[debug]\n{debug}\n",
        path("demo_assets/level.ron"),
        path("demo_assets/input.ron"),
        path("demo_graph/graphs"),
    );
    let file = dir.join("game.toml");
    std::fs::write(&file, text).unwrap();
    file
}

fn player(dir: &Path, game: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ackee_player"));
    command
        .arg("--game")
        .arg(game)
        .arg("--mute")
        .arg("--replay")
        .arg(repo().join("samples/demo_assets/replays/collect.ron"))
        .arg("--save-dir")
        .arg(dir.join("saves"))
        .current_dir(dir);
    command
}

fn run(command: &mut Command) -> (bool, String) {
    let output = command.output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

#[test]
fn a_trace_is_written_for_a_run_and_reads_back() {
    let dir = scratch("trace");
    let game = game(&dir, "development = true");
    let trace = dir.join("run.ackt");
    let (ok, text) = run(player(&dir, &game)
        .args(["--simulate", "--frames", "120"])
        .arg("--trace")
        .arg(&trace));
    assert!(ok, "{text}");
    let capture = Capture::load(&trace).unwrap();
    assert!(
        capture.frames.len() >= 100,
        "{} frames: {text}",
        capture.frames.len()
    );
    assert!(
        capture
            .frames
            .iter()
            .flat_map(|f| &f.frame.scopes)
            .any(|s| s.name.contains("script") || s.name.contains("physics")),
        "the engine's scopes are in it"
    );
    assert!(capture.threads.iter().any(|(_, name)| name == "main"));
}

#[test]
fn a_shipping_game_refuses_development_variables() {
    let dir = scratch("shipping");
    let shipped = game(&dir, "lines = true");
    let (ok, text) = run(player(&dir, &shipped)
        .args(["--simulate", "--frames", "5"])
        .args([
            "--cvar",
            "platform.fake_dlc=1001",
            "--cvar",
            "a.max_voices=16",
        ]));
    assert!(ok, "a refused development variable is a warning: {text}");
    assert!(
        text.contains("`platform.fake_dlc` is a development variable"),
        "{text}"
    );
    assert!(
        !text.contains("a.max_voices"),
        "a shipping variable is taken: {text}"
    );

    let (ok, text) = run(player(&dir, &shipped)
        .args(["--simulate", "--frames", "5"])
        .args(["--cvar", "a.max_voices=lots"]));
    assert!(!ok, "a value that is not one is an error");
    assert!(text.contains("0..=4096"), "{text}");

    let test_build = game(&dir, "development = true");
    let (ok, text) = run(player(&dir, &test_build)
        .args(["--simulate", "--frames", "5"])
        .args(["--cvar", "platform.fake_dlc=1001"]));
    assert!(ok, "{text}");
    assert!(
        !text.contains("development variable"),
        "a test build takes it: {text}"
    );
}

/// A console session recorded in one run and replayed in another runs the same lines on the
/// same frames.
#[test]
fn a_console_session_replays_in_the_player() {
    let dir = scratch("console");
    let game = game(&dir, "development = true");
    let lines = dir.join("lines.txt");
    std::fs::write(
        &lines,
        "2\tstat fps\n10\ta.max_voices 24\n30\tnet.lag_ms 9000\n40\thelp r.ray_tracing\n",
    )
    .unwrap();
    let recorded = dir.join("recorded.txt");
    let (ok, text) = run(player(&dir, &game)
        .args(["--simulate", "--frames", "60"])
        .arg("--console-replay")
        .arg(&lines)
        .arg("--console-record")
        .arg(&recorded));
    assert!(ok, "{text}");
    let recorded_text = std::fs::read_to_string(&recorded).unwrap();
    assert_eq!(recorded_text, std::fs::read_to_string(&lines).unwrap());

    let again = dir.join("again.txt");
    let (ok, text) = run(player(&dir, &game)
        .args(["--simulate", "--frames", "60"])
        .arg("--console-replay")
        .arg(&recorded)
        .arg("--console-record")
        .arg(&again));
    assert!(ok, "{text}");
    assert_eq!(std::fs::read_to_string(&again).unwrap(), recorded_text);
}

/// `--perf-report` on the demo at 1080p: percentiles as ms and fps, CPU scopes and GPU passes.
#[test]
fn a_perf_run_reports_frame_times_scopes_and_passes() {
    let dir = scratch("perf");
    let game = game(&dir, "development = true");
    let report = dir.join("report.json");
    let (ok, text) = run(player(&dir, &game)
        .arg("--screenshot")
        .arg(dir.join("last.png"))
        .args([
            "--headless-size",
            "1920x1080",
            "--frames",
            "150",
            "--frame-times",
            "30",
        ])
        .arg("--perf-report")
        .arg(&report));
    if !ok && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() && text.contains("adapter") {
        eprintln!("skipping: no GPU ({text})");
        return;
    }
    assert!(ok, "{text}");
    let report = PerfReport::from_json(&std::fs::read_to_string(&report).unwrap()).unwrap();
    eprintln!("{}", report.summary().join("\n"));
    assert_eq!((report.width, report.height), (1920, 1080));
    assert_eq!(report.frames, 120, "150 frames less 30 warm-up");
    assert!(report.frame_ms.median > 0.0 && report.fps.median > 0.0);
    assert!(report.frame_ms.worst >= report.frame_ms.p99);
    assert!(report.frame_ms.p99 >= report.frame_ms.median);
    assert!((report.fps.median - 1000.0 / report.frame_ms.median).abs() < 1e-6);
    assert!(!report.cpu_scopes.is_empty(), "CPU scopes");
    assert!(report.adapter.is_some());
    assert!(text.contains("wrote performance report"));
}
