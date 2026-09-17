//! A socket into a running editor or player, and the relay that bridges stdio to it.
//!
//! Clients speak stdio, and an editor is a window, not a pipe. So `ackee edit --mcp` and
//! `ackee run --mcp` listen on a localhost port and write where to find it and the token to
//! use into `<project>/.ackee/mcp.json`; `ackee mcp --attach` reads that file, connects, and
//! then passes bytes between its own stdin and stdout and the socket without looking at
//! them. The protocol is the same one either way.
//!
//! The host runs on the thread that owns the editor. Its reader thread queues whatever
//! arrives, and [`Host::poll`] answers it between frames, so the window never waits for a
//! call and a call never sees a half-drawn frame.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use serde_json::{Value, json};

use crate::jsonrpc::{self, Id, Incoming, RpcError};
use crate::progress::{Cancellations, Outbox};
use crate::server::Server;

/// Where a running editor or player says how to reach it. Git-ignored, and rewritten every
/// time one starts.
pub const TOKEN_FILE: &str = ".ackee/mcp.json";

/// What that file says.
#[derive(Debug, Clone)]
pub struct Endpoint {
    pub port: u16,
    pub token: String,
    /// `editor` or `player`, so a client knows what it is talking to.
    pub kind: String,
    pub pid: u32,
    pub project: PathBuf,
}

impl Endpoint {
    fn to_json(&self) -> String {
        let value = json!({
            "port": self.port,
            "token": self.token,
            "kind": self.kind,
            "pid": self.pid,
            "project": self.project.to_string_lossy(),
        });
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string())
    }

    /// Reads the file a running editor or player wrote.
    pub fn read(project: &Path) -> Result<Self, String> {
        let path = project.join(TOKEN_FILE);
        let text = std::fs::read_to_string(&path).map_err(|error| {
            format!(
                "cannot read `{}`: {error} (start `ackee edit --mcp` or `ackee run --mcp` first)",
                path.display()
            )
        })?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("`{}` is not JSON: {error}", path.display()))?;
        let field = |name: &str| {
            value
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("`{}` has no `{name}`", path.display()))
        };
        Ok(Self {
            port: value
                .get("port")
                .and_then(Value::as_u64)
                .and_then(|port| u16::try_from(port).ok())
                .ok_or_else(|| format!("`{}` has no `port`", path.display()))?,
            token: field("token")?,
            kind: field("kind").unwrap_or_else(|_| "editor".into()),
            pid: value.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32,
            project: project.to_path_buf(),
        })
    }
}

/// A token no one can guess, from the clock, the process and the address of a local value.
fn fresh_token() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default();
    let here = &now as *const _ as usize as u128;
    let mut state = now ^ (here << 64) ^ u128::from(std::process::id());
    let mut token = String::with_capacity(32);
    for _ in 0..4 {
        // A 64-bit xorshift, four times, which is plenty for a file only this user can read.
        let mut x = (state as u64) | 1;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        let x = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        token.push_str(&format!("{x:016x}"));
        state = state.rotate_left(37) ^ u128::from(x);
    }
    token
}

/// One client, once it has shown the token.
struct Client {
    incoming: Receiver<Result<Incoming, (Option<Id>, RpcError)>>,
    stream: TcpStream,
    closed: Arc<AtomicBool>,
}

/// The listening half, owned by the thread that owns the editor.
pub struct Host {
    listener: TcpListener,
    endpoint: Endpoint,
    client: Option<Client>,
    cancellations: Arc<Cancellations>,
}

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host")
            .field("port", &self.endpoint.port)
            .field("connected", &self.client.is_some())
            .finish()
    }
}

impl Host {
    /// Listens on a free localhost port and writes `<project>/.ackee/mcp.json`.
    pub fn bind(
        project: &Path,
        kind: &str,
        cancellations: Arc<Cancellations>,
    ) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|error| format!("cannot listen on localhost: {error}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("cannot listen on localhost: {error}"))?;
        let port = listener
            .local_addr()
            .map_err(|error| format!("cannot read the port: {error}"))?
            .port();
        let endpoint = Endpoint {
            port,
            token: fresh_token(),
            kind: kind.to_string(),
            pid: std::process::id(),
            project: project.to_path_buf(),
        };
        let path = project.join(TOKEN_FILE);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create `{}`: {error}", parent.display()))?;
        }
        std::fs::write(&path, endpoint.to_json())
            .map_err(|error| format!("cannot write `{}`: {error}", path.display()))?;
        Ok(Self {
            listener,
            endpoint,
            client: None,
            cancellations,
        })
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn is_connected(&self) -> bool {
        self.client.is_some()
    }

    /// Takes a client that is waiting, if there is one and no other is connected.
    fn accept(&mut self, server: &mut Server) {
        let Ok((stream, _)) = self.listener.accept() else {
            return;
        };
        let _ = stream.set_nonblocking(false);
        if self.client.is_some() {
            // One assistant at a time, so two cannot edit the same scene at once.
            refuse(stream, "another client is already attached");
            return;
        }
        let Ok(mut reader) = stream.try_clone().map(BufReader::new) else {
            return;
        };
        // The first line is the token from `.ackee/mcp.json`; nothing else is read until it
        // matches, so a page in a browser cannot drive the editor.
        let mut greeting = String::new();
        if reader.read_line(&mut greeting).is_err() || greeting.trim() != self.endpoint.token {
            refuse(stream, "wrong token");
            return;
        }

        let (sender, incoming) = channel();
        let closed = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&closed);
        let cancellations = Arc::clone(&self.cancellations);
        std::thread::Builder::new()
            .name("ackee-mcp-bridge".into())
            .spawn(move || {
                while let Ok(Some(line)) = jsonrpc::read_line(&mut reader) {
                    let message = jsonrpc::decode(&line);
                    if let Ok(Incoming::Notification(notification)) = &message
                        && let Some(id) = notification.cancelled_id()
                    {
                        cancellations.cancel(id);
                    }
                    if sender.send(message).is_err() {
                        break;
                    }
                }
                done.store(true, Ordering::Relaxed);
            })
            .expect("the bridge thread could not be started");

        // Everything the server writes goes back down the socket.
        if let Ok(writer) = stream.try_clone() {
            server.set_outbox(Outbox::new(Box::new(writer)));
        }
        server.restart();
        self.client = Some(Client {
            incoming,
            stream,
            closed,
        });
    }

    /// Answers everything a client has sent since the last call. Returns how many messages
    /// were handled, so a caller can tell a busy frame from an idle one.
    pub fn poll(&mut self, server: &mut Server) -> usize {
        self.accept(server);
        let Some(client) = &mut self.client else {
            return 0;
        };
        let mut handled = 0;
        loop {
            match client.incoming.try_recv() {
                Ok(Ok(incoming)) => {
                    server.handle(incoming);
                    handled += 1;
                }
                Ok(Err((id, error))) => {
                    server
                        .outbox()
                        .send(&jsonrpc::error_response(id.as_ref(), &error));
                    handled += 1;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.disconnect();
                    break;
                }
            }
        }
        if let Some(client) = &self.client
            && (client.closed.load(Ordering::Relaxed) || server.outbox().is_closed())
        {
            self.disconnect();
        }
        handled
    }

    fn disconnect(&mut self) {
        if let Some(client) = self.client.take() {
            let _ = client.stream.shutdown(Shutdown::Both);
        }
    }

    /// Stops listening and removes the file that said where to find it.
    pub fn close(&mut self) {
        self.disconnect();
        let _ = std::fs::remove_file(self.endpoint.project.join(TOKEN_FILE));
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.close();
    }
}

/// Turns a client away with a reason it can read.
///
/// Only the writing half is closed, so what was just written reaches the client before the
/// connection goes; closing both halves at once discards it on some systems.
fn refuse(mut stream: TcpStream, why: &str) {
    let _ = writeln!(
        stream,
        "{}",
        jsonrpc::error_response(None, &RpcError::invalid_request(why))
    );
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
}

/// Connects to a running editor or player and passes bytes between it and this process's
/// stdin and stdout. Returns when either end closes.
///
/// Nothing here reads the protocol: the client at the other end of the pipe and the server
/// at the other end of the socket talk to each other, and this only carries the bytes.
pub fn attach(project: &Path) -> Result<(), String> {
    let endpoint = Endpoint::read(project)?;
    let mut stream = TcpStream::connect(("127.0.0.1", endpoint.port)).map_err(|error| {
        format!(
            "cannot reach the {} on port {}: {error} (is it still running?)",
            endpoint.kind, endpoint.port
        )
    })?;
    writeln!(stream, "{}", endpoint.token)
        .map_err(|error| format!("cannot greet the {}: {error}", endpoint.kind))?;
    stream
        .flush()
        .map_err(|error| format!("cannot greet the {}: {error}", endpoint.kind))?;

    let mut to_client = stream
        .try_clone()
        .map_err(|error| format!("cannot read from the {}: {error}", endpoint.kind))?;
    let reader = std::thread::Builder::new()
        .name("ackee-mcp-attach".into())
        .spawn(move || {
            let mut out = std::io::stdout();
            let mut buffer = [0u8; 8192];
            loop {
                match to_client.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if out.write_all(&buffer[..read]).is_err() || out.flush().is_err() {
                            break;
                        }
                    }
                }
            }
        })
        .map_err(|error| format!("cannot start the relay: {error}"))?;

    let mut stdin = std::io::stdin().lock();
    let mut buffer = [0u8; 8192];
    loop {
        match stdin.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                if stream.write_all(&buffer[..read]).is_err() || stream.flush().is_err() {
                    break;
                }
            }
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
    let _ = reader.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Endpoint, TOKEN_FILE, fresh_token};
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/ackee-test-scratch/mcp-bridge")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".ackee")).unwrap();
        dir
    }

    #[test]
    fn tokens_are_long_and_never_repeat() {
        let first = fresh_token();
        assert_eq!(first.len(), 64);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..100 {
            assert!(seen.insert(fresh_token()), "a token repeated");
        }
    }

    #[test]
    fn the_endpoint_round_trips_through_its_file() {
        let dir = scratch("endpoint");
        let endpoint = Endpoint {
            port: 51234,
            token: "abc123".into(),
            kind: "editor".into(),
            pid: 42,
            project: dir.clone(),
        };
        std::fs::write(dir.join(TOKEN_FILE), endpoint.to_json()).unwrap();
        let read = Endpoint::read(&dir).expect("the file reads back");
        assert_eq!(read.port, 51234);
        assert_eq!(read.token, "abc123");
        assert_eq!(read.kind, "editor");
        assert_eq!(read.pid, 42);
    }

    #[test]
    fn a_missing_or_broken_file_says_what_to_do() {
        let dir = scratch("missing");
        let error = Endpoint::read(&dir).expect_err("no file");
        assert!(error.contains("ackee edit --mcp"), "{error}");

        std::fs::write(dir.join(TOKEN_FILE), "not json").unwrap();
        let error = Endpoint::read(&dir).expect_err("bad file");
        assert!(error.contains("is not JSON"), "{error}");

        std::fs::write(dir.join(TOKEN_FILE), "{\"token\":\"x\"}").unwrap();
        let error = Endpoint::read(&dir).expect_err("no port");
        assert!(error.contains("no `port`"), "{error}");
    }
}
