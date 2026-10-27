//! The status endpoint (Phase 88b): a small HTTP server on its own port that fleet managers,
//! load balancers and people ask how the server is doing.
//!
//! - `GET /healthz`: 200 while the process runs its loop (liveness).
//! - `GET /readyz`: 200 once the server listens and until it drains, 503 otherwise
//!   (readiness: whether new players should be sent here).
//! - `GET /status`: the state, players, tick and tick time as JSON.
//! - `GET /metrics`: the same as Prometheus text.
//!
//! It answers one request a connection, each read and written with a short timeout, on a
//! thread of its own, so a slow or hostile caller never touches the tick. It only reads: there
//! is nothing on it that changes the server. Bind it to a private address (the default is the
//! loopback) unless something outside the machine must reach it.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Ticks of history the tick-time figures cover: ten seconds at 60 ticks a second.
pub const TICK_WINDOW: usize = 600;
/// The longest request line and headers read before the request is refused.
const MAX_REQUEST_BYTES: usize = 8 * 1024;
/// How long a caller has to send its request, and to take the answer.
const IO_TIMEOUT: Duration = Duration::from_secs(2);

/// Where the server is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerState {
    /// Loading the game; not listening yet.
    Starting,
    /// Listening, and taking players.
    Ready,
    /// A fleet manager gave this server to a match (Agones' `Allocated`).
    Allocated,
    /// Asked to stop: finishing up, taking no new players.
    Draining,
}

impl ServerState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Allocated => "allocated",
            Self::Draining => "draining",
        }
    }

    /// Whether new players should be sent here.
    pub fn takes_players(self) -> bool {
        matches!(self, Self::Ready | Self::Allocated)
    }
}

/// What the endpoint reports, updated by the server's loop.
#[derive(Debug, Clone)]
pub struct ServerStatus {
    pub game: String,
    pub build: Option<String>,
    pub state: ServerState,
    pub players: usize,
    pub max_players: u32,
    pub tick: u64,
    pub tick_rate: u32,
    /// The game's UDP address.
    pub address: Option<SocketAddr>,
    pub protocol: u32,
    pub uptime_secs: f64,
    /// The last [`TICK_WINDOW`] ticks' simulation times, in milliseconds.
    tick_ms: Vec<f64>,
    next: usize,
}

/// The tick-time figures over the window, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TickTimes {
    pub mean: f64,
    pub p99: f64,
    pub max: f64,
    /// The tick's whole budget: one step at the tick rate.
    pub budget: f64,
}

impl ServerStatus {
    pub fn new(game: &str, max_players: u32, tick_rate: u32) -> Self {
        Self {
            game: game.to_owned(),
            build: None,
            state: ServerState::Starting,
            players: 0,
            max_players,
            tick: 0,
            tick_rate,
            address: None,
            protocol: ackee_engine::net::PROTOCOL_VERSION,
            uptime_secs: 0.0,
            tick_ms: Vec::with_capacity(TICK_WINDOW),
            next: 0,
        }
    }

    /// Records how long a tick's simulation took.
    pub fn record_tick(&mut self, took: Duration) {
        let ms = took.as_secs_f64() * 1000.0;
        if self.tick_ms.len() < TICK_WINDOW {
            self.tick_ms.push(ms);
        } else {
            self.tick_ms[self.next] = ms;
        }
        self.next = (self.next + 1) % TICK_WINDOW;
    }

    pub fn tick_times(&self) -> TickTimes {
        let budget = 1000.0 / f64::from(self.tick_rate.max(1));
        if self.tick_ms.is_empty() {
            return TickTimes {
                budget,
                ..TickTimes::default()
            };
        }
        let mut sorted = self.tick_ms.clone();
        sorted.sort_by(f64::total_cmp);
        let p99 = sorted[((sorted.len() as f64 * 0.99).ceil() as usize).clamp(1, sorted.len()) - 1];
        TickTimes {
            mean: sorted.iter().sum::<f64>() / sorted.len() as f64,
            p99,
            max: sorted[sorted.len() - 1],
            budget,
        }
    }

    /// `/status`'s answer.
    pub fn to_json(&self) -> String {
        let times = self.tick_times();
        let text = |value: &str| {
            let mut out = String::with_capacity(value.len() + 2);
            out.push('"');
            for c in value.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        };
        let fps = |ms: f64| if ms > 0.0 { 1000.0 / ms } else { 0.0 };
        format!(
            "{{\"game\":{},\"build\":{},\"state\":\"{}\",\"players\":{},\"max_players\":{},\
             \"tick\":{},\"tick_rate\":{},\"address\":{},\"protocol\":{},\"uptime_secs\":{:.1},\
             \"tick_ms\":{{\"mean\":{:.3},\"p99\":{:.3},\"max\":{:.3},\"budget\":{:.3}}},\
             \"tick_fps\":{{\"mean\":{:.1},\"p99\":{:.1}}}}}",
            text(&self.game),
            self.build
                .as_deref()
                .map_or_else(|| "null".to_owned(), text),
            self.state.name(),
            self.players,
            self.max_players,
            self.tick,
            self.tick_rate,
            self.address
                .map_or_else(|| "null".to_owned(), |a| text(&a.to_string())),
            self.protocol,
            self.uptime_secs,
            times.mean,
            times.p99,
            times.max,
            times.budget,
            fps(times.mean),
            fps(times.p99),
        )
    }

    /// `/metrics`'s answer, in Prometheus' text format.
    pub fn to_metrics(&self) -> String {
        let times = self.tick_times();
        let state = |s: ServerState| u8::from(self.state == s);
        format!(
            "# HELP ackee_server_players Players connected.\n\
             # TYPE ackee_server_players gauge\n\
             ackee_server_players {}\n\
             # HELP ackee_server_max_players Players the server takes.\n\
             # TYPE ackee_server_max_players gauge\n\
             ackee_server_max_players {}\n\
             # HELP ackee_server_tick The simulation tick.\n\
             # TYPE ackee_server_tick counter\n\
             ackee_server_tick {}\n\
             # HELP ackee_server_tick_ms Simulation time a tick over the last {} ticks.\n\
             # TYPE ackee_server_tick_ms gauge\n\
             ackee_server_tick_ms{{stat=\"mean\"}} {:.4}\n\
             ackee_server_tick_ms{{stat=\"p99\"}} {:.4}\n\
             ackee_server_tick_ms{{stat=\"max\"}} {:.4}\n\
             ackee_server_tick_ms{{stat=\"budget\"}} {:.4}\n\
             # HELP ackee_server_state The server's state.\n\
             # TYPE ackee_server_state gauge\n\
             ackee_server_state{{state=\"starting\"}} {}\n\
             ackee_server_state{{state=\"ready\"}} {}\n\
             ackee_server_state{{state=\"allocated\"}} {}\n\
             ackee_server_state{{state=\"draining\"}} {}\n\
             # HELP ackee_server_uptime_seconds Seconds since the server started.\n\
             # TYPE ackee_server_uptime_seconds gauge\n\
             ackee_server_uptime_seconds {:.1}\n",
            self.players,
            self.max_players,
            self.tick,
            TICK_WINDOW,
            times.mean,
            times.p99,
            times.max,
            times.budget,
            state(ServerState::Starting),
            state(ServerState::Ready),
            state(ServerState::Allocated),
            state(ServerState::Draining),
            self.uptime_secs,
        )
    }
}

/// The status a loop shares with its endpoint.
pub type SharedStatus = Arc<Mutex<ServerStatus>>;

/// A running endpoint; dropping it stops it.
#[derive(Debug)]
pub struct StatusEndpoint {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl StatusEndpoint {
    /// Listens on `bind` and answers from `status`.
    pub fn start(bind: SocketAddr, status: SharedStatus) -> Result<Self, String> {
        let listener = TcpListener::bind(bind)
            .map_err(|e| format!("cannot listen for status on {bind}: {e}"))?;
        let address = listener.local_addr().map_err(|e| e.to_string())?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("status endpoint: {e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::Builder::new()
            .name("ackee-status".into())
            .spawn(move || {
                while !stopping.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => answer(stream, &status),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(20)),
                    }
                }
            })
            .map_err(|e| format!("status endpoint: {e}"))?;
        Ok(Self {
            address,
            stop,
            thread: Some(thread),
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for StatusEndpoint {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The method and path of an HTTP request, from its first bytes; `None` until the request
/// line and headers are complete, or when they are not HTTP.
fn parse_request(bytes: &[u8]) -> Option<Result<(String, String), ()>> {
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&bytes[..end]).ok();
    let line = head.and_then(|h| h.lines().next());
    let mut parts = line.map(|l| l.split(' ')).into_iter().flatten();
    match (parts.next(), parts.next(), parts.next()) {
        (Some(method), Some(path), Some(version)) if version.starts_with("HTTP/1.") => {
            Some(Ok((method.to_owned(), path.to_owned())))
        }
        _ => Some(Err(())),
    }
}

/// The status, content type and body for a request.
pub fn route(method: &str, path: &str, status: &ServerStatus) -> (u16, &'static str, String) {
    let path = path.split('?').next().unwrap_or(path);
    if method != "GET" && method != "HEAD" {
        return (405, "text/plain", "only GET\n".into());
    }
    match path {
        "/healthz" => (200, "text/plain", "ok\n".into()),
        "/readyz" => match status.state.takes_players() {
            true => (200, "text/plain", format!("{}\n", status.state.name())),
            false => (503, "text/plain", format!("{}\n", status.state.name())),
        },
        "/status" => (200, "application/json", status.to_json()),
        "/metrics" => (200, "text/plain; version=0.0.4", status.to_metrics()),
        _ => (404, "text/plain", "not found\n".into()),
    }
}

fn answer(mut stream: TcpStream, status: &SharedStatus) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let mut request = Vec::new();
    let mut buffer = [0u8; 1024];
    let parsed = loop {
        if let Some(parsed) = parse_request(&request) {
            break parsed;
        }
        if request.len() >= MAX_REQUEST_BYTES {
            break Err(());
        }
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(n) => request.extend_from_slice(&buffer[..n]),
        }
    };
    let (code, kind, body) = match parsed {
        Ok((method, path)) => {
            let status = status.lock().unwrap_or_else(|e| e.into_inner());
            let (code, kind, body) = route(&method, &path, &status);
            (
                code,
                kind,
                if method == "HEAD" {
                    String::new()
                } else {
                    body
                },
            )
        }
        Err(()) => (400, "text/plain", "bad request\n".into()),
    };
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Service Unavailable",
    };
    let response = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

/// `--probe`: asks the endpoint at `address` for `/healthz`, for a container's health check
/// (the slim image has no `curl`).
pub fn probe(address: &str) -> Result<(), String> {
    let address: SocketAddr = address
        .parse()
        .map_err(|_| format!("`{address}` is not an address like 127.0.0.1:7778"))?;
    let mut stream =
        TcpStream::connect_timeout(&address, IO_TIMEOUT).map_err(|e| format!("{address}: {e}"))?;
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .map_err(|e| e.to_string())?;
    let mut answer = String::new();
    let _ = stream.take(4096).read_to_string(&mut answer);
    match answer.starts_with("HTTP/1.1 200") {
        true => Ok(()),
        false => Err(answer.lines().next().unwrap_or("no answer").to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> ServerStatus {
        let mut status = ServerStatus::new("arena \"one\"", 64, 60);
        status.players = 3;
        status.tick = 1200;
        status.state = ServerState::Ready;
        for ms in 1..=100 {
            status.record_tick(Duration::from_secs_f64(
                f64::from(ms) / 100.0 / 1000.0 * 2.0,
            ));
        }
        status
    }

    #[test]
    fn tick_times_are_a_mean_a_percentile_and_a_worst() {
        let times = status().tick_times();
        assert!((times.mean - 1.01).abs() < 1e-9, "{}", times.mean);
        assert!((times.p99 - 1.98).abs() < 1e-9, "{}", times.p99);
        assert!((times.max - 2.0).abs() < 1e-9);
        assert!((times.budget - 16.666_666).abs() < 1e-3);
        // The window keeps the newest ticks.
        let mut status = status();
        for _ in 0..TICK_WINDOW {
            status.record_tick(Duration::from_millis(3));
        }
        assert_eq!(status.tick_times().max, 3.0);
    }

    #[test]
    fn requests_are_routed_and_bad_ones_refused() {
        let mut status = status();
        assert_eq!(route("GET", "/healthz", &status).0, 200);
        assert_eq!(route("GET", "/readyz", &status).0, 200);
        status.state = ServerState::Draining;
        assert_eq!(route("GET", "/readyz", &status).0, 503);
        assert_eq!(
            route("GET", "/healthz", &status).0,
            200,
            "alive while draining"
        );
        assert_eq!(route("POST", "/status", &status).0, 405);
        assert_eq!(route("GET", "/nothing", &status).0, 404);
        let (code, kind, body) = route("GET", "/status?pretty", &status);
        assert_eq!((code, kind), (200, "application/json"));
        assert!(body.contains("\"players\":3"), "{body}");
        assert!(body.contains("\"state\":\"draining\""), "{body}");
        assert!(body.contains("\"game\":\"arena \\\"one\\\"\""), "{body}");
        let metrics = route("GET", "/metrics", &status).2;
        assert!(metrics.contains("ackee_server_players 3\n"), "{metrics}");
        assert!(metrics.contains("ackee_server_state{state=\"draining\"} 1\n"));

        assert_eq!(parse_request(b"GET /status HTTP/1.1\r\nHost: x"), None);
        assert_eq!(
            parse_request(b"GET /status HTTP/1.1\r\nHost: x\r\n\r\n"),
            Some(Ok(("GET".into(), "/status".into())))
        );
        assert_eq!(
            parse_request(b"\x16\x03\x01 nonsense\r\n\r\n"),
            Some(Err(()))
        );
    }

    #[test]
    fn the_endpoint_answers_over_tcp() {
        let shared: SharedStatus = Arc::new(Mutex::new(status()));
        let endpoint =
            StatusEndpoint::start("127.0.0.1:0".parse().unwrap(), shared.clone()).unwrap();
        let get = |path: &str| {
            let mut stream = TcpStream::connect(endpoint.address()).unwrap();
            write!(stream, "GET {path} HTTP/1.1\r\nHost: test\r\n\r\n").unwrap();
            let mut text = String::new();
            stream.read_to_string(&mut text).unwrap();
            text
        };
        assert!(get("/healthz").starts_with("HTTP/1.1 200 OK\r\n"));
        shared.lock().unwrap().players = 9;
        let answer = get("/status");
        assert!(
            answer.contains("Content-Type: application/json"),
            "{answer}"
        );
        assert!(answer.contains("\"players\":9"), "{answer}");
        // Garbage gets a 400, and the endpoint carries on.
        let mut stream = TcpStream::connect(endpoint.address()).unwrap();
        stream.write_all(b"\x00\x01\x02\r\n\r\n").unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        assert!(text.starts_with("HTTP/1.1 400"), "{text}");
        assert!(get("/readyz").starts_with("HTTP/1.1 200"));
    }
}
