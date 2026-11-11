//! The renet2 message layer shared by the loopback and UDP transports: channel
//! configuration, the sequenced channel, and the bookkeeping around a `RenetServer` or
//! `RenetClient` that turns their state into [`TransportEvent`]s.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use ackee_core::trace::Direction;
use renet2::{ChannelConfig, ConnectionConfig, RenetClient, RenetServer, SendType, ServerEvent};

use super::{
    Channel, ConnectionState, DisconnectReason, MAX_MESSAGE_BYTES, PeerId, PeerStats, SendError,
    TransportEvent,
};

/// How long a reliable message waits for an acknowledgement before it is sent again.
const RESEND: Duration = Duration::from_millis(300);
/// Unacknowledged bytes an unreliable channel holds before dropping new messages.
const UNRELIABLE_MEMORY: usize = 256 * 1024;
/// Unacknowledged bytes a reliable channel holds before the connection is dropped.
const RELIABLE_MEMORY: usize = 4 * 1024 * 1024;

/// Files a message in the trace while one records (Phase 85a); an atomic load otherwise.
fn trace_message(direction: Direction, peer: u64, channel: Channel, bytes: usize) {
    ackee_core::trace::net_message(direction, peer, channel.id(), bytes);
}

fn channel_config(channel: Channel) -> ChannelConfig {
    let (max_memory_usage_bytes, send_type) = match channel {
        Channel::Unreliable | Channel::UnreliableSequenced => (
            UNRELIABLE_MEMORY,
            SendType::Unreliable {
                ordered_reliable_substrate: false,
            },
        ),
        Channel::ReliableUnordered => (
            RELIABLE_MEMORY,
            SendType::ReliableUnordered {
                resend_time: RESEND,
            },
        ),
        Channel::ReliableOrdered => (
            RELIABLE_MEMORY,
            SendType::ReliableOrdered {
                resend_time: RESEND,
            },
        ),
    };
    ChannelConfig {
        channel_id: channel.id(),
        max_memory_usage_bytes,
        send_type,
    }
}

/// The four channels, in the order they get packet space: the reliable ones first (they are
/// small and would be resent anyway), then the sequenced state, then the rest.
pub(crate) fn connection_config() -> ConnectionConfig {
    ConnectionConfig::from_shared_channels(vec![
        channel_config(Channel::ReliableOrdered),
        channel_config(Channel::ReliableUnordered),
        channel_config(Channel::UnreliableSequenced),
        channel_config(Channel::Unreliable),
    ])
}

/// Sequence numbers for [`Channel::UnreliableSequenced`] in one direction: every message
/// carries one, and the receiver drops any that is not newer than the last it accepted.
#[derive(Debug, Default, Clone)]
pub(crate) struct Sequence {
    next_out: u32,
    last_in: Option<u32>,
}

impl Sequence {
    pub fn wrap(&mut self, message: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(4 + message.len());
        bytes.extend_from_slice(&self.next_out.to_le_bytes());
        bytes.extend_from_slice(message);
        self.next_out = self.next_out.wrapping_add(1);
        bytes
    }

    pub fn accept(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        let header = bytes.get(..4)?;
        let sequence = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let newer = match self.last_in {
            None => true,
            Some(last) => (sequence.wrapping_sub(last) as i32) > 0,
        };
        if !newer {
            return None;
        }
        self.last_in = Some(sequence);
        Some(bytes[4..].to_vec())
    }
}

pub(crate) fn check_size(message: &[u8]) -> Result<(), SendError> {
    if message.len() > MAX_MESSAGE_BYTES {
        return Err(SendError::TooLarge {
            len: message.len(),
            max: MAX_MESSAGE_BYTES,
        });
    }
    Ok(())
}

fn stats(rtt: f64, packet_loss: f64, sent: f64, received: f64) -> PeerStats {
    PeerStats {
        rtt: Duration::from_secs_f64(rtt.max(0.0)),
        packet_loss: packet_loss as f32,
        bytes_sent_per_sec: sent as f32,
        bytes_received_per_sec: received as f32,
    }
}

/// renet2's reason for a disconnect, as seen from a server or a client.
pub(crate) fn map_reason(reason: renet2::DisconnectReason, is_server: bool) -> DisconnectReason {
    use renet2::DisconnectReason as R;
    match reason {
        R::Transport => DisconnectReason::Remote,
        R::DisconnectedByClient if is_server => DisconnectReason::Remote,
        R::DisconnectedByClient => DisconnectReason::Local,
        R::DisconnectedByServer if is_server => DisconnectReason::Local,
        R::DisconnectedByServer => DisconnectReason::Remote,
        other => DisconnectReason::Protocol(other.to_string()),
    }
}

/// A `RenetServer` plus per-client sequence numbers and the event queue.
#[derive(Debug)]
pub(crate) struct ServerCore {
    pub server: RenetServer,
    sequences: HashMap<u64, Sequence>,
    events: VecDeque<TransportEvent>,
    /// Clients dropped for silence, whose disconnect is reported as timed out.
    timed_out: std::collections::HashSet<u64>,
}

impl ServerCore {
    pub fn new() -> Self {
        Self {
            server: RenetServer::new(connection_config()),
            sequences: HashMap::new(),
            events: VecDeque::new(),
            timed_out: Default::default(),
        }
    }

    /// Drops a client nothing has been heard from in too long.
    pub fn time_out(&mut self, client_id: u64) {
        self.timed_out.insert(client_id);
        self.server.remove_connection(client_id);
    }

    pub fn send(
        &mut self,
        peer: PeerId,
        channel: Channel,
        message: &[u8],
    ) -> Result<(), SendError> {
        check_size(message)?;
        if !self.server.is_connected(peer.0) {
            return Err(SendError::NotConnected(peer));
        }
        let bytes = if channel == Channel::UnreliableSequenced {
            self.sequences.entry(peer.0).or_default().wrap(message)
        } else {
            message.to_vec()
        };
        if !self
            .server
            .can_send_message(peer.0, channel.id(), bytes.len())
        {
            return Err(SendError::ChannelFull(channel));
        }
        trace_message(Direction::Sent, peer.0, channel, bytes.len());
        self.server.send_message(peer.0, channel.id(), bytes);
        Ok(())
    }

    pub fn receive(&mut self, peer: PeerId, channel: Channel) -> Option<Vec<u8>> {
        loop {
            let bytes = self.server.receive_message(peer.0, channel.id())?;
            if channel != Channel::UnreliableSequenced {
                trace_message(Direction::Received, peer.0, channel, bytes.len());
                return Some(bytes.to_vec());
            }
            if let Some(message) = self.sequences.entry(peer.0).or_default().accept(&bytes) {
                trace_message(Direction::Received, peer.0, channel, message.len());
                return Some(message);
            }
        }
    }

    /// Moves renet2's connection events into the queue.
    pub fn drain_events(&mut self) {
        while let Some(event) = self.server.get_event() {
            match event {
                ServerEvent::ClientConnected { client_id } => {
                    self.sequences.insert(client_id, Sequence::default());
                    self.events
                        .push_back(TransportEvent::Connected(PeerId(client_id)));
                }
                ServerEvent::ClientDisconnected { client_id, reason } => {
                    self.sequences.remove(&client_id);
                    let reason = if self.timed_out.remove(&client_id) {
                        DisconnectReason::TimedOut
                    } else {
                        map_reason(reason, true)
                    };
                    self.events.push_back(TransportEvent::Disconnected {
                        peer: PeerId(client_id),
                        reason,
                    });
                }
            }
        }
    }

    pub fn poll_event(&mut self) -> Option<TransportEvent> {
        self.events.pop_front()
    }

    pub fn peers(&self) -> Vec<PeerId> {
        let mut peers: Vec<PeerId> = self
            .server
            .clients_id_iter()
            .filter(|&id| self.server.is_connected(id))
            .map(PeerId)
            .collect();
        peers.sort();
        peers
    }

    pub fn stats(&self, peer: PeerId) -> Option<PeerStats> {
        if !self.server.is_connected(peer.0) {
            return None;
        }
        Some(stats(
            self.server.rtt(peer.0),
            self.server.packet_loss(peer.0),
            self.server.bytes_sent_per_sec(peer.0),
            self.server.bytes_received_per_sec(peer.0),
        ))
    }
}

/// A `RenetClient` plus its sequence numbers, and the events for its state changes.
#[derive(Debug)]
pub(crate) struct ClientCore {
    pub client: RenetClient,
    sequence: Sequence,
    events: VecDeque<TransportEvent>,
    /// The state the events reflect so far.
    reported: ConnectionState,
}

impl ClientCore {
    pub fn new() -> Self {
        Self {
            client: RenetClient::new(connection_config(), false),
            sequence: Sequence::default(),
            events: VecDeque::new(),
            reported: ConnectionState::Connecting,
        }
    }

    pub fn state(&self) -> ConnectionState {
        if self.client.is_disconnected() {
            ConnectionState::Disconnected
        } else if self.client.is_connected() {
            ConnectionState::Connected
        } else {
            ConnectionState::Connecting
        }
    }

    /// Queues events for the state changes since the last call. `reason` names why a
    /// disconnect happened when the transport knows better than renet2.
    pub fn sync(&mut self, reason: Option<DisconnectReason>) {
        let state = self.state();
        if state == self.reported {
            return;
        }
        match state {
            ConnectionState::Connected => {
                self.events
                    .push_back(TransportEvent::Connected(PeerId::SERVER));
            }
            ConnectionState::Disconnected => {
                let reason = reason
                    .or_else(|| {
                        self.client
                            .disconnect_reason()
                            .map(|r| map_reason(r, false))
                    })
                    .unwrap_or(DisconnectReason::Remote);
                self.events.push_back(TransportEvent::Disconnected {
                    peer: PeerId::SERVER,
                    reason,
                });
            }
            ConnectionState::Connecting => {}
        }
        self.reported = state;
    }

    /// Ends the connection from this side.
    pub fn disconnect(&mut self) {
        self.client.disconnect();
        self.sync(Some(DisconnectReason::Local));
    }

    /// Ends the connection because of the other side or the network.
    pub fn disconnect_due_to(&mut self, reason: DisconnectReason) {
        self.client.disconnect_due_to_transport();
        self.sync(Some(reason));
    }

    pub fn send(
        &mut self,
        peer: PeerId,
        channel: Channel,
        message: &[u8],
    ) -> Result<(), SendError> {
        check_size(message)?;
        if peer != PeerId::SERVER || !self.client.is_connected() {
            return Err(SendError::NotConnected(peer));
        }
        let bytes = if channel == Channel::UnreliableSequenced {
            self.sequence.wrap(message)
        } else {
            message.to_vec()
        };
        if !self.client.can_send_message(channel.id(), bytes.len()) {
            return Err(SendError::ChannelFull(channel));
        }
        trace_message(Direction::Sent, peer.0, channel, bytes.len());
        self.client.send_message(channel.id(), bytes);
        Ok(())
    }

    pub fn receive(&mut self, peer: PeerId, channel: Channel) -> Option<Vec<u8>> {
        if peer != PeerId::SERVER {
            return None;
        }
        loop {
            let bytes = self.client.receive_message(channel.id())?;
            if channel != Channel::UnreliableSequenced {
                trace_message(Direction::Received, peer.0, channel, bytes.len());
                return Some(bytes.to_vec());
            }
            if let Some(message) = self.sequence.accept(&bytes) {
                trace_message(Direction::Received, peer.0, channel, message.len());
                return Some(message);
            }
        }
    }

    pub fn poll_event(&mut self) -> Option<TransportEvent> {
        self.events.pop_front()
    }

    pub fn peers(&self) -> Vec<PeerId> {
        if self.client.is_connected() {
            vec![PeerId::SERVER]
        } else {
            Vec::new()
        }
    }

    pub fn is_connected(&self, peer: PeerId) -> bool {
        peer == PeerId::SERVER && self.client.is_connected()
    }

    pub fn stats(&self, peer: PeerId) -> Option<PeerStats> {
        if !self.is_connected(peer) {
            return None;
        }
        Some(stats(
            self.client.rtt(),
            self.client.packet_loss(),
            self.client.bytes_sent_per_sec(),
            self.client.bytes_received_per_sec(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_drops_old_and_duplicate_messages() {
        let mut sender = Sequence::default();
        let mut receiver = Sequence::default();
        let first = sender.wrap(b"a");
        let second = sender.wrap(b"b");
        let third = sender.wrap(b"c");
        assert_eq!(receiver.accept(&second), Some(b"b".to_vec()));
        assert_eq!(receiver.accept(&first), None, "older than the newest");
        assert_eq!(receiver.accept(&second), None, "a duplicate");
        assert_eq!(receiver.accept(&third), Some(b"c".to_vec()));
        assert_eq!(receiver.accept(b"xy"), None, "too short for a header");
    }

    #[test]
    fn sequence_survives_wrapping_around() {
        let mut sender = Sequence {
            next_out: u32::MAX,
            last_in: None,
        };
        let mut receiver = Sequence::default();
        let last = sender.wrap(b"last");
        let wrapped = sender.wrap(b"wrapped");
        assert!(receiver.accept(&last).is_some());
        assert!(
            receiver.accept(&wrapped).is_some(),
            "0 is newer than u32::MAX"
        );
        assert!(receiver.accept(&last).is_none());
    }

    #[test]
    fn oversized_messages_are_refused() {
        assert_eq!(check_size(&[0; MAX_MESSAGE_BYTES]), Ok(()));
        assert!(matches!(
            check_size(&[0; MAX_MESSAGE_BYTES + 1]),
            Err(SendError::TooLarge { .. })
        ));
    }
}
