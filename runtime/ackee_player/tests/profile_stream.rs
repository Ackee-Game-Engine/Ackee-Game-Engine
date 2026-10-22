//! The profiler's stream (Phase 47d): a packaged game refuses the connection unless its
//! `[debug] profile_stream` switch is on, and the frames the stream sends are the frames the
//! trace file written for the same run holds, scope for scope.
//!
//! The demo runs as graphs from a `game.toml` of its own, simulated, so it needs no module
//! built and no window.

use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("ackee_player_profile_stream")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A packaged game's `game.toml` for the demo, with the switch on or off.
fn game(dir: &Path, switch: bool) -> PathBuf {
    let samples = repo().join("samples");
    let path = |p: &str| samples.join(p).to_string_lossy().replace('\\', "/");
    let text = format!(
        "[game]\nname = \"profile_stream_test\"\nscene = \"{}\"\ninput = \"{}\"\n\n\
         [[game.graphs]]\nname = \"demo_graph\"\ndir = \"{}\"\n\n[debug]\nprofile_stream = {switch}\n",
        path("demo_assets/level.ron"),
        path("demo_assets/input.ron"),
        path("demo_graph/graphs"),
    );
    let file = dir.join("game.toml");
    std::fs::write(&file, text).unwrap();
    file
}

fn player(dir: &Path, game: &Path, port: u16, frames: u32) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ackee_player"));
    command
        .arg("--game")
        .arg(game)
        .args(["--simulate", "--frames", &frames.to_string(), "--mute"])
        .arg("--replay")
        .arg(repo().join("samples/demo_assets/replays/collect.ron"))
        .args(["--profile-port", &port.to_string()])
        .arg("--save-dir")
        .arg(dir.join("saves"))
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn finish(child: Child) -> String {
    let output = child.wait_with_output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{text}");
    text
}

#[test]
fn a_packaged_game_refuses_the_connection_without_the_switch() {
    let dir = scratch("off");
    let port = free_port();
    let child = player(&dir, &game(&dir, false), port, 120).spawn().unwrap();
    // Every attempt while it runs is refused: nothing listens.
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        assert!(
            TcpStream::connect(("127.0.0.1", port)).is_err(),
            "the packaged game served its profiler with the switch off"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let output = finish(child);
    assert!(output.contains("does not serve its profiler"), "{output}");
}

/// A shipped player started with `--graph` (or `--module`) skips its `game.toml`, but still
/// refuses to serve its profiler when the `game.toml` beside it says no: the switch is the
/// package's, not the command line's.
#[test]
fn a_shipped_player_started_with_modules_still_refuses() {
    let dir = scratch("shipped");
    let port = free_port();
    // The player, copied into a package of its own with a `game.toml` beside it.
    let exe = dir.join(
        Path::new(env!("CARGO_BIN_EXE_ackee_player"))
            .file_name()
            .unwrap(),
    );
    std::fs::copy(env!("CARGO_BIN_EXE_ackee_player"), &exe).unwrap();
    game(&dir, false);
    let samples = repo().join("samples");
    let child = Command::new(&exe)
        .arg("--graph")
        .arg(format!(
            "demo_graph={}",
            samples.join("demo_graph/graphs").display()
        ))
        .arg("--scene")
        .arg(samples.join("demo_assets/level.ron"))
        .arg("--input")
        .arg(samples.join("demo_assets/input.ron"))
        .args(["--simulate", "--frames", "120", "--mute"])
        .args(["--profile-port", &port.to_string()])
        .arg("--save-dir")
        .arg(dir.join("saves"))
        .current_dir(&dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        assert!(
            TcpStream::connect(("127.0.0.1", port)).is_err(),
            "a shipped player started with --graph served its profiler"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let output = finish(child);
    assert!(output.contains("does not serve its profiler"), "{output}");
}

/// A trace or stream event: name, thread, start and duration in microseconds.
type Event = (String, u64, u128, u128);

#[test]
fn the_streams_scopes_are_the_trace_files() {
    let dir = scratch("on");
    let port = free_port();
    let trace = dir.join("trace.json");
    let frames = 90;
    let child = player(&dir, &game(&dir, true), port, frames)
        .arg("--profile")
        .arg(&trace)
        .arg("--profile-wait")
        .spawn()
        .unwrap();

    // Attach as the editor does, and read until the player hangs up.
    let started = Instant::now();
    let stream = loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => break stream,
            Err(_) if started.elapsed() < Duration::from_secs(60) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("the player never served its profiler: {e}"),
        }
    };
    let mut streamed: Vec<Event> = Vec::new();
    let mut frame_count = 0;
    let mut lines = BufReader::new(stream).lines();
    assert_eq!(lines.next().unwrap().unwrap(), "ACKP 1");
    for line in lines {
        let line = line.unwrap();
        let mut words = line.splitn(6, ' ');
        match words.next() {
            Some("frame") => frame_count += 1,
            Some("scope") => {
                let thread: u64 = words.next().unwrap().parse().unwrap();
                let _depth = words.next();
                let start: u64 = words.next().unwrap().parse().unwrap();
                let duration: u64 = words.next().unwrap().parse().unwrap();
                let name = words.next().unwrap().to_owned();
                let micros = |ns: u64| Duration::from_nanos(ns).as_micros();
                streamed.push((name, thread, micros(start), micros(duration).max(1)));
            }
            _ => {}
        }
    }
    finish(child);

    // The trace file's scopes, as Chrome trace events.
    let trace: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&trace).unwrap()).unwrap();
    let events = trace["traceEvents"].as_array().unwrap();
    let trace_frames = events
        .iter()
        .filter(|e| e["name"].as_str().is_some_and(|n| n.starts_with("Frame ")))
        .count();
    let mut traced: Vec<Event> = events
        .iter()
        .filter(|e| e["ph"] == "X" && e["tid"] != 0)
        .map(|e| {
            (
                e["name"].as_str().unwrap().to_owned(),
                e["tid"].as_u64().unwrap(),
                u128::from(e["ts"].as_u64().unwrap()),
                u128::from(e["dur"].as_u64().unwrap()),
            )
        })
        .collect();
    assert!(
        frame_count >= frames as usize - 1,
        "{frame_count} frames streamed"
    );
    assert_eq!(frame_count, trace_frames, "the same frames");
    streamed.sort();
    traced.sort();
    assert_eq!(streamed.len(), traced.len());
    assert!(
        streamed == traced,
        "the stream's scopes differ from the trace's"
    );
}
