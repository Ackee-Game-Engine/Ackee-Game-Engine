//! Phase 88b and 88d as a process: the status endpoint reports players and tick time while a
//! client plays, `--probe` is a container's health check, a fleet manager (a stand-in for
//! Agones' sidecar) hears ready, health, the player count and the shutdown, and `--record`
//! writes a recording a client can play.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::replay::NetRecording;
use ackee_engine::netplay::{ClientSession, join_udp, stop};
use ackee_engine::prelude::*;

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (id: Some(2), name: Some("Crate"), transform: (translation: (0.0, 4.0, 0.0)), rigid_body: Some(()), collider: Some(()), replicated: Some((interpolate: false))),
])"#;

fn assets(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("ackee_server_fleet_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    dir
}

/// Starts the server and a thread that hands over its output line by line.
fn start(command: &mut Command) -> (Child, mpsc::Receiver<String>) {
    let mut server = command
        .stdout(Stdio::piped())
        .spawn()
        .expect("the server starts");
    let stdout = server.stdout.take().unwrap();
    let (send, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            println!("server: {line}");
            if send.send(line).is_err() {
                break;
            }
        }
    });
    (server, lines)
}

fn expect_line<T>(
    lines: &mpsc::Receiver<String>,
    what: &str,
    pick: impl Fn(&str) -> Option<T>,
) -> T {
    let deadline = Instant::now() + Duration::from_secs(60);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match lines.recv_timeout(left) {
            Ok(line) => {
                if let Some(found) = pick(&line) {
                    return found;
                }
            }
            Err(_) => break,
        }
    }
    panic!("the server never printed {what}");
}

fn get(address: SocketAddr, path: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: test\r\n\r\n").unwrap();
    let mut text = String::new();
    stream.read_to_string(&mut text).unwrap();
    text
}

#[test]
fn the_status_endpoint_reports_players_and_tick_time_and_a_recording_is_written() {
    let dir = assets("status");
    let recording = dir.join("match.acknrep");
    let (mut server, lines) = start(
        Command::new(env!("CARGO_BIN_EXE_ackee_server"))
            .arg("--scene")
            .arg(dir.join("level.ron"))
            .args([
                "--listen",
                "127.0.0.1:0",
                "--status",
                "127.0.0.1:0",
                "--insecure",
                "--frames",
                "600",
                "--record",
            ])
            .arg(&recording),
    );
    let address: SocketAddr = expect_line(&lines, "its address", |line| {
        line.strip_prefix("listening on ")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    });
    let status: SocketAddr = expect_line(&lines, "its status address", |line| {
        line.strip_prefix("status on http://")?
            .strip_suffix("/status")?
            .parse()
            .ok()
    });
    assert!(get(status, "/healthz").starts_with("HTTP/1.1 200"));
    assert!(get(status, "/readyz").starts_with("HTTP/1.1 200"));
    let probe = Command::new(env!("CARGO_BIN_EXE_ackee_server"))
        .args(["--probe", &status.to_string()])
        .status()
        .unwrap();
    assert!(probe.success(), "the health check passes");

    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("client"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut client = app.into_simulation().unwrap();
    join_udp(client.world_mut(), address).unwrap();
    let started = Instant::now();
    let mut answer = String::new();
    while started.elapsed() < Duration::from_secs(8) {
        client.step().unwrap();
        std::thread::sleep(Duration::from_millis(16));
        if client
            .world()
            .resource::<ClientSession>()
            .is_some_and(|s| s.session.is_joined())
        {
            answer = get(status, "/status");
            if answer.contains("\"players\":1") {
                break;
            }
        }
    }
    assert!(answer.contains("\"players\":1"), "{answer}");
    assert!(answer.contains("\"state\":\"ready\""), "{answer}");
    assert!(answer.contains("\"tick_ms\":{\"mean\":"), "{answer}");
    let metrics = get(status, "/metrics");
    assert!(metrics.contains("ackee_server_players 1\n"), "{metrics}");
    stop(client.world_mut());

    assert!(server.wait().unwrap().success());
    let bytes = std::fs::read(&recording).expect("the recording was written");
    let recording = NetRecording::decode(&bytes).unwrap();
    assert!(
        recording.keyframe_ticks().len() >= 3,
        "{:?}",
        recording.keyframe_ticks()
    );
    assert!(recording.last_tick().unwrap() > 400);
    // Gone with the server: the probe now fails.
    let probe = Command::new(env!("CARGO_BIN_EXE_ackee_server"))
        .args(["--probe", &status.to_string()])
        .output()
        .unwrap();
    assert!(!probe.status.success());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A stand-in for Agones' SDK sidecar: records each call's method, path and body.
fn sidecar() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut text = Vec::new();
            let mut buffer = [0u8; 2048];
            loop {
                let n = stream.read(&mut buffer).unwrap_or(0);
                if n == 0 {
                    break;
                }
                text.extend_from_slice(&buffer[..n]);
                let s = String::from_utf8_lossy(&text);
                if let Some((head, body)) = s.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .and_then(|n| n.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if body.len() >= length {
                        break;
                    }
                }
            }
            let s = String::from_utf8_lossy(&text).into_owned();
            let line = s.lines().next().unwrap_or("").to_owned();
            let body = s.split_once("\r\n\r\n").map_or("", |(_, b)| b).to_owned();
            let mut parts = line.split(' ');
            seen.lock().unwrap().push(format!(
                "{} {} {body}",
                parts.next().unwrap_or(""),
                parts.next().unwrap_or("")
            ));
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
        }
    });
    (address, calls)
}

#[test]
fn agones_hears_the_server_get_ready_stay_healthy_and_go() {
    let dir = assets("agones");
    let (sidecar, calls) = sidecar();
    let (mut server, _lines) = start(
        Command::new(env!("CARGO_BIN_EXE_ackee_server"))
            .arg("--scene")
            .arg(dir.join("level.ron"))
            .args([
                "--listen",
                "127.0.0.1:0",
                "--insecure",
                "--fleet",
                "agones",
                "--frames",
                "300",
            ])
            .env("AGONES_SDK_HTTP_PORT", sidecar.port().to_string()),
    );
    assert!(server.wait().unwrap().success());
    let calls = calls.lock().unwrap().clone();
    assert_eq!(
        calls.first().map(String::as_str),
        Some("POST /ready {}"),
        "{calls:?}"
    );
    assert!(calls.iter().any(|c| c == "POST /health {}"), "{calls:?}");
    assert_eq!(
        calls.last().map(String::as_str),
        Some("POST /shutdown {}"),
        "{calls:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// SIGTERM (what `docker stop`, systemd and Kubernetes send) drains the server and stops it
/// cleanly: the report is written and the exit is a success.
#[cfg(unix)]
#[test]
fn sigterm_stops_the_server_cleanly() {
    let dir = assets("sigterm");
    let report = dir.join("report.json");
    let (mut server, lines) = start(
        Command::new(env!("CARGO_BIN_EXE_ackee_server"))
            .arg("--scene")
            .arg(dir.join("level.ron"))
            .args(["--listen", "127.0.0.1:0", "--insecure", "--report"])
            .arg(&report),
    );
    expect_line(&lines, "that it listens", |line| {
        line.starts_with("listening on ").then_some(())
    });
    std::thread::sleep(Duration::from_millis(500));
    let killed = Command::new("kill")
        .args(["-TERM", &server.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    expect_line(&lines, "that it drains", |line| {
        (line == "asked to stop; draining").then_some(())
    });
    assert!(server.wait().unwrap().success());
    assert!(report.is_file(), "the report was written");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Phase 88a: built on its own, the server leaves out the audio devices, and its binary holds
/// no audio device library (cpal, and ALSA on Linux). Built with the whole workspace, Cargo
/// unifies the engine's features and both have them: the test then checks that the binary and
/// the engine it was built with agree.
#[test]
fn the_server_binary_links_audio_devices_only_with_the_feature() {
    let binary = std::fs::read(env!("CARGO_BIN_EXE_ackee_server")).unwrap();
    let has = |needle: &[u8]| binary.windows(needle.len()).any(|w| w == needle);
    assert_eq!(
        has(b"cpal"),
        ackee_engine::AUDIO_DEVICES,
        "cpal in the binary, against the engine's audio-devices feature"
    );
    if !ackee_engine::AUDIO_DEVICES {
        assert!(!has(b"libasound.so"), "no ALSA");
    }
    println!(
        "audio devices: {}; renderer linked: {}",
        ackee_engine::AUDIO_DEVICES,
        has(b"wgpu")
    );
}
