//! The transport: `serve` over a pipe, with the reader on its own thread.
//!
//! The in-thread tests in `protocol.rs` hand messages straight to the server. This one goes
//! through the real loop, which is what shows the two things the thread split is for: a
//! cancellation reaching a call that is already running, and the loop ending cleanly when the
//! client closes its end.

use std::io::{BufReader, Read};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ackee_mcp::desc::Permission;
use ackee_mcp::testing::{DemoTools, Recorder};
use ackee_mcp::{Cancellations, Outbox, PROTOCOL_VERSION, Server, ServerInfo, serve};
use serde_json::{Value, json};

/// A reader fed by a channel, so a test can hold the pipe open and send when it likes.
struct Pipe {
    lines: Receiver<Option<String>>,
    pending: Vec<u8>,
    ended: bool,
}

impl Read for Pipe {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.pending.is_empty() {
            if self.ended {
                return Ok(0);
            }
            match self.lines.recv() {
                Ok(Some(line)) => self.pending = line.into_bytes(),
                // The sender closed its end, or asked for the input to end.
                Ok(None) | Err(_) => {
                    self.ended = true;
                    return Ok(0);
                }
            }
        }
        let taken = out.len().min(self.pending.len());
        out[..taken].copy_from_slice(&self.pending[..taken]);
        self.pending.drain(..taken);
        Ok(taken)
    }
}

/// Starts a server on its own thread and returns the sender that feeds it.
fn spawn() -> (Sender<Option<String>>, Recorder, Arc<Mutex<bool>>) {
    let (sender, lines) = channel();
    let recorder = Recorder::default();
    let done = Arc::new(Mutex::new(false));
    let writer = recorder.clone();
    let finished = Arc::clone(&done);
    std::thread::spawn(move || {
        let cancellations = Arc::new(Cancellations::default());
        let mut server = Server::new(
            ServerInfo::default(),
            Outbox::new(Box::new(writer)),
            cancellations,
        );
        server
            .add(Box::new(DemoTools::default()))
            .set_allowed(Permission::ALL.to_vec());
        let pipe = Pipe {
            lines,
            pending: Vec::new(),
            ended: false,
        };
        serve(&mut server, Box::new(BufReader::new(pipe)));
        *finished.lock().unwrap() = true;
    });
    (sender, recorder, done)
}

fn send(sender: &Sender<Option<String>>, message: Value) {
    sender
        .send(Some(format!("{message}\n")))
        .expect("the server is still reading");
}

/// Everything the server has written so far. Messages are kept rather than consumed, so
/// waiting for a late one does not throw away an earlier one.
#[derive(Default)]
struct Seen(Vec<Value>);

impl Seen {
    /// Waits for a message that satisfies `wanted`, failing if it does not arrive.
    fn wait_for(
        &mut self,
        recorder: &Recorder,
        what: &str,
        wanted: impl Fn(&Value) -> bool,
    ) -> Value {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            self.0.extend(recorder.take());
            if let Some(found) = self.0.iter().find(|message| wanted(message)) {
                return found.clone();
            }
            assert!(
                Instant::now() < deadline,
                "{what} never arrived; the server wrote {:?}",
                self.0
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn any(&self, wanted: impl Fn(&Value) -> bool) -> bool {
        self.0.iter().any(wanted)
    }
}

fn handshake(sender: &Sender<Option<String>>, recorder: &Recorder, seen: &mut Seen) {
    send(
        sender,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": PROTOCOL_VERSION, "capabilities": {} },
        }),
    );
    let answer = seen.wait_for(recorder, "the initialize answer", |message| {
        message["id"] == 1
    });
    assert_eq!(answer["result"]["protocolVersion"], PROTOCOL_VERSION);
    send(
        sender,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    );
}

#[test]
fn a_session_runs_over_the_transport_and_ends_with_the_input() {
    let (sender, recorder, done) = spawn();
    let mut seen = Seen::default();
    handshake(&sender, &recorder, &mut seen);

    send(
        &sender,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    );
    let listed = seen.wait_for(&recorder, "tools/list", |message| message["id"] == 2);
    assert!(
        !listed["result"]["tools"]
            .as_array()
            .expect("tools")
            .is_empty()
    );

    send(
        &sender,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "demo.echo", "arguments": { "text": "over the pipe" } },
        }),
    );
    let called = seen.wait_for(&recorder, "the echo", |message| message["id"] == 3);
    assert_eq!(called["result"]["content"][0]["text"], "over the pipe");

    // Two messages in one write still arrive as two.
    sender
        .send(Some(
            "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"ping\"}\n\
             {\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"ping\"}\n"
                .into(),
        ))
        .expect("the server is still reading");
    seen.wait_for(&recorder, "the first ping", |message| message["id"] == 4);
    seen.wait_for(&recorder, "the second ping", |message| message["id"] == 5);

    // End of input ends the loop.
    sender.send(None).expect("the server is still reading");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !*done.lock().unwrap() {
        assert!(Instant::now() < deadline, "the server did not stop");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_cancellation_reaches_a_call_that_is_already_running() {
    let (sender, recorder, _done) = spawn();
    let mut seen = Seen::default();
    handshake(&sender, &recorder, &mut seen);

    // `demo.forever` only stops when it is cancelled, so the call is certainly still running
    // when the notification arrives.
    send(
        &sender,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "demo.forever",
                "arguments": {},
                "_meta": { "progressToken": "tok" },
            },
        }),
    );
    seen.wait_for(&recorder, "the first step of progress", |message| {
        message["method"] == "notifications/progress"
    });
    send(
        &sender,
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": { "requestId": 2, "reason": "changed my mind" },
        }),
    );

    // The cancelled call is never answered, and the server takes the next one.
    send(
        &sender,
        json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }),
    );
    seen.wait_for(&recorder, "the ping after the cancelled call", |message| {
        message["id"] == 3
    });
    assert!(
        !seen.any(|message| message["id"] == 2),
        "a cancelled call must not be answered"
    );
}
