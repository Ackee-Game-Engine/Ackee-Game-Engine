//! The profiler's stream (Phase 47d): a running player serves its frames on localhost, and the
//! editor's Profiler attaches to it, instead of reading a trace only after the run.
//!
//! The player starts a [`ProfileServer`] with `--profile-port`. It listens on `127.0.0.1` only,
//! serves one client at a time, and is off in a packaged build unless the project's
//! `[debug] profile_stream` switch is on. Frames reach it through
//! [`ackee_core::profile::set_frame_sink`], [`profile::SINK_LAG`] frames late so a frame's GPU
//! timings are in it, and go to the client as they come; with no client they are dropped.
//!
//! The framing is text, one message per frame, each line ending in `\n`:
//!
//! ```text
//! ACKP 1                                   once, on connecting: the protocol and its version
//! thread <id> <name>                       once per named thread, after the greeting
//! frame <index> <start ns> <duration ns>   then the frame's scopes:
//! scope <thread> <depth> <start ns> <duration ns> <name>
//! end
//! ```
//!
//! Times are on the player's profiler clock ([`profile::now`]), as the trace file's are.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use ackee_core::profile::{self, FrameRecord, ScopeRecord};

/// The greeting a server starts every connection with.
pub const GREETING: &str = "ACKP 1";

/// How often the server looks for a client, a frame and being told to stop.
const POLL: Duration = Duration::from_millis(10);

/// A player's profiler stream on localhost.
#[derive(Debug)]
pub struct ProfileServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    /// Whether a client is attached now.
    attached: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ProfileServer {
    /// Listens on `127.0.0.1:port` (0 for any free port) and turns the profiler on.
    pub fn start(port: u16) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", port))
            .map_err(|e| format!("cannot serve the profiler on port {port}: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let address = listener.local_addr().map_err(|e| e.to_string())?;
        let (sender, frames) = channel();
        profile::set_enabled(true);
        profile::set_frame_sink(Some(sender));
        let stop = Arc::new(AtomicBool::new(false));
        let attached = Arc::new(AtomicBool::new(false));
        let thread = {
            let (stop, attached) = (Arc::clone(&stop), Arc::clone(&attached));
            std::thread::Builder::new()
                .name("ackee profile stream".into())
                .spawn(move || serve(&listener, &frames, &stop, &attached))
                .map_err(|e| e.to_string())?
        };
        Ok(Self {
            address,
            stop,
            attached,
            thread: Some(thread),
        })
    }

    /// Waits up to `timeout` for a client, so a run can be profiled from its first frame
    /// (`--profile-wait`). Whether one attached.
    pub fn wait_for_client(&self, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        while !self.attached.load(Ordering::Relaxed) {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(POLL);
        }
        true
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Sends what is held back, then stops serving.
    pub fn stop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        profile::flush_frame_sink();
        profile::set_frame_sink(None);
        self.stop.store(true, Ordering::Relaxed);
        let _ = thread.join();
    }
}

impl Drop for ProfileServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn serve(
    listener: &TcpListener,
    frames: &Receiver<FrameRecord>,
    stop: &AtomicBool,
    attached: &AtomicBool,
) {
    let mut client: Option<TcpStream> = None;
    loop {
        attached.store(client.is_some(), Ordering::Relaxed);
        if client.is_none() {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_nodelay(true);
                    client = greet(stream).ok();
                    attached.store(client.is_some(), Ordering::Relaxed);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => {}
            }
        }
        match frames.recv_timeout(POLL) {
            Ok(frame) => {
                if let Some(stream) = client.as_mut()
                    && stream.write_all(encode_frame(&frame).as_bytes()).is_err()
                {
                    client = None;
                }
            }
            // Hung up: the server stopped and everything sent is through.
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
            }
        }
    }
    if let Some(mut stream) = client {
        let _ = stream.flush();
    }
}

fn greet(mut stream: TcpStream) -> std::io::Result<TcpStream> {
    let mut text = format!("{GREETING}\n");
    for (id, name) in profile::thread_names() {
        text += &format!("thread {id} {}\n", one_line(&name));
    }
    stream.write_all(text.as_bytes())?;
    Ok(stream)
}

fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

/// One frame's message.
pub fn encode_frame(frame: &FrameRecord) -> String {
    let mut text = format!(
        "frame {} {} {}\n",
        frame.index,
        frame.start.as_nanos(),
        frame.duration.as_nanos()
    );
    for scope in &frame.scopes {
        text += &format!(
            "scope {} {} {} {} {}\n",
            scope.thread,
            scope.depth,
            scope.start.as_nanos(),
            scope.duration.as_nanos(),
            one_line(&scope.name)
        );
    }
    text += "end\n";
    text
}

/// The editor's end: frames from a player's stream, kept as the profiler keeps its own.
#[derive(Debug)]
pub struct ProfileClient {
    address: SocketAddr,
    shared: Arc<Mutex<ClientState>>,
}

#[derive(Debug, Default)]
struct ClientState {
    frames: VecDeque<FrameRecord>,
    threads: Vec<(u64, String)>,
    connected: bool,
    error: Option<String>,
}

/// How many frames a client keeps.
const CLIENT_FRAMES: usize = 300;

impl ProfileClient {
    /// Connects to a player's stream on `127.0.0.1:port`.
    pub fn connect(port: u16) -> Result<Self, String> {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
            .map_err(|e| format!("no player is serving its profiler on port {port}: {e}"))?;
        let mut reader = BufReader::new(stream);
        let mut greeting = String::new();
        reader
            .read_line(&mut greeting)
            .map_err(|e| format!("port {port}: {e}"))?;
        if greeting.trim_end() != GREETING {
            return Err(format!(
                "port {port} is not a profiler stream (it said {:?})",
                greeting.trim_end()
            ));
        }
        let shared = Arc::new(Mutex::new(ClientState {
            connected: true,
            ..Default::default()
        }));
        {
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("ackee profile client".into())
                .spawn(move || read_stream(reader, &shared))
                .map_err(|e| e.to_string())?;
        }
        Ok(Self { address, shared })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The frames received, oldest first.
    pub fn frames(&self) -> Vec<FrameRecord> {
        self.state().frames.iter().cloned().collect()
    }

    /// The player's thread names.
    pub fn thread_names(&self) -> Vec<(u64, String)> {
        self.state().threads.clone()
    }

    /// Whether the player is still sending; the error that ended it, if one did.
    pub fn connected(&self) -> Result<bool, String> {
        let state = self.state();
        match &state.error {
            Some(error) => Err(error.clone()),
            None => Ok(state.connected),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, ClientState> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn read_stream(mut reader: BufReader<TcpStream>, shared: &Mutex<ClientState>) {
    let mut frame: Option<FrameRecord> = None;
    let mut line = String::new();
    let result = loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break Ok(()),
            Ok(_) => {}
            Err(e) => break Err(e.to_string()),
        }
        match parse_line(line.trim_end_matches('\n'), &mut frame) {
            Ok(Some(Parsed::Thread(id, name))) => {
                shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .threads
                    .push((id, name));
            }
            Ok(Some(Parsed::Frame(done))) => {
                let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                if state.frames.len() == CLIENT_FRAMES {
                    state.frames.pop_front();
                }
                state.frames.push_back(done);
            }
            Ok(None) => {}
            Err(error) => break Err(error),
        }
    };
    let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
    state.connected = false;
    state.error = result.err();
}

enum Parsed {
    Thread(u64, String),
    Frame(FrameRecord),
}

fn parse_line(line: &str, frame: &mut Option<FrameRecord>) -> Result<Option<Parsed>, String> {
    let bad = || format!("a line the profiler stream does not have: {line:?}");
    let number = |text: Option<&str>| -> Result<u64, String> {
        text.and_then(|t| t.parse().ok()).ok_or_else(bad)
    };
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    match word {
        "thread" => {
            let (id, name) = rest.split_once(' ').ok_or_else(bad)?;
            Ok(Some(Parsed::Thread(number(Some(id))?, name.to_owned())))
        }
        "frame" => {
            let mut parts = rest.split(' ');
            *frame = Some(FrameRecord {
                index: number(parts.next())?,
                start: Duration::from_nanos(number(parts.next())?),
                duration: Duration::from_nanos(number(parts.next())?),
                scopes: Vec::new(),
            });
            Ok(None)
        }
        "scope" => {
            let mut parts = rest.splitn(5, ' ');
            let thread = number(parts.next())?;
            let depth = number(parts.next())? as u32;
            let start = Duration::from_nanos(number(parts.next())?);
            let duration = Duration::from_nanos(number(parts.next())?);
            let name = parts.next().ok_or_else(bad)?.to_owned();
            frame.as_mut().ok_or_else(bad)?.scopes.push(ScopeRecord {
                name: Cow::Owned(name),
                thread,
                start,
                duration,
                depth,
            });
            Ok(None)
        }
        "end" => Ok(Some(Parsed::Frame(frame.take().ok_or_else(bad)?))),
        _ => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_reads_back_as_it_was_sent() {
        let sent = FrameRecord {
            index: 7,
            start: Duration::from_nanos(1_234_567),
            duration: Duration::from_micros(16_600),
            scopes: vec![ScopeRecord {
                name: Cow::Borrowed("physics step"),
                thread: 2,
                start: Duration::from_nanos(1_300_000),
                duration: Duration::from_nanos(250_001),
                depth: 1,
            }],
        };
        let mut frame = None;
        let mut received = None;
        for line in encode_frame(&sent).lines() {
            if let Some(Parsed::Frame(done)) = parse_line(line, &mut frame).unwrap() {
                received = Some(done);
            }
        }
        assert_eq!(received.unwrap(), sent);
        assert!(parse_line("garbage 1", &mut None).is_err());
    }
}
