//! Joining a server, hosting and leaving (ABI 1.57, ADR 0158): what a game's own menu does in
//! place of `--connect` and `--listen`.
//!
//! ```ignore
//! if self.join_pressed && !ctx.net_connect(&self.address, None) {
//!     self.message = "That is not an address".into();
//! }
//! match ctx.net_state() {
//!     NetState::Connecting => self.message = "Connecting...".into(),
//!     NetState::Travelling => self.bar = ctx.scene_change_progress().unwrap_or(1.0),
//!     NetState::Offline => self.message = ctx.net_refusal().unwrap_or_default(),
//!     _ => {}
//! }
//! ```
//!
//! A client is taken to the scene the server is in, so the menu's scripts end with the menu. When
//! the game is over, whoever ended it, the machine is on its own again in the world as it is;
//! [`Context::net_refusal`] says why and the game loads its menu.

use ackee_script_api::*;

use crate::Context;
use crate::text::read_text;

/// Where this machine stands with a server ([`Context::net_state`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NetState {
    /// On its own.
    #[default]
    Offline,
    /// Looking a server up, reaching it, or waiting for its welcome.
    Connecting,
    /// Let in, and loading the scene the server is in.
    Travelling,
    /// In the server's game.
    Joined,
    /// Cut off from the server and trying to get back.
    Reconnecting,
    /// Serving others.
    Hosting,
}

impl NetState {
    fn from_code(code: u32) -> Self {
        match code {
            ACKEE_NET_STATE_CONNECTING => Self::Connecting,
            ACKEE_NET_STATE_TRAVELLING => Self::Travelling,
            ACKEE_NET_STATE_JOINED => Self::Joined,
            ACKEE_NET_STATE_RECONNECTING => Self::Reconnecting,
            ACKEE_NET_STATE_HOSTING => Self::Hosting,
            _ => Self::Offline,
        }
    }
}

/// Joining, hosting and leaving (ABI 1.57).
impl Context<'_> {
    /// Whether gameplay can join a server by itself (ABI 1.57).
    pub fn has_net_join(&self) -> bool {
        self.api().abi_minor >= ACKEE_NET_JOIN_MINOR
    }

    /// Joins the server at `address`: `host`, `host:port` or `[ipv6]:port`, with the project's
    /// `[net]` port where none is named. `token` is the connect token a host or a backend gave this
    /// player (`ackt1_...`), which every server takes but an open one. The session starts at the
    /// end of the frame and takes this machine to the server's scene. False, starting nothing, for
    /// an address or a token that is not one, on a server, and on an engine older than 1.57.
    pub fn net_connect(&mut self, address: &str, token: Option<&str>) -> bool {
        if !self.has_net_join() {
            return false;
        }
        let (token, length) = token.map_or((std::ptr::null(), 0), |t| (t.as_ptr(), t.len()));
        host_call!(
            self,
            net_connect,
            address.as_ptr().cast(),
            address.len(),
            token.cast(),
            length
        )
    }

    /// Leaves the server, or stops hosting, at the end of the frame, before a scene asked for in
    /// the same frame is loaded: `ctx.net_disconnect(); ctx.scene_change("menu.level.ron");`.
    /// The world stays as it is and is this machine's own. Whether there was anything to leave.
    pub fn net_disconnect(&mut self) -> bool {
        self.has_net_join() && host_call!(self, net_disconnect)
    }

    /// Hosts the scene this machine is in on UDP `port` (0 for the project's `[net]` port) and plays
    /// in it, from the end of the frame. Players need a connect token
    /// ([`Context::net_issue_token`], or a backend's), unless `open` lets in anyone who can reach
    /// the port, which is for a game among friends on one network and is said so in the log. False,
    /// starting nothing, in a session, for a port that is not one, and on an engine older than
    /// 1.57; a port that cannot be had is in [`Context::net_refusal`].
    pub fn net_listen(&mut self, port: u16, open: bool) -> bool {
        self.has_net_join() && host_call!(self, net_listen, u32::from(port), open)
    }

    /// Where this machine stands with a server; [`NetState::Offline`] on an engine older than
    /// 1.57.
    pub fn net_state(&self) -> NetState {
        if !self.has_net_join() {
            return NetState::Offline;
        }
        NetState::from_code(host_call!(self, net_state))
    }

    /// A connect token for player `subject` (any number the game knows players by) to join the
    /// server this machine runs: good for one connection within `seconds`, as text to send them.
    /// `None` without a server, and on an open one, which needs none.
    pub fn net_issue_token(&mut self, subject: u64, seconds: u32) -> Option<String> {
        if !self.has_net_join() {
            return None;
        }
        let token = read_text(|buffer| {
            host_call!(
                self,
                net_token_issue,
                subject,
                seconds,
                buffer.as_mut_ptr().cast(),
                buffer.len()
            )
        });
        (!token.is_empty()).then_some(token)
    }
}
