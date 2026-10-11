//! The `editor.*`, live `game.*` and graph-debugger tools, and the socket a running editor
//! listens on.

mod support;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ackee_mcp::bridge::{Endpoint, Host};
use ackee_mcp::{Cancellations, Outbox, Permission, Server, ServerInfo};
use serde_json::{Value, json};
use support::{failed, harness, harness_with, ok};

fn id_of(harness: &mut ackee_mcp::testing::Harness, label: &str) -> i64 {
    let result = harness.call("scene.hierarchy", json!({ "limit": 1000 }));
    ok(&result)["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["label"] == label)
        .unwrap_or_else(|| panic!("no entity named {label}"))["id"]
        .as_i64()
        .expect("an id")
}

// ----- The editor -----------------------------------------------------------------------------

#[test]
fn the_selection_and_the_camera_are_driven() {
    let (_dir, _session, mut harness) = harness("live_editor");
    let result = harness.call("editor.state", json!({}));
    let state = ok(&result);
    assert_eq!(state["state"], "editing");
    assert!(state["selected"].as_array().expect("selected").is_empty());
    assert_eq!(state["renderer"], false, "a headless session has none");
    assert!(
        state.get("upscaling").is_none(),
        "and nothing to say about upscaling: {state}"
    );

    let platform = id_of(&mut harness, "Platform");
    let result = harness.call("editor.select", json!({ "entities": [platform] }));
    assert_eq!(ok(&result)["selected"], json!([platform]));
    let result = harness.call("editor.state", json!({}));
    assert_eq!(ok(&result)["selected"], json!([platform]));

    // Framing the selection moves the camera to it.
    let result = harness.call("editor.frame", json!({}));
    let framed = ok(&result).clone();
    assert!(framed["distance"].as_f64().expect("a distance") > 0.0);

    let result = harness.call(
        "editor.camera",
        json!({ "focus": [1.0, 2.0, 3.0], "yaw": 45.0, "distance": 12.0, "fov": 70.0 }),
    );
    let camera = ok(&result);
    assert_eq!(camera["focus"], json!([1.0, 2.0, 3.0]));
    assert!((camera["yaw"].as_f64().expect("yaw") - 45.0).abs() < 0.001);
    assert_eq!(camera["distance"], 12.0);
    assert_eq!(camera["fov"], 70.0);

    harness.call("editor.select", json!({}));
    let result = harness.call("editor.state", json!({}));
    assert!(
        ok(&result)["selected"]
            .as_array()
            .expect("selected")
            .is_empty()
    );
}

#[test]
fn a_ray_picks_what_it_hits() {
    let (_dir, _session, mut harness) = harness("live_pick");
    // The demo's floor is a wide plane at the origin, so a ray straight down finds it.
    let result = harness.call(
        "editor.pick",
        json!({ "from": [0.0, 20.0, 0.0], "direction": [0.0, -1.0, 0.0] }),
    );
    let hit = ok(&result);
    assert!(hit["entity"].is_number(), "something was hit: {hit}");
    assert!(hit["label"].is_string(), "{hit}");

    // Away from everything, nothing is.
    let result = harness.call(
        "editor.pick",
        json!({ "from": [0.0, 500.0, 0.0], "direction": [0.0, 1.0, 0.0] }),
    );
    assert!(ok(&result).get("entity").is_none(), "{result}");

    let message = failed(&harness.call("editor.pick", json!({ "direction": [0.0, 0.0, 0.0] })));
    assert!(message.contains("cannot be zero"), "{message}");
}

#[test]
fn play_mode_runs_pauses_steps_and_stops() {
    let (_dir, _session, mut harness) = harness_with("live_play", vec![support::demo_module()]);
    let message = failed(&harness.call("editor.pause", json!({})));
    assert!(message.contains("nothing is playing"), "{message}");
    let message = failed(&harness.call("game.state", json!({})));
    assert!(message.contains("nothing is playing"), "{message}");

    let result = harness.call("editor.play", json!({}));
    assert_eq!(ok(&result)["state"], "playing");

    let result = harness.call("editor.pause", json!({}));
    assert_eq!(ok(&result)["state"], "paused");

    let result = harness.call("editor.step", json!({ "frames": 3 }));
    let stepped = ok(&result);
    assert_eq!(stepped["stepped"], 3);
    assert_eq!(stepped["state"], "paused");

    // The running game answers for itself.
    let result = harness.call("game.state", json!({}));
    let report = ok(&result);
    assert!(report["frames"].is_number(), "{report}");
    assert!(report["positions"].is_object(), "{report}");

    let result = harness.call("editor.stop", json!({}));
    assert_eq!(ok(&result)["state"], "editing");
}

#[test]
fn the_running_games_properties_and_functions_are_reachable() {
    let (_dir, _session, mut harness) = harness_with("live_props", vec![support::demo_module()]);
    let manager = id_of(&mut harness, "GameManager");
    harness.call("editor.play", json!({}));

    let result = harness.call(
        "game.get_property",
        json!({ "entity": manager, "component": "ScoreManager", "property": "total" }),
    );
    let read = ok(&result);
    assert_eq!(read["name"], "total");
    assert!(read["value"].is_number(), "{read}");

    let result = harness.call(
        "game.set_property",
        json!({
            "entity": manager,
            "component": "ScoreManager",
            "property": "total",
            "value": 42,
        }),
    );
    assert_eq!(ok(&result)["value"].as_f64(), Some(42.0));

    // The scene file is untouched: stopping puts the old value back.
    harness.call("editor.stop", json!({}));
    let result = harness.call("scene.entity", json!({ "entity": manager }));
    let total = ok(&result)["components"]
        .as_array()
        .expect("components")
        .iter()
        .find(|component| component["type"] == "ScoreManager")
        .expect("ScoreManager")["properties"]
        .as_array()
        .expect("properties")
        .iter()
        .find(|property| property["name"] == "total")
        .expect("total")["value"]
        .clone();
    assert_ne!(
        total.as_f64(),
        Some(42.0),
        "play mode did not change the scene"
    );

    let message = failed(&harness.call(
        "game.call_function",
        json!({
            "entity": manager,
            "component": "ScoreManager",
            "function": "Nope",
            "args": [],
        }),
    ));
    assert!(message.contains("nothing is playing"), "{message}");
}

#[test]
fn events_are_watched_and_drained() {
    let (_dir, _session, mut harness) = harness_with("live_events", vec![support::demo_module()]);
    let result = harness.call("game.events", json!({ "subscribe": ["collected"] }));
    let watched = ok(&result);
    assert_eq!(watched["watching"], json!(["collected"]));
    assert!(watched["events"].as_array().expect("events").is_empty());

    // Subscribing again does not double the list.
    let result = harness.call("game.events", json!({ "subscribe": ["collected"] }));
    assert_eq!(ok(&result)["watching"], json!(["collected"]));
}

#[test]
fn networked_play_is_configured() {
    let (_dir, _session, mut harness) = harness("live_net");
    let result = harness.call(
        "editor.net_play",
        json!({ "mode": "listen", "clients": 2, "latency_ms": 80, "jitter_ms": 10, "loss": 0.05 }),
    );
    let net = &ok(&result)["netPlay"];
    assert_eq!(net["mode"], "listen");
    assert_eq!(net["clients"], 2);
    assert!((net["latencyMs"].as_f64().expect("latency") - 80.0).abs() < 0.001);
    assert!((net["loss"].as_f64().expect("loss") - 0.05).abs() < 0.001);
}

#[test]
fn graph_breakpoints_are_set_and_listed() {
    let (_dir, _session, mut harness) = harness("live_breakpoints");
    let result = harness.call(
        "graph.breakpoint",
        json!({
            "graph": "demo_graph.Door",
            "section": "event:EventGraph",
            "node": 3,
        }),
    );
    let breakpoints = ok(&result)["breakpoints"].clone();
    assert_eq!(breakpoints.as_array().expect("breakpoints").len(), 1);
    assert_eq!(breakpoints[0]["graph"], "demo_graph.Door");
    assert_eq!(breakpoints[0]["section"], "event:EventGraph");
    assert_eq!(breakpoints[0]["node"], 3);

    let result = harness.call(
        "graph.breakpoint",
        json!({
            "graph": "demo_graph.Door",
            "section": "event:EventGraph",
            "node": 3,
            "on": false,
        }),
    );
    assert!(
        ok(&result)["breakpoints"]
            .as_array()
            .expect("breakpoints")
            .is_empty()
    );

    let message = failed(&harness.call(
        "graph.breakpoint",
        json!({ "graph": "x", "section": "EventGraph", "node": 1 }),
    ));
    assert!(message.contains("is not a section"), "{message}");

    // The debugger's other tools need a graph stopped at one.
    let message = failed(&harness.call("graph.step", json!({ "mode": "over" })));
    assert!(message.contains("no graph is stopped"), "{message}");
    let message = failed(&harness.call(
        "graph.pin_value",
        json!({ "section": "event:EventGraph", "node": 1, "pin": "Value" }),
    ));
    assert!(message.contains("no graph is stopped"), "{message}");
}

// ----- The socket -------------------------------------------------------------------------------

/// A server on a socket, the way `ackee edit --mcp` runs one, driven by polling.
fn serve(project: &std::path::Path) -> (Host, Server) {
    let cancellations = Arc::new(Cancellations::default());
    let host = Host::bind(project, "editor", Arc::clone(&cancellations)).expect("it binds");
    let server = Server::new(
        ServerInfo::default(),
        Outbox::new(Box::new(std::io::sink())),
        cancellations,
    );
    (host, server)
}

fn timed_out(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    )
}

/// A client on the socket, the way `ackee mcp --attach` is one.
///
/// The host answers on the thread that owns the editor, so a test has to keep polling it
/// while it waits for a reply. What it must *not* do is wait for a poll to report work and
/// then block on a read: a poll that handles a notification does work and writes nothing,
/// and the read would then wait for an answer nobody is going to send. So this reads with a
/// timeout and polls between attempts, and gives up on a deadline rather than hanging.
struct Client {
    stream: TcpStream,
    /// Bytes read but not yet handed out as a whole line.
    pending: Vec<u8>,
}

impl Client {
    /// Connects and shows the token from `.ackee/mcp.json`, as the relay does.
    fn attach(endpoint: &Endpoint) -> Self {
        let mut stream =
            TcpStream::connect(("127.0.0.1", endpoint.port)).expect("the host is listening");
        writeln!(stream, "{}", endpoint.token).expect("the host reads the token");
        stream.flush().expect("the host reads the token");
        stream
            .set_read_timeout(Some(Duration::from_millis(20)))
            .expect("a read timeout");
        Self {
            stream,
            pending: Vec::new(),
        }
    }

    fn send(&mut self, message: Value) {
        writeln!(self.stream, "{message}").expect("the host is reading");
        self.stream.flush().expect("the host is reading");
    }

    /// The next whole message, polling the host while it waits for one.
    fn recv(&mut self, host: &mut Host, server: &mut Server) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(at) = self.pending.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.pending.drain(..=at).collect();
                let text = String::from_utf8_lossy(&line).trim().to_string();
                return serde_json::from_str(&text)
                    .unwrap_or_else(|error| panic!("the host wrote `{text}`: {error}"));
            }
            host.poll(server);
            let mut buffer = [0u8; 4096];
            match self.stream.read(&mut buffer) {
                Ok(0) => panic!("the host closed the connection"),
                Ok(read) => self.pending.extend_from_slice(&buffer[..read]),
                Err(error) if timed_out(&error) => {}
                Err(error) => panic!("cannot read from the host: {error}"),
            }
            assert!(Instant::now() < deadline, "the host never answered");
        }
    }
}

#[test]
fn a_client_attaches_with_the_token_and_is_answered_between_polls() {
    let (dir, session) = support::session("live_socket");
    let (mut host, mut server) = serve(&dir);
    ackee_mcp::tools::add_all(&mut server, session, None);
    server.set_allowed(Permission::ALL.to_vec());
    let endpoint = host.endpoint().clone();

    // The file a client reads to find it.
    let written = Endpoint::read(&dir).expect("the endpoint file");
    assert_eq!(written.port, endpoint.port);
    assert_eq!(written.kind, "editor");

    let mut client = Client::attach(&endpoint);
    host.poll(&mut server);
    assert!(host.is_connected());

    client.send(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": ackee_mcp::PROTOCOL_VERSION, "capabilities": {} },
    }));
    let answer = client.recv(&mut host, &mut server);
    assert_eq!(answer["id"], 1);
    assert_eq!(
        answer["result"]["protocolVersion"],
        ackee_mcp::PROTOCOL_VERSION
    );

    // A notification is answered with nothing, so the next answer is the call's.
    client.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    client.send(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "project.info", "arguments": {} },
    }));
    let answer = client.recv(&mut host, &mut server);
    assert_eq!(answer["id"], 2);
    assert_eq!(
        answer["result"]["structuredContent"]["name"], "assistant_demo",
        "{answer}"
    );

    // Closing the host takes the file with it.
    host.close();
    assert!(!dir.join(ackee_mcp::bridge::TOKEN_FILE).exists());
}

#[test]
fn the_wrong_token_and_a_second_client_are_turned_away() {
    let (dir, session) = support::session("live_socket_refused");
    let (mut host, mut server) = serve(&dir);
    ackee_mcp::tools::add_all(&mut server, session, None);
    let endpoint = host.endpoint().clone();

    /// Reads the one line a refused client is sent before its connection goes.
    fn refusal(mut stream: TcpStream, host: &mut Host, server: &mut Server) -> String {
        stream
            .set_read_timeout(Some(Duration::from_millis(20)))
            .expect("a read timeout");
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut text = String::new();
        loop {
            host.poll(server);
            let mut buffer = [0u8; 512];
            match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => text.push_str(&String::from_utf8_lossy(&buffer[..read])),
                Err(error) if timed_out(&error) => {}
                Err(error) => panic!("cannot read the refusal: {error}"),
            }
            if text.contains('\n') {
                break;
            }
            assert!(Instant::now() < deadline, "no refusal came");
        }
        text
    }

    let mut wrong = TcpStream::connect(("127.0.0.1", endpoint.port)).expect("it listens");
    writeln!(wrong, "not-the-token").expect("it takes the greeting");
    wrong.flush().expect("it takes the greeting");
    let reply = refusal(wrong, &mut host, &mut server);
    assert!(reply.contains("wrong token"), "{reply}");
    assert!(!host.is_connected());

    let _first = Client::attach(&endpoint);
    host.poll(&mut server);
    assert!(host.is_connected());

    let second = Client::attach(&endpoint);
    let reply = refusal(second.stream, &mut host, &mut server);
    assert!(reply.contains("already attached"), "{reply}");
    // The first client is still the one attached.
    assert!(host.is_connected());
}

// ----- The table ---------------------------------------------------------------------------------

#[test]
fn every_live_argument_is_read_by_its_handler() {
    let (_dir, _session, mut harness) =
        harness_with("live_arguments", vec![support::demo_module()]);
    let platform = id_of(&mut harness, "Platform");
    let manager = id_of(&mut harness, "GameManager");

    harness.call("editor.state", json!({}));
    harness.call("editor.select", json!({ "entities": [platform] }));
    harness.call("editor.frame", json!({ "what": "all" }));
    harness.call(
        "editor.pick",
        json!({ "from": [0.0, 10.0, 0.0], "direction": [0.0, -1.0, 0.0] }),
    );
    harness.call(
        "editor.camera",
        json!({ "focus": [0.0, 0.0, 0.0], "yaw": 0.0, "pitch": -20.0, "distance": 10.0, "fov": 60.0 }),
    );
    harness.call(
        "editor.net_play",
        json!({ "mode": "single", "clients": 1, "latency_ms": 0, "jitter_ms": 0, "loss": 0.0 }),
    );
    harness.call("editor.play", json!({}));
    harness.call("editor.step", json!({ "frames": 1 }));
    harness.call("game.step", json!({ "frames": 1 }));
    harness.call("game.state", json!({}));
    harness.call(
        "game.get_property",
        json!({ "entity": manager, "component": "ScoreManager", "property": "total" }),
    );
    harness.call(
        "game.set_property",
        json!({ "entity": manager, "component": "ScoreManager", "property": "total", "value": 1 }),
    );
    harness.call(
        "game.call_function",
        json!({ "entity": manager, "component": "ScoreManager", "function": "Nope", "args": [] }),
    );
    harness.call("game.save", json!({ "slot": "test" }));
    harness.call("game.load", json!({ "slot": "test" }));
    harness.call("game.events", json!({ "subscribe": ["collected"] }));
    harness.call("editor.pause", json!({}));
    harness.call("editor.stop", json!({}));
    harness.call(
        "graph.breakpoint",
        json!({ "graph": "g.Door", "section": "event:EventGraph", "node": 1, "on": true }),
    );
    harness.call("graph.step", json!({ "mode": "over" }));
    harness.call(
        "graph.pin_value",
        json!({ "section": "event:EventGraph", "node": 1, "pin": "Value" }),
    );
    harness.call(
        "graph.trace",
        json!({ "entity": manager, "component": "ScoreManager" }),
    );
    assert_eq!(harness.server.unread_arguments(), Vec::<String>::new());
}

#[test]
fn the_live_table_is_sound() {
    let tools: Vec<_> = ackee_mcp::tools::live::TOOLS.iter().collect();
    assert_eq!(ackee_mcp::desc::check_table(&tools), Vec::<String>::new());
}

/// Nothing live is offered to a server that was not given the permission.
#[test]
fn live_tools_need_the_live_permission() {
    let (_dir, session) = support::session("live_permission");
    let mut harness = ackee_mcp::testing::Harness::sets(
        |server| ackee_mcp::tools::add_all(server, session.clone(), None),
        Permission::DEFAULT.to_vec(),
    );
    harness.initialize();
    let names: Vec<String> = harness.result("tools/list", json!({}))["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_string))
        .collect();
    // `editor.state` only reads, so it stays; everything that drives the editor goes.
    assert!(names.contains(&"editor.state".to_string()), "{names:?}");
    assert!(!names.contains(&"editor.play".to_string()), "{names:?}");
    assert!(
        !names.contains(&"game.set_property".to_string()),
        "{names:?}"
    );
    let result = harness.call("editor.play", json!({}));
    assert!(
        support::text(&result).contains("`live` permission"),
        "{result}"
    );
}

/// Phase 39a: `game.load` of a damaged slot loads its backup and says why, as the game's own
/// load does, rather than dropping the reason.
#[test]
fn loading_a_damaged_slot_says_it_fell_back_to_the_backup() {
    let (_dir, _session, mut harness) =
        harness_with("live_fell_back", vec![support::demo_module()]);
    harness.call("editor.play", json!({}));
    harness.call("editor.step", json!({ "frames": 1 }));
    let result = harness.call("game.save", json!({ "slot": "fb" }));
    let path = ok(&result)["path"].as_str().expect("the file").to_owned();
    // A clean load says nothing fell back.
    let result = harness.call("game.load", json!({ "slot": "fb" }));
    let loaded = ok(&result);
    assert!(loaded["fell_back"].is_null(), "{loaded}");
    assert!(loaded["entities"].as_u64().unwrap() > 0, "{loaded}");

    // A second save keeps the first as the backup; then a byte of the slot flips.
    harness.call("game.save", json!({ "slot": "fb" }));
    let mut bytes = std::fs::read(&path).unwrap();
    let at = bytes.len() / 2;
    bytes[at] ^= 0x20;
    std::fs::write(&path, &bytes).unwrap();
    let result = harness.call("game.load", json!({ "slot": "fb" }));
    let loaded = ok(&result);
    let why = loaded["fell_back"].as_str().unwrap_or_default();
    assert!(why.contains("damaged"), "{loaded}");
    assert!(loaded["entities"].as_u64().unwrap() > 0, "{loaded}");
    harness.call("editor.stop", json!({}));
}
