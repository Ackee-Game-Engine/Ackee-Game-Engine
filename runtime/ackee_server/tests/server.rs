//! The dedicated server as a process: it serves a scene over UDP, a client in this test joins
//! it and watches a crate the server drops, and the server notices the client come and go.
//! Phase 69c: the server takes only clients with a connect token a backend signed with its key,
//! and a client without one is refused at the handshake.

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::auth::unix_seconds;
use ackee_engine::net::{ClientState, Credential, LeaveReason, Refusal, TokenKey};
use ackee_engine::netplay::{ClientSession, NetCredential, join_udp, stop};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (id: Some(2), name: Some("Crate"), transform: (translation: (0.0, 4.0, 0.0)), rigid_body: Some(()), collider: Some(()), replicated: Some((interpolate: false))),
])"#;

fn assets() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee_server_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    dir
}

/// Waits for a line matching `pick` from the server's output.
fn expect_line<T>(
    lines: &mpsc::Receiver<String>,
    what: &str,
    pick: impl Fn(&str) -> Option<T>,
) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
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

#[test]
fn a_client_joins_a_dedicated_server_and_sees_its_world() {
    let dir = assets();
    let scene = dir.join("level.ron");
    let report = dir.join("report.json");
    // The backend's key, which it shares with its servers.
    let key = TokenKey::generate();
    let key_file = dir.join("backend.key");
    key.write_file(&key_file).unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_ackee_server"))
        .arg("--scene")
        .arg(&scene)
        .args(["--listen", "127.0.0.1:0", "--frames", "900", "--report"])
        .arg(&report)
        .arg("--token-key")
        .arg(&key_file)
        .args(["--audience", "ac0069"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("the server starts");
    let stdout = server.stdout.take().unwrap();
    let (send, lines) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            println!("server: {line}");
            if send.send(line).is_err() {
                break;
            }
        }
    });

    let address: SocketAddr = expect_line(&lines, "its address", |line| {
        line.strip_prefix("listening on ")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    });

    let audience: u64 = expect_line(&lines, "its audience", |line| {
        u64::from_str_radix(line.strip_prefix("connect tokens only; audience ")?, 16).ok()
    });
    assert_eq!(audience, 0xac0069);
    let client_game = |save: &str| {
        let mut app = App::new();
        app.add_plugin(GamePlugin {
            assets: GameAssets {
                root: dir.clone(),
                scene: scene.clone(),
                save_dir: dir.join(save),
            },
            input_map: None,
            audio_output: false,
            hot_reload: false,
            physics_layers: Default::default(),
            net: Default::default(),
        });
        app.into_simulation().unwrap()
    };

    // A client without a token is refused at the handshake.
    let mut stranger = client_game("stranger");
    join_udp(stranger.world_mut(), address).unwrap();
    let started = Instant::now();
    let refused = loop {
        stranger.step().unwrap();
        std::thread::sleep(Duration::from_millis(16));
        match stranger
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .state()
        {
            ClientState::Ended(LeaveReason::Refused(refusal)) => break Some(refusal.clone()),
            _ if started.elapsed() > Duration::from_secs(8) => break None,
            _ => {}
        }
    };
    assert_eq!(refused, Some(Refusal::Unauthenticated));
    stop(stranger.world_mut());

    // The backend's token for this server lets the player in.
    let mut client = client_game("saves");
    let token = key.issue(audience, 42, unix_seconds(), Duration::from_secs(60));
    client
        .world_mut()
        .insert_resource(NetCredential(Credential::Token(token)));
    let id = join_udp(client.world_mut(), address).unwrap();

    // Real time, like the server.
    let crate_y = |client: &ackee_engine::Simulation| {
        let world = client.world();
        let entity = world
            .query_ref::<(Entity, &Name)>()
            .find(|(_, n)| n.0 == "Crate")
            .map(|(e, _)| e)
            .unwrap();
        world.get::<Transform>(entity).unwrap().translation.y
    };
    let started = Instant::now();
    let mut joined = false;
    let mut settled = false;
    while started.elapsed() < Duration::from_secs(8) {
        client.step().unwrap();
        std::thread::sleep(Duration::from_millis(16));
        let session = client.world().resource::<ClientSession>().unwrap();
        joined |= session.session.is_joined();
        if joined && session.stats.snapshots > 60 && (crate_y(&client) - 0.5).abs() < 0.05 {
            settled = true;
            break;
        }
    }
    assert!(joined, "the client joined");
    assert!(
        settled,
        "the server's crate landed on the client's floor too (y = {})",
        crate_y(&client)
    );
    let joined_id: u64 = expect_line(&lines, "the client joining", |line| {
        line.strip_prefix("client ")?
            .strip_suffix(" joined")?
            .parse()
            .ok()
    });
    assert_eq!(joined_id, id);

    stop(client.world_mut());
    let left_id: u64 = expect_line(&lines, "the client leaving", |line| {
        line.strip_prefix("client ")?
            .strip_suffix(" left")?
            .parse()
            .ok()
    });
    assert_eq!(left_id, id);

    let status = server.wait().unwrap();
    reader.join().unwrap();
    assert!(status.success(), "the server stopped cleanly: {status}");
    let report = std::fs::read_to_string(&report).expect("the server wrote its report");
    assert!(report.contains("\"Crate\""), "{report}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--insecure` lets anyone in, for a LAN, and says so.
#[test]
fn an_insecure_server_says_anyone_may_join() {
    let dir = assets();
    let mut server = Command::new(env!("CARGO_BIN_EXE_ackee_server"))
        .arg("--scene")
        .arg(dir.join("level.ron"))
        .args(["--listen", "127.0.0.1:0", "--frames", "30", "--insecure"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("the server starts");
    let stdout = BufReader::new(server.stdout.take().unwrap());
    let text: Vec<String> = stdout.lines().map_while(Result::ok).collect();
    assert!(server.wait().unwrap().success());
    assert!(
        text.iter()
            .any(|l| l == "insecure: anyone who can reach the port may join"),
        "{text:?}"
    );
}

#[test]
fn bad_arguments_are_reported() {
    let output = Command::new(env!("CARGO_BIN_EXE_ackee_server"))
        .args(["--listen", "nowhere"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--listen expects an address"));
    let output = Command::new(env!("CARGO_BIN_EXE_ackee_server"))
        .args(["--config", "does/not/exist.toml"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot read"));
    let output = Command::new(env!("CARGO_BIN_EXE_ackee_server"))
        .args(["--audience", "not hex"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains("--audience expects"));
}
