//! Transports: how packets get between a server and its clients.
//!
//! [`Transport`] is the one seam the rest of the crate uses. It is message based: a message
//! goes out on a [`Channel`] to a [`PeerId`] and comes out of [`Transport::receive`] on the
//! other side whole, however many packets it took on the wire. On a server the peers are its
//! clients; on a client the only peer is [`PeerId::SERVER`].
//!
//! Implementations:
//! - [`loopback`]: in memory, for tests and play-in-editor. Any number of clients in one
//!   process, each link with its own [`NetworkConditions`] (latency, jitter, loss,
//!   duplicates, reordering) applied to the packets it carries.
//! - [`udp`] (feature `udp`, native only): UDP with connect tokens and encryption in the
//!   style of netcode.io, through renet2's netcode implementation. [`udp::ConditionedSocket`]
//!   applies the same conditions to a real socket.
//!
//! Both build on renet2 for the channels: it slices messages into packets of at most
//! [`PACKET_PAYLOAD_BYTES`], acknowledges, resends and orders them. The trait keeps renet2
//! out of the rest of the engine, so a custom implementation stays possible (ADR 0019).
//! Browser transports (WebTransport, WebSocket) come in Phase 11.
//!
//! [`NetworkConditions`]: conditioned::NetworkConditions

pub mod conditioned;
mod endpoint;
pub mod loopback;
pub mod relay;
#[cfg(feature = "udp")]
pub mod udp;

use std::fmt;
use std::time::Duration;

/// The most bytes one packet takes on the wire: a renet2 packet of at most
/// [`PACKET_PAYLOAD_BYTES`] plus the netcode header and authentication tag. Under the usual
/// 1500-byte path MTU, so packets are not fragmented by the network.
pub const MAX_PACKET_BYTES: usize = 1400;

/// The most message bytes renet2 puts in one packet (its slice size). Bigger messages are
/// sliced into several packets and put back together on the other side.
pub const PACKET_PAYLOAD_BYTES: usize = 1200;

/// The most bytes one message may have. [`Transport::send`] refuses bigger ones with
/// [`SendError::TooLarge`], on every transport, so a peer can never make the other side
/// assemble something huge.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;

const _: () = assert!(PACKET_PAYLOAD_BYTES < MAX_PACKET_BYTES && MAX_PACKET_BYTES <= 1500);

/// Identifies the other end of a connection: on a server one of its clients, on a client the
/// server ([`PeerId::SERVER`]). Client ids are never 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PeerId(pub u64);

impl PeerId {
    /// The server, as seen from a client.
    pub const SERVER: PeerId = PeerId(0);
}

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if *self == Self::SERVER {
            f.write_str("server")
        } else {
            write!(f, "client {}", self.0)
        }
    }
}

/// The delivery guarantee of a message. Each channel is independent: a lost packet on one
/// never holds up another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Channel {
    /// May be lost, duplicated or arrive out of order. For state that is sent again anyway.
    Unreliable = 0,
    /// May be lost; a message older than the newest one already received is dropped, so the
    /// receiver only ever moves forward. For snapshots and input.
    UnreliableSequenced = 1,
    /// Arrives, in any order. For independent events.
    ReliableUnordered = 2,
    /// Arrives, in the order sent. For spawns, despawns and RPCs.
    ReliableOrdered = 3,
}

impl Channel {
    /// Every channel, by id.
    pub const ALL: [Channel; 4] = [
        Channel::Unreliable,
        Channel::UnreliableSequenced,
        Channel::ReliableUnordered,
        Channel::ReliableOrdered,
    ];

    /// Whether messages on this channel are resent until acknowledged.
    pub fn is_reliable(self) -> bool {
        matches!(self, Channel::ReliableUnordered | Channel::ReliableOrdered)
    }

    /// The channel's id on the wire.
    pub fn id(self) -> u8 {
        self as u8
    }

    /// The channel with a given wire id.
    pub fn from_id(id: u8) -> Option<Channel> {
        Self::ALL.get(id as usize).copied()
    }
}

/// Why a connection ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisconnectReason {
    /// This side called [`Transport::disconnect`].
    Local,
    /// The other side disconnected.
    Remote,
    /// No packets arrived from the other side in time.
    TimedOut,
    /// The server refused the connection: full, a bad or expired token, or another protocol.
    Denied,
    /// A malformed packet, or a reliable channel that ran out of memory.
    Protocol(String),
}

impl fmt::Display for DisconnectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DisconnectReason::Local => f.write_str("disconnected locally"),
            DisconnectReason::Remote => f.write_str("disconnected by the other side"),
            DisconnectReason::TimedOut => f.write_str("timed out"),
            DisconnectReason::Denied => f.write_str("connection denied"),
            DisconnectReason::Protocol(what) => write!(f, "protocol error: {what}"),
        }
    }
}

/// A connection came or went. Read them with [`Transport::poll_event`] after every update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportEvent {
    /// A peer is connected: on a server a new client, on a client the server.
    Connected(PeerId),
    /// A peer is gone. Messages it sent before are still readable until the next update.
    Disconnected {
        peer: PeerId,
        reason: DisconnectReason,
    },
}

/// The state of the local end of a transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    /// A client waiting for the server's answer.
    Connecting,
    /// A client that reached the server, or a server that is listening.
    Connected,
    /// Over. A disconnected transport cannot reconnect; make a new one.
    Disconnected,
}

/// Measurements on one connection, smoothed over the last second or so.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PeerStats {
    /// Round-trip time, from packet acknowledgements.
    pub rtt: Duration,
    /// The share of packets that were not acknowledged, 0 to 1.
    pub packet_loss: f32,
    /// Bytes sent to the peer per second.
    pub bytes_sent_per_sec: f32,
    /// Bytes received from the peer per second.
    pub bytes_received_per_sec: f32,
}

/// Why [`Transport::send`] refused a message. Nothing was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendError {
    /// The message has more than [`MAX_MESSAGE_BYTES`] bytes.
    TooLarge { len: usize, max: usize },
    /// The peer is not connected.
    NotConnected(PeerId),
    /// The channel holds as much unacknowledged data as it may. Send it later.
    ChannelFull(Channel),
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SendError::TooLarge { len, max } => {
                write!(f, "message of {len} bytes is over the limit of {max}")
            }
            SendError::NotConnected(peer) => write!(f, "{peer} is not connected"),
            SendError::ChannelFull(channel) => write!(f, "channel {channel:?} is full"),
        }
    }
}

impl std::error::Error for SendError {}

/// Setting up a transport failed.
#[derive(Debug)]
pub enum TransportError {
    /// Binding or configuring a socket.
    Io(std::io::Error),
    /// A connect token could not be made or read.
    Token(String),
    /// A client id of 0 (reserved for the server).
    InvalidClientId,
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransportError::Io(e) => write!(f, "socket error: {e}"),
            TransportError::Token(what) => write!(f, "connect token: {what}"),
            TransportError::InvalidClientId => {
                f.write_str("client id 0 is reserved for the server")
            }
        }
    }
}

impl std::error::Error for TransportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TransportError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for TransportError {
    fn from(e: std::io::Error) -> Self {
        TransportError::Io(e)
    }
}

/// One end of a network link: a server with many peers or a client with one.
///
/// Drive it once per frame: [`update`](Self::update) at the start (it reads the wire and
/// hands messages to the channels), then [`poll_event`](Self::poll_event) and
/// [`receive`](Self::receive), and [`flush`](Self::flush) at the end after
/// [`send`](Self::send) to put the frame's packets on the wire. Time comes from the caller,
/// so tests and play-in-editor can step it.
pub trait Transport: fmt::Debug + Send + Sync {
    /// Advances the transport by `delta` and receives what arrived.
    fn update(&mut self, delta: Duration);

    /// Sends the packets built from everything sent since the last flush.
    fn flush(&mut self);

    /// The next connection event, if any.
    fn poll_event(&mut self) -> Option<TransportEvent>;

    /// The state of this end.
    fn state(&self) -> ConnectionState;

    /// The connected peers: the clients of a server, or the server of a connected client.
    fn peers(&self) -> Vec<PeerId>;

    /// Whether `peer` is connected.
    fn is_connected(&self, peer: PeerId) -> bool;

    /// Queues `message` for `peer` on `channel`. It leaves on the next [`flush`](Self::flush).
    fn send(&mut self, peer: PeerId, channel: Channel, message: &[u8]) -> Result<(), SendError>;

    /// The next message from `peer` on `channel`, or `None` when there is none.
    fn receive(&mut self, peer: PeerId, channel: Channel) -> Option<Vec<u8>>;

    /// Ends the connection with `peer`. On a client, ends the transport's only connection.
    fn disconnect(&mut self, peer: PeerId);

    /// Measurements on the connection with `peer`, or `None` when it is not connected.
    fn stats(&self, peer: PeerId) -> Option<PeerStats>;

    /// Where this server reaches `peer` outside the connection, as a number another machine
    /// could connect to it by: its relay id over a relay. `None` for transports without such
    /// an address (the loopback, UDP's socket addresses) and for unknown peers. A listen
    /// server's host migration plan carries it, so the clients can find the one that takes
    /// over (Phase 61b).
    fn peer_address(&self, _peer: PeerId) -> Option<u64> {
        None
    }
}

impl<T: Transport + ?Sized> Transport for Box<T> {
    fn update(&mut self, delta: Duration) {
        (**self).update(delta);
    }
    fn flush(&mut self) {
        (**self).flush();
    }
    fn poll_event(&mut self) -> Option<TransportEvent> {
        (**self).poll_event()
    }
    fn state(&self) -> ConnectionState {
        (**self).state()
    }
    fn peers(&self) -> Vec<PeerId> {
        (**self).peers()
    }
    fn is_connected(&self, peer: PeerId) -> bool {
        (**self).is_connected(peer)
    }
    fn send(&mut self, peer: PeerId, channel: Channel, message: &[u8]) -> Result<(), SendError> {
        (**self).send(peer, channel, message)
    }
    fn receive(&mut self, peer: PeerId, channel: Channel) -> Option<Vec<u8>> {
        (**self).receive(peer, channel)
    }
    fn disconnect(&mut self, peer: PeerId) {
        (**self).disconnect(peer);
    }
    fn stats(&self, peer: PeerId) -> Option<PeerStats> {
        (**self).stats(peer)
    }
    fn peer_address(&self, peer: PeerId) -> Option<u64> {
        (**self).peer_address(peer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_ids_round_trip() {
        for channel in Channel::ALL {
            assert_eq!(Channel::from_id(channel.id()), Some(channel));
        }
        assert_eq!(Channel::from_id(4), None);
        assert!(Channel::ReliableOrdered.is_reliable());
        assert!(!Channel::UnreliableSequenced.is_reliable());
    }

    #[test]
    fn peer_ids_display() {
        assert_eq!(PeerId::SERVER.to_string(), "server");
        assert_eq!(PeerId(7).to_string(), "client 7");
    }
}
