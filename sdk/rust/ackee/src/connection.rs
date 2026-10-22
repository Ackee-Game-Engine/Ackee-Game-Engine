//! Staying connected (ABI 1.42, Phase 61): voice chat in networked play, and what happened to
//! the connections this frame.
//!
//! **Voice.** Each player's microphone is sent while they talk ([`TalkMode::VoiceActivity`]),
//! while push-to-talk is held, or never; the server forwards it to the others, and each machine
//! plays it from where the speaker's character stands when a range is set
//! ([`Context::voice_set_range`]). Muting a player stops the server sending them here. The
//! microphone itself opens only when the project's `[net] voice_chat` is on. Voices are not
//! part of the simulation: nothing here is in a replay or a report.
//!
//! **Connections.** A client that drops keeps its seat on the server for the rejoin grace and
//! comes back under a new id ([`ConnectionEvent::Rejoined`]); when a listen server's host
//! leaves, the client with the lowest id takes over ([`ConnectionEvent::BecameHost`]) and the
//! others go to it ([`ConnectionEvent::HostLeft`]).
//!
//! Players are named by client id; the listen server's own player is [`crate::NetOwner`]'s
//! server, 0. On an engine older than 1.42 nobody talks and nothing happens to connections.

use ackee_script_api::*;

use crate::Context;

/// When the microphone sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TalkMode {
    /// While the voice is louder than a threshold, and a moment after.
    #[default]
    VoiceActivity,
    /// While push-to-talk is held.
    PushToTalk,
    /// Never.
    Off,
}

impl TalkMode {
    fn code(self) -> u32 {
        match self {
            TalkMode::VoiceActivity => ACKEE_TALK_VOICE_ACTIVITY,
            TalkMode::PushToTalk => ACKEE_TALK_PUSH_TO_TALK,
            TalkMode::Off => ACKEE_TALK_OFF,
        }
    }
}

/// Something that happened to a connection this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionEvent {
    /// On a server: a client's connection dropped; its seat is kept for it to rejoin.
    Away(u32),
    /// A client came back to its seat under a new id: on a server any, on a client itself.
    Rejoined { old: u32, new: u32 },
    /// On a client: the server was lost, and it is trying to get back.
    Lost,
    /// On a client: the listen server's host left; it is going to the client taking over.
    HostLeft { successor: u32 },
    /// The listen server's host left and this machine took over.
    BecameHost,
}

impl ConnectionEvent {
    fn from_raw(raw: AckeeConnectionEvent) -> Option<Self> {
        Some(match raw.kind {
            ACKEE_CONNECTION_AWAY => ConnectionEvent::Away(raw.client),
            ACKEE_CONNECTION_REJOINED => ConnectionEvent::Rejoined {
                old: raw.client,
                new: raw.new_client,
            },
            ACKEE_CONNECTION_LOST => ConnectionEvent::Lost,
            ACKEE_CONNECTION_HOST_LEFT => ConnectionEvent::HostLeft {
                successor: raw.client,
            },
            ACKEE_CONNECTION_BECAME_HOST => ConnectionEvent::BecameHost,
            _ => return None,
        })
    }
}

impl Context<'_> {
    /// Whether the engine has voice chat and the connection's events (ABI 1.42).
    pub fn has_staying_connected(&self) -> bool {
        self.api().abi_minor >= ACKEE_STAYING_CONNECTED_MINOR
    }

    /// When this machine's microphone sends.
    pub fn voice_set_mode(&mut self, mode: TalkMode) {
        if self.has_staying_connected() {
            // SAFETY: a plain call.
            unsafe { (self.api().voice_set_mode)(self.raw.host, mode.code()) };
        }
    }

    /// Holds or lets go of push-to-talk.
    pub fn voice_set_push_to_talk(&mut self, held: bool) {
        if self.has_staying_connected() {
            // SAFETY: a plain call.
            unsafe { (self.api().voice_set_push_to_talk)(self.raw.host, held) };
        }
    }

    /// Mutes this machine's microphone: nothing is sent.
    pub fn voice_set_muted(&mut self, muted: bool) {
        if self.has_staying_connected() {
            // SAFETY: a plain call.
            unsafe { (self.api().voice_set_muted)(self.raw.host, muted) };
        }
    }

    /// Mutes or unmutes another player here: the server stops sending their voice.
    pub fn voice_mute_player(&mut self, client: u32, muted: bool) {
        if self.has_staying_connected() {
            // SAFETY: a plain call.
            unsafe { (self.api().voice_mute_player)(self.raw.host, client, muted) };
        }
    }

    /// Another player's volume here, 0 to 2.
    pub fn voice_set_volume(&mut self, client: u32, volume: f32) {
        if self.has_staying_connected() {
            // SAFETY: a plain call.
            unsafe { (self.api().voice_set_volume)(self.raw.host, client, volume) };
        }
    }

    /// Proximity voice: players heard only within `metres` of their character, fading with
    /// distance; `None`, everyone everywhere at full volume.
    pub fn voice_set_range(&mut self, metres: Option<f32>) {
        if self.has_staying_connected() {
            // SAFETY: a plain call.
            unsafe { (self.api().voice_set_range)(self.raw.host, metres.unwrap_or(0.0)) };
        }
    }

    /// Whether a player was heard in the last quarter of a second.
    pub fn voice_talking(&self, client: u32) -> bool {
        // SAFETY: a plain call.
        self.has_staying_connected() && unsafe { (self.api().voice_talking)(self.raw.host, client) }
    }

    /// Whether this machine's microphone is sending.
    pub fn voice_sending(&self) -> bool {
        // SAFETY: a plain call.
        self.has_staying_connected() && unsafe { (self.api().voice_sending)(self.raw.host) }
    }

    /// What happened to the connections this frame.
    pub fn connection_events(&self) -> Vec<ConnectionEvent> {
        if !self.has_staying_connected() {
            return Vec::new();
        }
        let mut raw = [AckeeConnectionEvent::default(); 16];
        // SAFETY: `raw` has room for its length.
        let count = unsafe {
            (self.api().net_connection_events)(self.raw.host, raw.as_mut_ptr(), raw.len() as u32)
        } as usize;
        let mut events = raw[..count.min(raw.len())].to_vec();
        if count > raw.len() {
            events = vec![AckeeConnectionEvent::default(); count];
            // SAFETY: `events` has room for `count`.
            let again = unsafe {
                (self.api().net_connection_events)(self.raw.host, events.as_mut_ptr(), count as u32)
            } as usize;
            events.truncate(again.min(count));
        }
        events
            .into_iter()
            .filter_map(ConnectionEvent::from_raw)
            .collect()
    }

    /// On a client: whether it lost the server and is trying to get back.
    pub fn net_reconnecting(&self) -> bool {
        // SAFETY: a plain call.
        self.has_staying_connected() && unsafe { (self.api().net_reconnecting)(self.raw.host) }
    }
}

impl Context<'_> {
    /// Whether the engine switches host migration from gameplay (ABI 1.49).
    pub fn has_host_migration(&self) -> bool {
        self.api().abi_minor >= ACKEE_HOST_MIGRATION_MINOR
    }

    /// Switches host migration (`[net] host_migration`) for the relay sessions joined from now
    /// on, and for the running relay client session where it can come back (joined with a
    /// rejoin grace). The setting is kept either way; whether a running session took it. False
    /// on an older engine, which keeps the project's setting.
    pub fn net_set_host_migration(&mut self, on: bool) -> bool {
        // SAFETY: a plain call.
        self.has_host_migration()
            && unsafe { (self.api().net_set_host_migration)(self.raw.host, on) }
    }

    /// Whether host migration is on for relay sessions; false on an older engine.
    pub fn net_host_migration(&self) -> bool {
        // SAFETY: a plain call.
        self.has_host_migration() && unsafe { (self.api().net_host_migration)(self.raw.host) }
    }
}
