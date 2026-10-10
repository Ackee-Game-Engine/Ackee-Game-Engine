//! A transport over a relay service (Phase 44c): Steam Datagram Relay, or anything else that
//! carries datagrams between players by an id the service gives them, wherever they are.
//!
//! A listen server behind a home router cannot be reached by address, but every player can
//! reach the relay. [`RelayServer`] and [`RelayClient`] put the same renet2 channels the loopback
//! and UDP transports use (ADR 0019) over a [`Relay`]'s datagrams, so the session above them --
//! snapshots, input, RPCs -- does not know which it is on. A client finds the host's relay id in
//! the lobby both are in (`ackee_platform_services`), says hello to it until it is welcomed, and
//! is a client from then on. Like the loopback, the transport has no timeouts of its own: a
//! connection ends when a side says goodbye or is dropped, or the service stops carrying it.
//!
//! [`LoopbackRelayHub`] is a stand-in service in memory, with the loopback's conditions on every
//! path, so the net arena's tests run over this transport as they do over the loopback.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use super::conditioned::{Conditioner, NetworkConditions};
use super::endpoint::{ClientCore, ServerCore};
use super::{
    Channel, ConnectionState, DisconnectReason, PeerId, PeerStats, SendError, Transport,
    TransportEvent,
};

/// A service that carries datagrams between players by their ids on it.
pub trait Relay: fmt::Debug + Send + Sync {
    /// This player's id on the service.
    fn self_id(&self) -> u64;
    /// Sends a datagram, which may be lost; the transport resends what must arrive.
    fn send(&mut self, to: u64, packet: &[u8]);
    /// The next datagram that arrived, and who sent it.
    fn receive(&mut self) -> Option<(u64, Vec<u8>)>;
    /// Time passes (a stand-in's clock; a real service's is the wall's).
    fn update(&mut self, _delta: Duration) {}
}

/// The first byte of every datagram: what it is.
mod kind {
    /// A renet2 packet.
    pub const DATA: u8 = 0;
    /// A client asking a server to take it.
    pub const HELLO: u8 = 1;
    /// The server taking it.
    pub const WELCOME: u8 = 2;
    /// Either side ending the connection.
    pub const BYE: u8 = 3;
}

/// How often a client says hello until it is welcomed.
const HELLO_EVERY: Duration = Duration::from_millis(250);

fn framed(kind: u8, packet: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(1 + packet.len());
    bytes.push(kind);
    bytes.extend_from_slice(packet);
    bytes
}

/// The server end over a relay: clients are known by their relay ids, and given client ids
/// from 1 in the order they said hello.
#[derive(Debug)]
pub struct RelayServer {
    relay: Box<dyn Relay>,
    core: ServerCore,
    /// Client id by relay id, and back.
    clients: HashMap<u64, u64>,
    relay_ids: HashMap<u64, u64>,
    next_client: u64,
}

impl RelayServer {
    pub fn new(relay: impl Relay + 'static) -> Self {
        Self {
            relay: Box::new(relay),
            core: ServerCore::new(),
            clients: HashMap::new(),
            relay_ids: HashMap::new(),
            next_client: 1,
        }
    }

    /// The id clients reach this server by.
    pub fn relay_id(&self) -> u64 {
        self.relay.self_id()
    }

    fn forget(&mut self, client: u64) {
        if let Some(relay_id) = self.relay_ids.remove(&client) {
            self.clients.remove(&relay_id);
        }
        self.core.server.remove_connection(client);
    }
}

impl Transport for RelayServer {
    fn update(&mut self, delta: Duration) {
        self.relay.update(delta);
        self.core.server.update(delta);
        while let Some((from, datagram)) = self.relay.receive() {
            let Some((&kind, packet)) = datagram.split_first() else {
                continue;
            };
            match (kind, self.clients.get(&from).copied()) {
                (kind::HELLO, known) => {
                    let client = known.unwrap_or_else(|| {
                        let client = self.next_client;
                        self.next_client += 1;
                        self.clients.insert(from, client);
                        self.relay_ids.insert(client, from);
                        self.core.server.add_connection(client, false);
                        client
                    });
                    // Again for a hello whose welcome was lost.
                    self.relay
                        .send(from, &framed(kind::WELCOME, &client.to_le_bytes()));
                }
                (kind::DATA, Some(client)) => {
                    let _ = self.core.server.process_packet_from(packet, client);
                }
                (kind::BYE, Some(client)) => self.forget(client),
                _ => {}
            }
        }
        for client in self.core.server.disconnections_id() {
            if let Some(&relay_id) = self.relay_ids.get(&client) {
                self.relay.send(relay_id, &[kind::BYE]);
            }
            self.forget(client);
        }
        self.core.drain_events();
    }

    fn flush(&mut self) {
        for client in self.core.server.clients_id() {
            let (Ok(packets), Some(&to)) = (
                self.core.server.get_packets_to_send(client),
                self.relay_ids.get(&client),
            ) else {
                continue;
            };
            for packet in packets {
                self.relay.send(to, &framed(kind::DATA, &packet));
            }
        }
    }

    fn poll_event(&mut self) -> Option<TransportEvent> {
        self.core.poll_event()
    }

    fn state(&self) -> ConnectionState {
        ConnectionState::Connected
    }

    fn peers(&self) -> Vec<PeerId> {
        self.core.peers()
    }

    fn is_connected(&self, peer: PeerId) -> bool {
        self.core.server.is_connected(peer.0)
    }

    fn send(&mut self, peer: PeerId, channel: Channel, message: &[u8]) -> Result<(), SendError> {
        self.core.send(peer, channel, message)
    }

    fn receive(&mut self, peer: PeerId, channel: Channel) -> Option<Vec<u8>> {
        self.core.receive(peer, channel)
    }

    fn disconnect(&mut self, peer: PeerId) {
        self.core.server.disconnect(peer.0);
    }

    fn stats(&self, peer: PeerId) -> Option<PeerStats> {
        self.core.stats(peer)
    }

    /// The client's relay id.
    fn peer_address(&self, peer: PeerId) -> Option<u64> {
        self.relay_ids.get(&peer.0).copied()
    }
}

impl Drop for RelayServer {
    fn drop(&mut self) {
        for &relay_id in self.relay_ids.values() {
            self.relay.send(relay_id, &[kind::BYE]);
        }
    }
}

/// A client end over a relay, connecting to the server with relay id `server`.
#[derive(Debug)]
pub struct RelayClient {
    relay: Box<dyn Relay>,
    server: u64,
    core: ClientCore,
    welcomed: Option<u64>,
    since_hello: Option<Duration>,
    closed: bool,
}

impl RelayClient {
    pub fn new(relay: impl Relay + 'static, server: u64) -> Self {
        Self {
            relay: Box::new(relay),
            server,
            core: ClientCore::new(),
            welcomed: None,
            since_hello: None,
            closed: false,
        }
    }

    /// The id the server gave this client, once it has.
    pub fn id(&self) -> Option<PeerId> {
        self.welcomed.map(PeerId)
    }
}

impl Transport for RelayClient {
    fn update(&mut self, delta: Duration) {
        self.relay.update(delta);
        self.core.client.update(delta);
        if self.welcomed.is_none() && !self.closed {
            let due = self
                .since_hello
                .is_none_or(|since| since + delta >= HELLO_EVERY);
            if due {
                self.relay.send(self.server, &[kind::HELLO]);
                self.since_hello = Some(Duration::ZERO);
            } else if let Some(since) = self.since_hello.as_mut() {
                *since += delta;
            }
        }
        while let Some((from, datagram)) = self.relay.receive() {
            if from != self.server || self.closed {
                continue;
            }
            let Some((&kind, packet)) = datagram.split_first() else {
                continue;
            };
            match kind {
                kind::WELCOME => {
                    if let Ok(id) = <[u8; 8]>::try_from(packet) {
                        self.welcomed = Some(u64::from_le_bytes(id));
                        self.core.client.set_connected();
                    }
                }
                kind::DATA if self.welcomed.is_some() => self.core.client.process_packet(packet),
                kind::BYE => {
                    self.closed = true;
                    self.core.disconnect_due_to(DisconnectReason::Remote);
                }
                _ => {}
            }
        }
        self.core.sync(None);
    }

    fn flush(&mut self) {
        if self.welcomed.is_none() || self.closed {
            return;
        }
        for packet in self.core.client.get_packets_to_send() {
            self.relay.send(self.server, &framed(kind::DATA, &packet));
        }
    }

    fn poll_event(&mut self) -> Option<TransportEvent> {
        self.core.poll_event()
    }

    fn state(&self) -> ConnectionState {
        self.core.state()
    }

    fn peers(&self) -> Vec<PeerId> {
        self.core.peers()
    }

    fn is_connected(&self, peer: PeerId) -> bool {
        self.core.is_connected(peer)
    }

    fn send(&mut self, peer: PeerId, channel: Channel, message: &[u8]) -> Result<(), SendError> {
        self.core.send(peer, channel, message)
    }

    fn receive(&mut self, peer: PeerId, channel: Channel) -> Option<Vec<u8>> {
        self.core.receive(peer, channel)
    }

    fn disconnect(&mut self, peer: PeerId) {
        if peer != PeerId::SERVER || self.closed {
            return;
        }
        self.relay.send(self.server, &[kind::BYE]);
        self.closed = true;
        self.core.disconnect();
    }

    fn stats(&self, peer: PeerId) -> Option<PeerStats> {
        self.core.stats(peer)
    }
}

impl Drop for RelayClient {
    fn drop(&mut self) {
        if !self.closed {
            self.relay.send(self.server, &[kind::BYE]);
        }
    }
}

/// A relay service in memory: every endpoint made from it can reach every other by id, each
/// path with the conditions its receiver was made with. Cloning gives another handle to it.
#[derive(Debug, Clone, Default)]
pub struct LoopbackRelayHub {
    shared: Arc<Mutex<Hub>>,
}

#[derive(Debug, Default)]
struct Hub {
    seed: u64,
    next_id: u64,
    /// Each endpoint's clock and what is on its way to it.
    endpoints: BTreeMap<u64, Inbox>,
}

#[derive(Debug)]
struct Inbox {
    now: Duration,
    arriving: Conditioner<(u64, Vec<u8>)>,
}

impl LoopbackRelayHub {
    /// A service whose conditioners draw their random choices from `seed`.
    pub fn with_seed(seed: u64) -> Self {
        Self {
            shared: Arc::new(Mutex::new(Hub {
                seed,
                next_id: 76_561_197_960_265_728, // where Steam's individual ids start
                endpoints: BTreeMap::new(),
            })),
        }
    }

    /// A new endpoint with perfect conditions.
    pub fn endpoint(&self) -> LoopbackRelay {
        self.endpoint_with_conditions(NetworkConditions::PERFECT)
    }

    /// A new endpoint whose arriving datagrams have `conditions`.
    pub fn endpoint_with_conditions(&self, conditions: NetworkConditions) -> LoopbackRelay {
        let mut hub = self.lock();
        let id = hub.next_id;
        hub.next_id += 1;
        let seed = hub.seed ^ id.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        hub.endpoints.insert(
            id,
            Inbox {
                now: Duration::ZERO,
                arriving: Conditioner::new(conditions, seed),
            },
        );
        LoopbackRelay {
            hub: self.clone(),
            id,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Hub> {
        self.shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// One player's endpoint on a [`LoopbackRelayHub`].
#[derive(Debug)]
pub struct LoopbackRelay {
    hub: LoopbackRelayHub,
    id: u64,
}

impl Relay for LoopbackRelay {
    fn self_id(&self) -> u64 {
        self.id
    }

    fn send(&mut self, to: u64, packet: &[u8]) {
        let mut hub = self.hub.lock();
        if let Some(inbox) = hub.endpoints.get_mut(&to) {
            let at = inbox.now;
            inbox.arriving.push(at, (self.id, packet.to_vec()));
        }
    }

    fn receive(&mut self) -> Option<(u64, Vec<u8>)> {
        let mut hub = self.hub.lock();
        let inbox = hub.endpoints.get_mut(&self.id)?;
        let now = inbox.now;
        inbox.arriving.pop_ready(now)
    }

    fn update(&mut self, delta: Duration) {
        if let Some(inbox) = self.hub.lock().endpoints.get_mut(&self.id) {
            inbox.now += delta;
        }
    }
}

impl Drop for LoopbackRelay {
    fn drop(&mut self) {
        self.hub.lock().endpoints.remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(ends: &mut [&mut dyn Transport], frames: usize) {
        for _ in 0..frames {
            for end in ends.iter_mut() {
                end.update(Duration::from_millis(16));
                end.flush();
            }
        }
    }

    #[test]
    fn clients_connect_through_the_relay_and_messages_flow_both_ways() {
        let hub = LoopbackRelayHub::with_seed(3);
        let mut server = RelayServer::new(hub.endpoint());
        let host = server.relay_id();
        let a_end = hub.endpoint();
        let a_relay_id = a_end.self_id();
        let mut a = RelayClient::new(a_end, host);
        let mut b = RelayClient::new(
            hub.endpoint_with_conditions(NetworkConditions {
                latency: Duration::from_millis(50),
                loss: 0.2,
                ..NetworkConditions::PERFECT
            }),
            host,
        );
        step(&mut [&mut server, &mut a, &mut b], 40);
        assert_eq!(a.id(), Some(PeerId(1)));
        assert_eq!(b.id(), Some(PeerId(2)));
        assert_eq!(server.peers(), [PeerId(1), PeerId(2)]);
        assert_eq!(a.state(), ConnectionState::Connected);
        // The server knows where each client is on the relay; a client knows no addresses.
        assert_eq!(server.peer_address(PeerId(1)), Some(a_relay_id));
        assert_eq!(server.peer_address(PeerId(9)), None);
        assert_eq!(a.peer_address(PeerId::SERVER), None);

        b.send(PeerId::SERVER, Channel::ReliableOrdered, b"hello")
            .unwrap();
        server
            .send(PeerId(1), Channel::ReliableOrdered, b"welcome")
            .unwrap();
        step(&mut [&mut server, &mut a, &mut b], 60);
        assert_eq!(
            server
                .receive(PeerId(2), Channel::ReliableOrdered)
                .as_deref(),
            Some(&b"hello"[..]),
            "reliable over a lossy path"
        );
        assert_eq!(
            a.receive(PeerId::SERVER, Channel::ReliableOrdered)
                .as_deref(),
            Some(&b"welcome"[..])
        );

        a.disconnect(PeerId::SERVER);
        step(&mut [&mut server, &mut a, &mut b], 5);
        assert_eq!(server.peers(), [PeerId(2)]);
        // A server that goes says goodbye to the clients it has.
        let mut c = RelayClient::new(hub.endpoint(), host);
        step(&mut [&mut server, &mut c], 10);
        assert_eq!(c.id(), Some(PeerId(3)));
        drop(server);
        step(&mut [&mut c], 5);
        assert_eq!(c.state(), ConnectionState::Disconnected);
    }
}
