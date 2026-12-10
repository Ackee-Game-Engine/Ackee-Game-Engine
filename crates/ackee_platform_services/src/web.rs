//! A game's own web server (ADR 0155): a ticket from the store that proves who the player is
//! to it, and HTTPS requests to it, both asked for now and answered later, so a frame never
//! waits on the network.
//!
//! # Tickets
//!
//! [`PlatformServices::request_web_ticket`] asks the store for a ticket for `identity`, the name
//! the server checks it under: Steam's `GetAuthTicketForWebApi`, which the server checks with the
//! Steam Web API's `ISteamUserAuth/AuthenticateUserTicket`. The ticket arrives in a callback
//! ([`PlatformServices::update`] runs them once a frame); [`WebRequests::poll`] says when it is
//! there, and gives it as lowercase hex, the form the Web API takes. Without a store the request
//! fails at once with the reason.
//!
//! # HTTPS
//!
//! [`WebRequests::request_http`] sends a request on a thread of its own (ureq over rustls, with
//! Mozilla's roots from `webpki-roots`: no OpenSSL, nothing of the system's) and
//! [`WebRequests::poll`] says when the answer is in. What it may reach is narrow on purpose:
//!
//! - `https://` anywhere, and `http://` only to `localhost`, `127.0.0.1` or `[::1]`, for a
//!   server a developer runs on their own machine ([`check_url`]);
//! - no redirects: a 3xx comes back as it is, so an `https` request is never led to `http`;
//! - bodies of at most [`MAX_BODY`] (1 MiB) each way, and an answer within [`TIMEOUT`]
//!   (15 seconds) of asking, or the request fails;
//! - at most [`MAX_IN_FLIGHT`] requests at a time.
//!
//! # Requests and their ids
//!
//! Both kinds share one run of ids from 1. A finished request keeps its answer until it is
//! [released](WebRequests::release), so a module whose buffer was too short can read it again;
//! past [`MAX_KEPT`] finished requests the oldest are dropped.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::PlatformServices;

/// The most bytes a request's or an answer's body may have: 1 MiB.
pub const MAX_BODY: usize = 1 << 20;
/// How long a request has from asking to the last byte of its answer.
pub const TIMEOUT: Duration = Duration::from_secs(15);
/// The most requests sent at a time; one more fails at once.
pub const MAX_IN_FLIGHT: usize = 16;
/// The most finished requests kept unreleased; past it the oldest are dropped.
pub const MAX_KEPT: usize = 256;
/// The longest identity a ticket is asked for under.
pub const MAX_IDENTITY: usize = 255;

/// Where a store's ticket for a web server stands ([`PlatformServices::poll_web_ticket`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebTicketState {
    Pending,
    /// The ticket's bytes.
    Ready(Vec<u8>),
    Failed(String),
}

/// An HTTP request a game sends ([`WebRequests::request_http`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpRequest {
    /// `GET`, `POST`, `PUT`, `PATCH`, `DELETE`, `HEAD` or `OPTIONS`, in any case.
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// A server's answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    /// In the order the server sent them; a value that is not UTF-8 is read lossily.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// What a finished request came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebOutcome {
    /// A web ticket, as lowercase hex.
    Ticket(String),
    Response(HttpResponse),
    /// Why it failed.
    Failed(String),
}

/// Where a request stands ([`WebRequests::poll`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebState {
    Pending,
    Done,
    Failed,
    /// No request has the id (never made, released, or dropped past [`MAX_KEPT`]).
    Unknown,
}

/// Bytes as lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        text.push(DIGITS[usize::from(byte >> 4)] as char);
        text.push(DIGITS[usize::from(byte & 15)] as char);
    }
    text
}

/// Whether gameplay may send a request to `url`: `https://` with a host, or `http://` to this
/// machine alone (`localhost`, `127.0.0.1`, `[::1]`, with any port). Why not, when it may not.
pub fn check_url(url: &str) -> Result<(), String> {
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(format!(
            "`{url}` has a space, a control character or a backslash"
        ));
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(format!("`{url}` is not an absolute URL"));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host_of(authority);
    match scheme.to_ascii_lowercase().as_str() {
        "https" if !host.is_empty() => Ok(()),
        "https" => Err(format!("`{url}` has no host")),
        // No user name before the host: `http://localhost@example.com` is example.com.
        "http" if !authority.contains('@') && is_local(host) => Ok(()),
        "http" => Err(format!(
            "`{url}` is plain http to another machine; gameplay sends https, and http only to \
             localhost, 127.0.0.1 or [::1]"
        )),
        other => Err(format!("`{other}` is not https")),
    }
}

/// The host of a URL's authority (`user@host:port`), without its port or user.
fn host_of(authority: &str) -> &str {
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if host.starts_with('[') {
        return host.find(']').map_or(host, |end| &host[..=end]);
    }
    host.split(':').next().unwrap_or_default()
}

fn is_local(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]"
}

/// The methods gameplay may send, upper-cased; why not for another.
pub fn check_method(method: &str) -> Result<String, String> {
    let upper = method.to_ascii_uppercase();
    match upper.as_str() {
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS" => Ok(upper),
        _ => Err(format!("`{method}` is not an HTTP method gameplay sends")),
    }
}

/// Headers written one a line as `Name: value` (blank lines skipped, `\r\n` as well as `\n`).
pub fn parse_header_lines(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut headers = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(format!("the header line `{line}` has no `:`"));
        };
        let name = name.trim();
        if name.is_empty() {
            return Err(format!("the header line `{line}` has no name"));
        }
        headers.push((name.to_owned(), value.trim().to_owned()));
    }
    Ok(headers)
}

/// Headers as `Name: value` lines, each ended by `\n`.
pub fn header_lines(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\n"))
        .collect()
}

/// How long a request may take and how big its answer may be: [`TIMEOUT`] and [`MAX_BODY`],
/// unless a test asks for less.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpLimits {
    pub timeout: Duration,
    pub max_body: usize,
}

impl Default for HttpLimits {
    fn default() -> Self {
        Self {
            timeout: TIMEOUT,
            max_body: MAX_BODY,
        }
    }
}

/// What a request is waiting for.
#[derive(Debug)]
enum Waiting {
    /// The store's ticket, by the store's handle.
    Ticket(u64),
    /// The thread sending it.
    Http {
        /// Where the thread puts its answer: a `Mutex` rather than a channel, so the requests
        /// can live in a world resource, which must be `Sync`.
        answer: Arc<Mutex<Option<Answer>>>,
        deadline: Instant,
    },
}

/// What the sending thread hands back.
type Answer = Result<HttpResponse, String>;

#[derive(Debug)]
enum Entry {
    Waiting(Waiting),
    Finished(WebOutcome),
}

/// The game's web tickets and HTTP requests, by id: kept in [`crate::Services`].
#[derive(Debug)]
pub struct WebRequests {
    last_id: u64,
    entries: BTreeMap<u64, Entry>,
    /// Finished requests, oldest first, for [`MAX_KEPT`].
    finished: Vec<u64>,
    in_flight: Arc<AtomicUsize>,
    limits: HttpLimits,
}

impl Default for WebRequests {
    fn default() -> Self {
        Self::with_limits(HttpLimits::default())
    }
}

impl WebRequests {
    /// Requests under `limits` (tests ask for a shorter time).
    pub fn with_limits(limits: HttpLimits) -> Self {
        Self {
            last_id: 0,
            entries: BTreeMap::new(),
            finished: Vec::new(),
            in_flight: Arc::new(AtomicUsize::new(0)),
            limits,
        }
    }

    fn next_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    fn finish(&mut self, id: u64, outcome: WebOutcome) {
        self.entries.insert(id, Entry::Finished(outcome));
        self.finished.push(id);
        while self.finished.len() > MAX_KEPT {
            let oldest = self.finished.remove(0);
            self.entries.remove(&oldest);
        }
    }

    /// Asks `store` for a ticket for the web server that checks it under `identity`. The id
    /// to poll; a request the store turned down fails at once, with the reason.
    pub fn request_web_ticket(&mut self, store: &mut dyn PlatformServices, identity: &str) -> u64 {
        let id = self.next_id();
        let asked = if identity.is_empty() || identity.len() > MAX_IDENTITY {
            Err(format!(
                "a web ticket's identity is 1 to {MAX_IDENTITY} bytes, not {}",
                identity.len()
            ))
        } else {
            store.request_web_ticket(identity)
        };
        match asked {
            Ok(handle) => {
                self.entries
                    .insert(id, Entry::Waiting(Waiting::Ticket(handle)));
            }
            Err(why) => self.finish(id, WebOutcome::Failed(why)),
        }
        id
    }

    /// Sends `request` on a thread of its own. The id to poll; a request that may not be sent
    /// (see the module's documentation) fails at once, with the reason.
    pub fn request_http(&mut self, request: HttpRequest) -> u64 {
        let id = self.next_id();
        match self.send(request) {
            Ok(waiting) => {
                self.entries.insert(id, Entry::Waiting(waiting));
            }
            Err(why) => self.finish(id, WebOutcome::Failed(why)),
        }
        id
    }

    fn send(&mut self, mut request: HttpRequest) -> Result<Waiting, String> {
        request.method = check_method(&request.method)?;
        check_url(&request.url)?;
        if request.body.len() > MAX_BODY {
            return Err(format!(
                "the request's body is {} bytes, over the {MAX_BODY} a request may send",
                request.body.len()
            ));
        }
        if self.in_flight.load(Ordering::Acquire) >= MAX_IN_FLIGHT {
            return Err(format!(
                "{MAX_IN_FLIGHT} requests are already being sent; wait for one to finish"
            ));
        }
        let answer: Arc<Mutex<Option<Answer>>> = Arc::default();
        let tell = Arc::clone(&answer);
        let limits = self.limits;
        let in_flight = InFlight::enter(&self.in_flight);
        std::thread::Builder::new()
            .name("ackee-http".into())
            .spawn(move || {
                let _in_flight = in_flight;
                let answered = send_now(&request, limits);
                // The game may have gone on without the answer: then nobody reads it.
                if let Ok(mut slot) = tell.lock() {
                    *slot = Some(answered);
                }
            })
            .map_err(|error| format!("could not start a thread to send it: {error}"))?;
        Ok(Waiting::Http {
            answer,
            // A second over the request's own time, for the thread to say it ran out.
            deadline: Instant::now() + limits.timeout + Duration::from_secs(1),
        })
    }

    /// Where request `id` stands, hearing from the store or the sending thread first.
    pub fn poll(&mut self, store: &mut dyn PlatformServices, id: u64) -> WebState {
        let outcome = match self.entries.get(&id) {
            None => return WebState::Unknown,
            Some(Entry::Finished(outcome)) => return state_of(outcome),
            Some(Entry::Waiting(Waiting::Ticket(handle))) => {
                let handle = *handle;
                match store.poll_web_ticket(handle) {
                    WebTicketState::Pending => return WebState::Pending,
                    WebTicketState::Ready(bytes) if bytes.is_empty() => {
                        store.forget_web_ticket(handle);
                        WebOutcome::Failed("the store gave an empty ticket".into())
                    }
                    WebTicketState::Ready(bytes) => {
                        store.forget_web_ticket(handle);
                        WebOutcome::Ticket(hex(&bytes))
                    }
                    WebTicketState::Failed(why) => {
                        store.forget_web_ticket(handle);
                        WebOutcome::Failed(why)
                    }
                }
            }
            Some(Entry::Waiting(Waiting::Http { answer, deadline })) => {
                let take = || answer.lock().ok().and_then(|mut slot| slot.take());
                // The thread writes its answer before it lets go of the slot, so a slot it has
                // let go of is read once more before the thread is taken to have stopped.
                let answered = take().or_else(|| (Arc::strong_count(answer) == 1).then(take)?);
                match answered {
                    Some(Ok(response)) => WebOutcome::Response(response),
                    Some(Err(why)) => WebOutcome::Failed(why),
                    None if Arc::strong_count(answer) == 1 => {
                        WebOutcome::Failed("the thread sending it stopped".into())
                    }
                    None if Instant::now() < *deadline => return WebState::Pending,
                    None => WebOutcome::Failed(format!(
                        "no answer within {} seconds",
                        self.limits.timeout.as_secs_f32()
                    )),
                }
            }
        };
        let state = state_of(&outcome);
        self.finish(id, outcome);
        state
    }

    /// What request `id` came to, once it has finished.
    pub fn outcome(&self, id: u64) -> Option<&WebOutcome> {
        match self.entries.get(&id)? {
            Entry::Finished(outcome) => Some(outcome),
            Entry::Waiting(_) => None,
        }
    }

    /// Forgets request `id`, finished or not (an unfinished one's answer is dropped when it
    /// comes). Whether there was one.
    pub fn release(&mut self, store: &mut dyn PlatformServices, id: u64) -> bool {
        match self.entries.remove(&id) {
            None => false,
            Some(Entry::Waiting(Waiting::Ticket(handle))) => {
                store.forget_web_ticket(handle);
                true
            }
            Some(Entry::Waiting(_)) => true,
            Some(Entry::Finished(_)) => {
                self.finished.retain(|&kept| kept != id);
                true
            }
        }
    }

    /// How many requests are being sent now.
    pub fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::Acquire)
    }
}

// The requests live in `Services`, a world resource.
const _: () = {
    const fn shared<T: Send + Sync>() {}
    shared::<WebRequests>();
};

fn state_of(outcome: &WebOutcome) -> WebState {
    match outcome {
        WebOutcome::Failed(_) => WebState::Failed,
        _ => WebState::Done,
    }
}

/// A request being sent, counted while its thread runs.
struct InFlight(Arc<AtomicUsize>);

impl InFlight {
    fn enter(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(Arc::clone(count))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Sends `request` and waits for its answer: on the sending thread.
#[cfg(not(target_arch = "wasm32"))]
fn send_now(request: &HttpRequest, limits: HttpLimits) -> Result<HttpResponse, String> {
    let https = request
        .url
        .get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(limits.timeout))
        .http_status_as_error(false)
        .max_redirects(0)
        .https_only(https)
        .user_agent("Ackee Engine")
        .build()
        .into();
    let mut builder = ureq::http::Request::builder()
        .method(request.method.as_str())
        .uri(request.url.as_str());
    for (name, value) in &request.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    let built = builder
        .body(request.body.clone())
        .map_err(|error| format!("the request is not one: {error}"))?;
    let mut response = agent.run(built).map_err(|error| match error {
        ureq::Error::Timeout(_) => {
            format!("no answer within {} seconds", limits.timeout.as_secs_f32())
        }
        other => other.to_string(),
    })?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    let body = response
        .body_mut()
        .with_config()
        // One byte over the cap: ureq's limit fails a read once it has reached the limit, even
        // at the end of the body, so a body exactly at the cap is read whole and then checked.
        .limit(limits.max_body as u64 + 1)
        .read_to_vec()
        .map_err(|error| match error {
            ureq::Error::BodyExceedsLimit(_) => format!(
                "the answer's body is over the {} bytes a request may receive",
                limits.max_body
            ),
            ureq::Error::Timeout(_) => {
                format!("no answer within {} seconds", limits.timeout.as_secs_f32())
            }
            other => other.to_string(),
        })?;
    if body.len() > limits.max_body {
        return Err(format!(
            "the answer's body is over the {} bytes a request may receive",
            limits.max_body
        ));
    }
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

#[cfg(target_arch = "wasm32")]
fn send_now(_: &HttpRequest, _: HttpLimits) -> Result<HttpResponse, String> {
    Err("gameplay has no HTTP on the web".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NullServices, RecordingServices};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Polls `id` until it is not pending, for up to ten seconds.
    fn settle(web: &mut WebRequests, store: &mut dyn PlatformServices, id: u64) -> WebState {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            match web.poll(store, id) {
                WebState::Pending if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                state => return state,
            }
        }
    }

    fn failure(web: &WebRequests, id: u64) -> String {
        match web.outcome(id) {
            Some(WebOutcome::Failed(why)) => why.clone(),
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    /// A server on this machine that answers one connection with `answer` (after reading the
    /// request's head), or holds it open and says nothing when `answer` is `None`.
    fn serve_once(answer: Option<Vec<u8>>) -> (String, std::thread::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/v1/login",
            listener.local_addr().unwrap().port()
        );
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut seen = Vec::new();
            let mut buffer = [0u8; 4096];
            while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => seen.extend_from_slice(&buffer[..n]),
                }
            }
            // The body, by its length.
            let head_end = seen
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|p| p + 4);
            if let Some(head_end) = head_end {
                let head = String::from_utf8_lossy(&seen[..head_end]).to_ascii_lowercase();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .and_then(|n| n.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                while seen.len() < head_end + length {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => seen.extend_from_slice(&buffer[..n]),
                    }
                }
            }
            match answer {
                Some(answer) => {
                    let _ = stream.write_all(&answer);
                }
                None => std::thread::sleep(Duration::from_secs(3)),
            }
            seen
        });
        (url, server)
    }

    fn answer(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
        let mut bytes = format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        bytes.extend_from_slice(body);
        bytes
    }

    #[test]
    fn https_goes_anywhere_and_http_only_to_this_machine() {
        for url in [
            "https://stash-production.example.app/v1/login",
            "HTTPS://example.com",
            "https://example.com:8443/path?q=1#f",
            "http://localhost:8080/v1/login",
            "http://LOCALHOST/x",
            "http://127.0.0.1:3000",
            "http://[::1]:3000/",
        ] {
            assert_eq!(check_url(url), Ok(()), "{url}");
        }
        for url in [
            "http://example.com/v1/login",
            "http://localhost.example.com/",
            "http://localhost@example.com/",
            "http://127.0.0.1.example.com/",
            "http://127.0.0.2/",
            "http://[::2]/",
            "ftp://example.com/",
            "file:///etc/passwd",
            "ws://localhost/",
            "example.com",
            "https://",
            "https:///path",
            "https://exa mple.com/",
            "https://example.com/\r\nX: y",
            "http://localhost\\@example.com/",
        ] {
            assert!(check_url(url).is_err(), "{url} should be refused");
        }
    }

    #[test]
    fn methods_and_header_lines() {
        assert_eq!(check_method("post").as_deref(), Ok("POST"));
        assert!(check_method("CONNECT").is_err() && check_method("").is_err());
        let headers =
            parse_header_lines("Authorization: Bearer abc\r\n\nContent-Type:application/json\n")
                .unwrap();
        assert_eq!(
            headers,
            vec![
                ("Authorization".to_owned(), "Bearer abc".to_owned()),
                ("Content-Type".to_owned(), "application/json".to_owned()),
            ]
        );
        assert_eq!(
            header_lines(&headers),
            "Authorization: Bearer abc\nContent-Type: application/json\n"
        );
        assert!(parse_header_lines("no colon").is_err());
        assert!(parse_header_lines(": no name").is_err());
        assert_eq!(parse_header_lines(""), Ok(vec![]));
    }

    #[test]
    fn hex_is_lowercase_and_two_digits_a_byte() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
        assert_eq!(hex(&[]), "");
    }

    #[test]
    fn the_null_store_fails_a_ticket_at_once_with_its_reason() {
        let mut null = NullServices {
            reason: Some("Steam is not running".into()),
        };
        let mut web = WebRequests::default();
        let id = web.request_web_ticket(&mut null, "tzs-stash");
        assert_ne!(id, 0);
        assert_eq!(web.poll(&mut null, id), WebState::Failed);
        assert_eq!(failure(&web, id), "steam unavailable: Steam is not running");
        // Kept until released, then unknown.
        assert_eq!(web.poll(&mut null, id), WebState::Failed);
        assert!(web.release(&mut null, id));
        assert_eq!(web.poll(&mut null, id), WebState::Unknown);
        assert!(!web.release(&mut null, id));
    }

    /// A store whose ticket comes a few polls later, as Steam's callback does.
    #[derive(Debug, Default)]
    struct SlowStore {
        polls_left: u32,
        fail: bool,
        forgotten: Vec<u64>,
        asked: Vec<String>,
    }

    impl PlatformServices for SlowStore {
        fn backend(&self) -> &str {
            "slow"
        }
        fn unlock_achievement(&mut self, _: &str) -> bool {
            false
        }
        fn achievement(&self, _: &str) -> Option<bool> {
            None
        }
        fn clear_achievement(&mut self, _: &str) -> bool {
            false
        }
        fn set_stat(&mut self, _: &str, _: f64) -> bool {
            false
        }
        fn stat(&self, _: &str) -> Option<f64> {
            None
        }
        fn store_stats(&mut self) -> bool {
            false
        }
        fn submit_score(&mut self, _: &str, _: i64) -> bool {
            false
        }
        fn set_presence(&mut self, _: &str, _: &str) -> bool {
            false
        }
        fn clear_presence(&mut self) {}
        fn cloud_write(&mut self, _: &str, _: &[u8]) -> bool {
            false
        }
        fn cloud_read(&self, _: &str) -> Option<Vec<u8>> {
            None
        }
        fn cloud_files(&self) -> Vec<String> {
            Vec::new()
        }
        fn request_web_ticket(&mut self, identity: &str) -> Result<u64, String> {
            self.asked.push(identity.to_owned());
            Ok(77)
        }
        fn poll_web_ticket(&mut self, handle: u64) -> WebTicketState {
            assert_eq!(handle, 77);
            if self.polls_left > 0 {
                self.polls_left -= 1;
                WebTicketState::Pending
            } else if self.fail {
                WebTicketState::Failed("Steam said no (k_EResultFail)".into())
            } else {
                WebTicketState::Ready(vec![0x14, 0x00, 0xab])
            }
        }
        fn forget_web_ticket(&mut self, handle: u64) {
            self.forgotten.push(handle);
        }
    }

    #[test]
    fn a_ticket_is_pending_until_the_store_has_it_then_hex() {
        let mut store = SlowStore {
            polls_left: 2,
            ..SlowStore::default()
        };
        let mut web = WebRequests::default();
        let id = web.request_web_ticket(&mut store, "tzs-stash");
        assert_eq!(store.asked, ["tzs-stash"]);
        assert_eq!(web.poll(&mut store, id), WebState::Pending);
        assert_eq!(web.outcome(id), None);
        assert_eq!(web.poll(&mut store, id), WebState::Pending);
        assert_eq!(web.poll(&mut store, id), WebState::Done);
        assert_eq!(web.outcome(id), Some(&WebOutcome::Ticket("1400ab".into())));
        // The store forgets it once, as soon as it is taken.
        assert_eq!(store.forgotten, [77]);
        assert_eq!(web.poll(&mut store, id), WebState::Done);
        assert_eq!(store.forgotten, [77]);
    }

    #[test]
    fn a_ticket_the_store_fails_says_why_and_one_released_early_is_forgotten() {
        let mut store = SlowStore {
            fail: true,
            ..SlowStore::default()
        };
        let mut web = WebRequests::default();
        let id = web.request_web_ticket(&mut store, "tzs-stash");
        assert_eq!(web.poll(&mut store, id), WebState::Failed);
        assert!(failure(&web, id).contains("k_EResultFail"));

        let mut store = SlowStore {
            polls_left: 5,
            ..SlowStore::default()
        };
        let id = web.request_web_ticket(&mut store, "tzs-stash");
        assert!(web.release(&mut store, id));
        assert_eq!(store.forgotten, [77]);
        assert_eq!(web.poll(&mut store, id), WebState::Unknown);
    }

    #[test]
    fn an_identity_must_be_given_and_short() {
        let mut store = SlowStore::default();
        let mut web = WebRequests::default();
        for identity in [String::new(), "x".repeat(MAX_IDENTITY + 1)] {
            let id = web.request_web_ticket(&mut store, &identity);
            assert_eq!(web.poll(&mut store, id), WebState::Failed);
        }
        assert!(store.asked.is_empty());
    }

    #[test]
    fn the_recording_store_gives_a_stand_in_ticket_only_when_it_gives_tickets() {
        let mut rec = RecordingServices::new(&[]);
        let mut web = WebRequests::default();
        let id = web.request_web_ticket(&mut rec, "tzs-stash");
        assert_eq!(web.poll(&mut rec, id), WebState::Failed);
        rec.tickets = true;
        let id = web.request_web_ticket(&mut rec, "tzs-stash");
        assert_eq!(web.poll(&mut rec, id), WebState::Done);
        let expected =
            hex(format!("recording web ticket tzs-stash {}", rec.player_id()).as_bytes());
        assert_eq!(web.outcome(id), Some(&WebOutcome::Ticket(expected)));
        assert!(rec.calls.iter().any(|call| call == "web ticket tzs-stash"));
    }

    #[test]
    fn ids_are_never_reused_and_unknown_ids_say_so() {
        let mut null = NullServices::default();
        let mut web = WebRequests::default();
        assert_eq!(web.poll(&mut null, 0), WebState::Unknown);
        assert_eq!(web.poll(&mut null, 99), WebState::Unknown);
        let a = web.request_web_ticket(&mut null, "a");
        web.release(&mut null, a);
        let b = web.request_web_ticket(&mut null, "b");
        assert!(a >= 1 && b > a);
    }

    #[test]
    fn only_the_newest_finished_requests_are_kept() {
        let mut null = NullServices::default();
        let mut web = WebRequests::default();
        let first = web.request_web_ticket(&mut null, "x");
        for _ in 0..MAX_KEPT {
            web.request_web_ticket(&mut null, "x");
        }
        assert_eq!(web.poll(&mut null, first), WebState::Unknown);
        assert_eq!(web.poll(&mut null, first + 1), WebState::Failed);
    }

    #[test]
    fn requests_that_may_not_be_sent_fail_at_once() {
        let mut null = NullServices::default();
        let mut web = WebRequests::default();
        let cases = [
            ("GET", "http://example.com/", vec![], "plain http"),
            (
                "CONNECT",
                "https://example.com/",
                vec![],
                "not an HTTP method",
            ),
            (
                "POST",
                "https://example.com/",
                vec![0u8; MAX_BODY + 1],
                "body",
            ),
        ];
        for (method, url, body, why) in cases {
            let id = web.request_http(HttpRequest {
                method: method.into(),
                url: url.into(),
                headers: vec![],
                body,
            });
            assert_eq!(web.poll(&mut null, id), WebState::Failed, "{url}");
            assert!(failure(&web, id).contains(why), "{}", failure(&web, id));
        }
        assert_eq!(web.in_flight(), 0);
    }

    #[test]
    fn a_request_to_this_machine_comes_back_with_its_status_headers_and_body() {
        let (url, server) = serve_once(Some(answer(
            "201 Created",
            "X-Stash: yes\r\n",
            br#"{"token":"t"}"#,
        )));
        let mut null = NullServices::default();
        let mut web = WebRequests::default();
        let id = web.request_http(HttpRequest {
            method: "post".into(),
            url,
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("Authorization".into(), "Bearer abc".into()),
            ],
            body: br#"{"ticket":"1400ab"}"#.to_vec(),
        });
        assert_ne!(web.poll(&mut null, id), WebState::Unknown);
        assert_eq!(settle(&mut web, &mut null, id), WebState::Done);
        let Some(WebOutcome::Response(response)) = web.outcome(id) else {
            panic!("{:?}", web.outcome(id));
        };
        assert_eq!(response.status, 201);
        assert_eq!(response.body, br#"{"token":"t"}"#);
        assert!(
            response
                .headers
                .iter()
                .any(|(name, value)| name.eq_ignore_ascii_case("x-stash") && value == "yes")
        );
        let seen = String::from_utf8(server.join().unwrap()).unwrap();
        assert!(seen.starts_with("POST /v1/login HTTP/1.1\r\n"), "{seen}");
        assert!(
            seen.to_ascii_lowercase()
                .contains("authorization: bearer abc")
        );
        assert!(seen.ends_with(r#"{"ticket":"1400ab"}"#), "{seen}");
        // Its thread has finished.
        let until = Instant::now() + Duration::from_secs(5);
        while web.in_flight() > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(web.in_flight(), 0);
    }

    #[test]
    fn an_error_status_is_an_answer_and_a_redirect_is_not_followed() {
        let mut null = NullServices::default();
        let mut web = WebRequests::default();
        let (url, server) = serve_once(Some(answer("401 Unauthorized", "", b"no")));
        let id = web.request_http(HttpRequest {
            method: "GET".into(),
            url,
            ..HttpRequest::default()
        });
        assert_eq!(settle(&mut web, &mut null, id), WebState::Done);
        assert!(matches!(web.outcome(id), Some(WebOutcome::Response(r)) if r.status == 401));
        server.join().unwrap();

        let (url, server) = serve_once(Some(answer(
            "302 Found",
            "Location: http://example.com/\r\n",
            b"",
        )));
        let id = web.request_http(HttpRequest {
            method: "GET".into(),
            url,
            ..HttpRequest::default()
        });
        assert_eq!(settle(&mut web, &mut null, id), WebState::Done);
        assert!(matches!(web.outcome(id), Some(WebOutcome::Response(r)) if r.status == 302));
        server.join().unwrap();
    }

    #[test]
    fn an_answer_over_the_cap_fails_and_one_at_it_does_not() {
        let mut null = NullServices::default();
        let mut web = WebRequests::with_limits(HttpLimits {
            timeout: Duration::from_secs(10),
            max_body: 1000,
        });
        let (url, server) = serve_once(Some(answer("200 OK", "", &[b'a'; 1000])));
        let id = web.request_http(HttpRequest {
            method: "GET".into(),
            url,
            ..HttpRequest::default()
        });
        assert_eq!(settle(&mut web, &mut null, id), WebState::Done);
        server.join().unwrap();

        let (url, server) = serve_once(Some(answer("200 OK", "", &[b'a'; 1001])));
        let id = web.request_http(HttpRequest {
            method: "GET".into(),
            url,
            ..HttpRequest::default()
        });
        assert_eq!(settle(&mut web, &mut null, id), WebState::Failed);
        assert!(
            failure(&web, id).contains("1000 bytes"),
            "{}",
            failure(&web, id)
        );
        server.join().unwrap();
    }

    #[test]
    fn a_server_that_says_nothing_times_out() {
        let mut null = NullServices::default();
        let mut web = WebRequests::with_limits(HttpLimits {
            timeout: Duration::from_millis(300),
            max_body: MAX_BODY,
        });
        let (url, server) = serve_once(None);
        let started = Instant::now();
        let id = web.request_http(HttpRequest {
            method: "GET".into(),
            url,
            ..HttpRequest::default()
        });
        // Asking never waits.
        assert!(started.elapsed() < Duration::from_millis(250));
        assert_eq!(settle(&mut web, &mut null, id), WebState::Failed);
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(
            failure(&web, id).contains("no answer within"),
            "{}",
            failure(&web, id)
        );
        server.join().unwrap();
    }

    #[test]
    fn the_limits_are_fifteen_seconds_and_one_mebibyte() {
        assert_eq!(HttpLimits::default().timeout, Duration::from_secs(15));
        assert_eq!(HttpLimits::default().max_body, 1024 * 1024);
    }
}
