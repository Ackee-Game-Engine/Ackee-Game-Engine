//! Hooks for fleet managers (Phase 88b): telling the one that started this server when it is
//! ready, that it is still alive, how many players it has, and that it is going.
//!
//! **Agones** (`--fleet agones`, or `[server] fleet = "agones"`): its SDK sidecar's REST
//! gateway on the loopback, at `AGONES_SDK_HTTP_PORT` (9358 unless set). The server says
//! `POST /ready` once it listens, `POST /health` every two seconds, `PUT /metadata/label` with
//! `players` whenever the count changes, and `POST /shutdown` when it stops; it reads
//! `GET /gameserver` now and then to learn when it has been allocated to a match. Every call
//! is made from a thread of its own, so a slow sidecar never holds up a tick.
//!
//! Other managers (a systemd unit, Kubernetes without Agones, a hosting provider's own) use the
//! status endpoint instead, which needs no hook.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// The Agones SDK sidecar's port when `AGONES_SDK_HTTP_PORT` is not set.
pub const AGONES_DEFAULT_PORT: u16 = 9358;
/// How often an Agones server says it is healthy.
pub const HEALTH_INTERVAL: Duration = Duration::from_secs(2);
/// How often an Agones server asks whether it has been allocated.
pub const ALLOCATION_POLL: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(2);

/// Which fleet manager started this server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FleetKind {
    None,
    /// Agones, with its SDK sidecar at this address.
    Agones(SocketAddr),
}

impl FleetKind {
    /// `--fleet`'s value: `none` or `agones`.
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "none" => Ok(Self::None),
            "agones" => {
                let port = std::env::var("AGONES_SDK_HTTP_PORT")
                    .ok()
                    .and_then(|p| p.parse().ok())
                    .unwrap_or(AGONES_DEFAULT_PORT);
                Ok(Self::Agones(SocketAddr::from(([127, 0, 0, 1], port))))
            }
            other => Err(format!("--fleet expects `agones` or `none`, got `{other}`")),
        }
    }
}

enum Command {
    Ready,
    Players(usize),
    Shutdown,
}

/// What the fleet manager said back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FleetNews {
    /// The server has been given to a match.
    Allocated,
}

/// A connection to the fleet manager, or none.
#[derive(Debug)]
pub struct Fleet {
    commands: Option<Sender<Command>>,
    news: Option<Receiver<FleetNews>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Fleet {
    pub fn start(kind: &FleetKind) -> Self {
        match kind {
            FleetKind::None => Self {
                commands: None,
                news: None,
                thread: None,
            },
            FleetKind::Agones(sidecar) => {
                let (commands, receive) = mpsc::channel();
                let (tell, news) = mpsc::channel();
                let sidecar = *sidecar;
                let thread = std::thread::Builder::new()
                    .name("ackee-fleet".into())
                    .spawn(move || agones(sidecar, &receive, &tell))
                    .ok();
                Self {
                    commands: Some(commands),
                    news: Some(news),
                    thread,
                }
            }
        }
    }

    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }

    /// The server listens and takes players.
    pub fn ready(&self) {
        self.send(Command::Ready);
    }

    /// The player count changed.
    pub fn players(&self, count: usize) {
        self.send(Command::Players(count));
    }

    /// What the manager has said since the last call.
    pub fn news(&self) -> Vec<FleetNews> {
        self.news
            .as_ref()
            .map(|news| news.try_iter().collect())
            .unwrap_or_default()
    }

    /// The server is going: says so, and waits (briefly) for it to be said.
    pub fn shutdown(mut self) {
        self.send(Command::Shutdown);
        self.commands = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// An HTTP request to the sidecar, answered with its status code and body.
fn request(
    sidecar: SocketAddr,
    method: &str,
    path: &str,
    body: &str,
) -> Result<(u16, String), String> {
    let mut stream =
        TcpStream::connect_timeout(&sidecar, TIMEOUT).map_err(|e| format!("{sidecar}: {e}"))?;
    let _ = stream.set_read_timeout(Some(TIMEOUT));
    let _ = stream.set_write_timeout(Some(TIMEOUT));
    let message = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(message.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut answer = Vec::new();
    stream
        .take(64 * 1024)
        .read_to_end(&mut answer)
        .map_err(|e| e.to_string())?;
    let answer = String::from_utf8_lossy(&answer);
    let code = answer
        .split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| "the sidecar's answer is not HTTP".to_string())?;
    let body = answer
        .split_once("\r\n\r\n")
        .map_or("", |(_, body)| body)
        .to_owned();
    Ok((code, body))
}

fn call(sidecar: SocketAddr, method: &str, path: &str, body: &str) {
    match request(sidecar, method, path, body) {
        Ok((code, _)) if (200..300).contains(&code) => {}
        Ok((code, body)) => {
            ackee_engine::core::log::warn!(code, %body, path, "the Agones sidecar refused a call");
        }
        Err(error) => {
            ackee_engine::core::log::warn!(%error, path, "could not reach the Agones sidecar");
        }
    }
}

/// The Agones loop: commands as they come, health on the interval, allocation now and then.
fn agones(sidecar: SocketAddr, commands: &Receiver<Command>, news: &Sender<FleetNews>) {
    let mut ready = false;
    let mut allocated = false;
    let mut last_health = Instant::now() - HEALTH_INTERVAL;
    let mut last_poll = Instant::now();
    let mut players = None;
    loop {
        if ready && last_health.elapsed() >= HEALTH_INTERVAL {
            call(sidecar, "POST", "/health", "{}");
            last_health = Instant::now();
        }
        if ready && !allocated && last_poll.elapsed() >= ALLOCATION_POLL {
            last_poll = Instant::now();
            if let Ok((200, body)) = request(sidecar, "GET", "/gameserver", "")
                && body.contains("\"Allocated\"")
            {
                allocated = true;
                let _ = news.send(FleetNews::Allocated);
            }
        }
        match commands.recv_timeout(Duration::from_millis(250)) {
            Ok(Command::Ready) => {
                call(sidecar, "POST", "/ready", "{}");
                ready = true;
                call(sidecar, "POST", "/health", "{}");
                last_health = Instant::now();
            }
            Ok(Command::Players(count)) => {
                if players != Some(count) {
                    players = Some(count);
                    call(
                        sidecar,
                        "PUT",
                        "/metadata/label",
                        &format!("{{\"key\":\"players\",\"value\":\"{count}\"}}"),
                    );
                }
            }
            Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                call(sidecar, "POST", "/shutdown", "{}");
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A stand-in for the Agones sidecar: records each call's method, path and body, and says
    /// the server is allocated once asked twice.
    fn sidecar() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();
        std::thread::spawn(move || {
            let mut asked = 0;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut text = Vec::new();
                let mut buffer = [0u8; 2048];
                // Headers, then the body its length says.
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
                let body = s.split_once("\r\n\r\n").map_or("", |(_, b)| b);
                let mut parts = line.split(' ');
                let call = format!(
                    "{} {} {body}",
                    parts.next().unwrap_or(""),
                    parts.next().unwrap_or("")
                );
                let answer = if call.starts_with("GET /gameserver") {
                    asked += 1;
                    match asked {
                        1 => "{\"status\":{\"state\":\"Ready\"}}",
                        _ => "{\"status\":{\"state\":\"Allocated\"}}",
                    }
                } else {
                    "{}"
                };
                seen.lock().unwrap().push(call);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{answer}",
                    answer.len()
                );
            }
        });
        (address, calls)
    }

    #[test]
    fn agones_hears_ready_health_players_and_shutdown() {
        let (address, calls) = sidecar();
        let fleet = Fleet::start(&FleetKind::Agones(address));
        fleet.ready();
        fleet.players(0);
        fleet.players(2);
        fleet.players(2);
        std::thread::sleep(Duration::from_millis(600));
        fleet.shutdown();
        let calls = calls.lock().unwrap().clone();
        assert_eq!(calls[0], "POST /ready {}");
        assert_eq!(calls[1], "POST /health {}");
        let labels: Vec<&String> = calls.iter().filter(|c| c.starts_with("PUT")).collect();
        assert_eq!(
            labels,
            [
                "PUT /metadata/label {\"key\":\"players\",\"value\":\"0\"}",
                "PUT /metadata/label {\"key\":\"players\",\"value\":\"2\"}"
            ],
            "once a change"
        );
        assert_eq!(calls.last().unwrap(), "POST /shutdown {}");
    }

    #[test]
    fn fleet_names_parse() {
        assert_eq!(FleetKind::parse("none"), Ok(FleetKind::None));
        assert!(matches!(
            FleetKind::parse("agones"),
            Ok(FleetKind::Agones(_))
        ));
        assert!(FleetKind::parse("gamelift").is_err());
        // No manager: every call is nothing.
        let fleet = Fleet::start(&FleetKind::None);
        fleet.ready();
        fleet.players(3);
        assert!(fleet.news().is_empty());
        fleet.shutdown();
    }
}
