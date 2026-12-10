//! A game's own web server (ABI 1.56, ADR 0155): signing in to it with Steam, talking to it over
//! HTTPS, and a host trusting its co-op clients by their Steam ids. Nothing here waits: each
//! request is asked for once and polled each frame until it is not [`pending`](WebTicket::Pending).
//!
//! ```ignore
//! // Sign in: a ticket from Steam, which the server checks with the Steam Web API.
//! self.ticket = ctx.steam_web_ticket_request("tzs-stash");
//! // ...each frame:
//! match ctx.steam_web_ticket_poll(self.ticket) {
//!     WebTicket::Pending => {}
//!     WebTicket::Ready(hex) => {
//!         let body = format!(r#"{{"ticket":"{hex}"}}"#);
//!         self.login = ctx.http_request(
//!             "POST",
//!             "https://stash.example.app/v1/login",
//!             &[("Content-Type", "application/json")],
//!             body.as_bytes(),
//!         );
//!     }
//!     WebTicket::Failed(why) => ackee::log::warn(&why),
//! }
//! // ...and each frame after that:
//! if let HttpPoll::Done(response) = ctx.http_poll(self.login) {
//!     // response.status, response.headers, response.body
//! }
//! ```
//!
//! What a request may reach is narrow: `https://` anywhere and `http://` only to `localhost`,
//! `127.0.0.1` or `[::1]`; no redirects; bodies of at most 1 MiB each way; and the whole answer
//! within 15 seconds of asking. A poll that answers [`Ready`](WebTicket::Ready),
//! [`Done`](HttpPoll::Done) or `Failed` hands the request back to the engine, so its id is no
//! longer known after that; [`Context::web_release`] drops one still pending.

use ackee_script_api::*;

use crate::Context;
use crate::text::read_text;

/// A web ticket or HTTP request asked for: what to poll. `RequestId(0)` is a request that was
/// refused outright (a parallel tick, an engine older than 1.56); it polls as failed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RequestId(pub u64);

/// Where a web ticket stands ([`Context::steam_web_ticket_poll`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebTicket {
    Pending,
    /// The ticket, as lowercase hex: what the Steam Web API's
    /// `ISteamUserAuth/AuthenticateUserTicket` takes.
    Ready(String),
    /// Why there is none (no Steam, Steam said no, an unknown id).
    Failed(String),
}

/// A server's answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    /// In the order the server sent them.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The first header named `name`, whatever its case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The body as text (lossily, where it is not UTF-8).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Where an HTTP request stands ([`Context::http_poll`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpPoll {
    Pending,
    /// The server answered, with whatever status: a 401 is an answer too.
    Done(HttpResponse),
    /// No answer: why (the URL refused, no connection, a timeout, a body over 1 MiB, an unknown
    /// id).
    Failed(String),
}

/// Headers as the engine takes and gives them: `Name: value` lines.
fn header_text(headers: &[(&str, &str)]) -> String {
    headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\n"))
        .collect()
}

fn parse_headers(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect()
}

/// What an older engine answers.
const TOO_OLD: &str = "the engine is older than ABI 1.56 and has no web requests";

/// A game's own web server (ABI 1.56).
impl Context<'_> {
    /// Whether the engine has web tickets, HTTP requests and clients' Steam ids (ABI 1.56).
    pub fn has_web(&self) -> bool {
        self.api().abi_minor >= ACKEE_WEB_MINOR
    }

    /// Asks Steam for a ticket for the game's own web server, which checks it under
    /// `identity` (Steam's `GetAuthTicketForWebApi`). Poll it with
    /// [`steam_web_ticket_poll`](Self::steam_web_ticket_poll); without Steam it fails with the
    /// reason.
    pub fn steam_web_ticket_request(&mut self, identity: &str) -> RequestId {
        if !self.has_web() {
            return RequestId(0);
        }
        RequestId(host_call!(
            self,
            steam_web_ticket_request,
            identity.as_ptr().cast(),
            identity.len()
        ))
    }

    /// Where a web ticket stands. `Ready` and `Failed` hand the request back to the engine.
    pub fn steam_web_ticket_poll(&mut self, id: RequestId) -> WebTicket {
        match self.web_state(id) {
            Err(why) => WebTicket::Failed(why),
            Ok(ACKEE_WEB_PENDING) => WebTicket::Pending,
            Ok(state) => {
                let text = self.web_text(id);
                self.web_release(id);
                match state {
                    ACKEE_WEB_DONE => WebTicket::Ready(text),
                    _ => WebTicket::Failed(text),
                }
            }
        }
    }

    /// Sends an HTTP request off the game's thread: `method` (`GET`, `POST`, `PUT`, `PATCH`,
    /// `DELETE`, `HEAD`, `OPTIONS`) to `url` (`https://`, or `http://` to this machine), with
    /// `headers` and `body` (empty for none). Poll it with [`http_poll`](Self::http_poll); one
    /// that may not be sent fails with the reason.
    pub fn http_request(
        &mut self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> RequestId {
        if !self.has_web() {
            return RequestId(0);
        }
        let headers = header_text(headers);
        RequestId(host_call!(
            self,
            http_request,
            method.as_ptr().cast(),
            method.len(),
            url.as_ptr().cast(),
            url.len(),
            headers.as_ptr().cast(),
            headers.len(),
            body.as_ptr().cast(),
            body.len()
        ))
    }

    /// Where an HTTP request stands. `Done` and `Failed` hand the request back to the engine.
    pub fn http_poll(&mut self, id: RequestId) -> HttpPoll {
        match self.web_state(id) {
            Err(why) => HttpPoll::Failed(why),
            Ok(ACKEE_WEB_PENDING) => HttpPoll::Pending,
            Ok(ACKEE_WEB_DONE) => {
                let status = host_call!(self, web_status, id.0);
                let headers = read_text(|buffer| {
                    host_call!(
                        self,
                        web_headers,
                        id.0,
                        buffer.as_mut_ptr().cast(),
                        buffer.len()
                    )
                });
                let body = self.web_bytes(id);
                self.web_release(id);
                HttpPoll::Done(HttpResponse {
                    status: u16::try_from(status).unwrap_or(0),
                    headers: parse_headers(&headers),
                    body,
                })
            }
            Ok(_) => {
                let why = self.web_text(id);
                self.web_release(id);
                HttpPoll::Failed(why)
            }
        }
    }

    /// Forgets a request still pending (its answer is dropped when it comes). Whether the
    /// engine had it.
    pub fn web_release(&mut self, id: RequestId) -> bool {
        self.has_web() && id.0 != 0 && host_call!(self, web_release, id.0)
    }

    /// The Steam id of connected client `client`, on the host: from the Steam relay's
    /// connection, which Steam authenticated, never from anything the client sent. `None` for a
    /// client not joined, on a client, over the loopback or UDP, and on an older engine.
    pub fn net_client_steam_id(&self, client: u32) -> Option<u64> {
        if !self.has_web() {
            return None;
        }
        let id = host_call!(self, net_client_steam_id, client);
        (id != 0).then_some(id)
    }

    /// The engine's `ACKEE_WEB_*` for `id`, or why it is not a request it knows.
    fn web_state(&mut self, id: RequestId) -> Result<u32, String> {
        if !self.has_web() {
            return Err(TOO_OLD.into());
        }
        if id.0 == 0 {
            return Err("the request was refused when it was asked for".into());
        }
        match host_call!(self, web_poll, id.0) {
            ACKEE_WEB_UNKNOWN => Err(format!(
                "no request {} (already taken, released, or never made)",
                id.0
            )),
            state => Ok(state),
        }
    }

    fn web_text(&self, id: RequestId) -> String {
        String::from_utf8_lossy(&self.web_bytes(id)).into_owned()
    }

    fn web_bytes(&self, id: RequestId) -> Vec<u8> {
        let length = host_call!(self, web_text, id.0, std::ptr::null_mut(), 0);
        let mut buffer = vec![0u8; length];
        let written = host_call!(
            self,
            web_text,
            id.0,
            buffer.as_mut_ptr().cast(),
            buffer.len()
        );
        buffer.truncate(written.min(length));
        buffer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_go_as_lines_and_come_back_as_pairs() {
        let text = header_text(&[("Authorization", "Bearer abc"), ("X-Raid", "7")]);
        assert_eq!(text, "Authorization: Bearer abc\nX-Raid: 7\n");
        assert_eq!(
            parse_headers(&text),
            vec![
                ("Authorization".to_owned(), "Bearer abc".to_owned()),
                ("X-Raid".to_owned(), "7".to_owned())
            ]
        );
        let response = HttpResponse {
            status: 200,
            headers: parse_headers("content-type: application/json\n"),
            body: b"{}".to_vec(),
        };
        assert_eq!(response.header("Content-Type"), Some("application/json"));
        assert_eq!(response.text(), "{}");
    }
}
