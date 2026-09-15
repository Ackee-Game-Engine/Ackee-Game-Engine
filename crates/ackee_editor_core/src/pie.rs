//! Networked play in the editor: the scene played by a server and clients in one process.
//!
//! With [`NetPlayMode::ListenServer`] or [`NetPlayMode::DedicatedServer`], pressing Play
//! makes the editor's own world the server (a listen server with a local player, or a
//! dedicated one) and starts [`NetPlaySettings::clients`] more worlds as clients, each
//! with the scene, its own script host running the same gameplay modules, and its own input,
//! connected over the loopback transport under the chosen [`NetworkConditions`]. Every frame
//! runs the server, then each client. [`NetPlayStats`] report what each world sees.

use std::time::Duration;

use ackee_engine::Schedule;
use ackee_engine::ecs::World;
use ackee_engine::net::{LoopbackHub, NetRole, NetworkConditions, PeerId};
use ackee_engine::netplay::{ClientSession, ServerSession};

/// The most clients play-in-editor starts.
pub const MAX_CLIENTS: usize = 4;

/// Who plays when the editor's Play button is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetPlayMode {
    /// One world, no networking.
    #[default]
    Standalone,
    /// The editor's world is a server with a local player, plus clients.
    ListenServer,
    /// The editor's world is a server without a player, plus clients.
    DedicatedServer,
}

impl NetPlayMode {
    pub const ALL: [Self; 3] = [Self::Standalone, Self::ListenServer, Self::DedicatedServer];

    pub fn label(self) -> &'static str {
        match self {
            Self::Standalone => "Standalone",
            Self::ListenServer => "Listen server + clients",
            Self::DedicatedServer => "Dedicated server + clients",
        }
    }

    /// The editor world's role.
    pub fn role(self) -> NetRole {
        match self {
            Self::Standalone => NetRole::Standalone,
            Self::ListenServer => NetRole::ListenServer,
            Self::DedicatedServer => NetRole::DedicatedServer,
        }
    }
}

/// How play-in-editor plays the scene.
#[derive(Debug, Clone, PartialEq)]
pub struct NetPlaySettings {
    pub mode: NetPlayMode,
    /// Client worlds, 1 to [`MAX_CLIENTS`].
    pub clients: usize,
    /// Simulated conditions on every client's link.
    pub conditions: NetworkConditions,
}

impl Default for NetPlaySettings {
    fn default() -> Self {
        Self {
            mode: NetPlayMode::Standalone,
            clients: 2,
            conditions: NetworkConditions::PERFECT,
        }
    }
}

/// A client world in play-in-editor.
pub(crate) struct PlayClient {
    pub(crate) world: World,
    pub(crate) schedule: Schedule,
    pub(crate) label: String,
}

/// A running networked play session.
pub(crate) struct NetPlay {
    /// Keeps the loopback links alive.
    pub(crate) _hub: LoopbackHub,
    pub(crate) clients: Vec<PlayClient>,
    /// The client world that gets keyboard and mouse input; `None` for the editor's world.
    pub(crate) focus: Option<usize>,
}

/// What one world of a networked play session sees, for the stats overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct NetPlayStats {
    pub label: String,
    pub role: NetRole,
    /// A server: running. A client: joined.
    pub connected: bool,
    /// A server: clients joined. A client: 0.
    pub clients: usize,
    /// Round-trip time (a server: the mean over its clients).
    pub rtt: Duration,
    /// Share of packets lost, 0 to 1 (a server: the mean over its clients).
    pub packet_loss: f32,
    /// Kilobits a second sent and received (a server: over all its clients).
    pub kbps_sent: f32,
    pub kbps_received: f32,
    /// A client: mean bytes per snapshot. A server: mean bytes per snapshot it sent.
    pub snapshot_bytes: f32,
    /// A client: predictions the server corrected.
    pub mispredictions: u64,
}

fn kbps(bytes_per_second: f32) -> f32 {
    bytes_per_second * 8.0 / 1000.0
}

/// A server world's stats.
pub(crate) fn server_stats(world: &World, label: &str) -> Option<NetPlayStats> {
    let session = world.resource::<ServerSession>()?;
    let clients = session.session.clients();
    let transport = session.session.transport();
    let peer_stats: Vec<_> = clients.iter().filter_map(|p| transport.stats(*p)).collect();
    let count = peer_stats.len().max(1) as f32;
    Some(NetPlayStats {
        label: label.to_owned(),
        role: world
            .resource::<NetRole>()
            .copied()
            .unwrap_or(NetRole::DedicatedServer),
        connected: true,
        clients: clients.len(),
        rtt: peer_stats
            .iter()
            .map(|s| s.rtt)
            .sum::<Duration>()
            .div_f32(count),
        packet_loss: peer_stats.iter().map(|s| s.packet_loss).sum::<f32>() / count,
        kbps_sent: kbps(peer_stats.iter().map(|s| s.bytes_sent_per_sec).sum()),
        kbps_received: kbps(peer_stats.iter().map(|s| s.bytes_received_per_sec).sum()),
        snapshot_bytes: if session.stats.snapshots == 0 {
            0.0
        } else {
            session.stats.snapshot_bytes as f32 / session.stats.snapshots as f32
        },
        mispredictions: 0,
    })
}

/// A client world's stats.
pub(crate) fn client_stats(world: &World, label: &str) -> Option<NetPlayStats> {
    let session = world.resource::<ClientSession>()?;
    let peer = session.session.transport().stats(PeerId::SERVER);
    Some(NetPlayStats {
        label: label.to_owned(),
        role: NetRole::Client,
        connected: session.session.is_joined(),
        clients: 0,
        rtt: peer.map_or(Duration::ZERO, |s| s.rtt),
        packet_loss: peer.map_or(0.0, |s| s.packet_loss),
        kbps_sent: peer.map_or(0.0, |s| kbps(s.bytes_sent_per_sec)),
        kbps_received: peer.map_or(0.0, |s| kbps(s.bytes_received_per_sec)),
        snapshot_bytes: if session.stats.snapshots == 0 {
            0.0
        } else {
            session.stats.snapshot_bytes as f32 / session.stats.snapshots as f32
        },
        mispredictions: session.prediction_stats.corrections,
    })
}
