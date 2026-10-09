//! The in-memory transport: a server and any number of clients in one process, for tests and
//! play-in-editor.
//!
//! A [`LoopbackHub`] connects them. Packets go through a [`Conditioner`] in each direction of
//! every link, so each client can have its own latency, loss and so on. Time is what each end
//! passes to [`Transport::update`]: a packet is stamped with the receiver's clock when it is
//! sent, and arrives once that clock has moved on by the link's delay. With perfect
//! conditions a packet flushed in one frame is readable in the receiver's next update, like
//! a real loopback socket.
//!
//! Connections end when a side calls [`Transport::disconnect`] or drops its transport, and,
//! with [`LoopbackHub::set_timeout`], when a side hears nothing from the other for that long,
//! as UDP's netcode times a connection out (Phase 61a).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use super::conditioned::{Conditioner, NetworkConditions};
use super::endpoint::{ClientCore, ServerCore};
use super::{
    Channel, ConnectionState, DisconnectReason, PeerId, PeerStats, SendError, Transport,
    TransportEvent,
};

/// Connects loopback transports made from it. Cloning gives another handle to the same hub.
#[derive(Debug, Clone)]
pub struct LoopbackHub {
    shared: Arc<Mutex<Hub>>,
}

#[derive(Debug)]
struct Hub {
    seed: u64,
    /// For clients made without conditions of their own.
    conditions: NetworkConditions,
    next_client: u64,
    /// The server's clock, while a server exists.
    server_now: Option<Duration>,
    links: HashMap<u64, Link>,
    /// How long a side may hear nothing before it drops the link; `None`, never.
    timeout: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkState {
    /// The client exists; the server has not seen it yet.
    Requested,
    /// Both sides know each other; packets flow.
    Accepted,
    /// The client disconnected or was dropped; the server removes the link when it notices.
    ClosedByClient,
    /// The server disconnected the client or was dropped; the link goes when the client does.
    ClosedByServer,
    /// The server timed the client out. Nothing passes; the client notices by its own clock,
    /// as it would across a real cut.
    Silent,
    /// The client timed the server out. Nothing passes; the server notices by its own clock,
    /// as it would across a real cut, and the link goes when it does.
    Abandoned,
}

#[derive(Debug)]
struct Link {
    state: LinkState,
    client_now: Duration,
    to_server: Conditioner,
    to_client: Conditioner,
    /// How long the server has heard nothing on the link, and the client.
    server_silence: Duration,
    client_silence: Duration,
}

impl Link {
    fn set_conditions(&mut self, conditions: NetworkConditions) {
        self.to_server.set_conditions(conditions);
        self.to_client.set_conditions(conditions);
    }
}

impl Default for LoopbackHub {
    fn default() -> Self {
        Self::new()
    }
}

impl LoopbackHub {
    /// A hub whose links have perfect conditions unless a client asks for others.
    pub fn new() -> Self {
        Self::with_seed(0)
    }

    /// A hub whose conditioners draw their random choices from `seed`.
    pub fn with_seed(seed: u64) -> Self {
        Self {
            shared: Arc::new(Mutex::new(Hub {
                seed,
                conditions: NetworkConditions::PERFECT,
                next_client: 1,
                server_now: None,
                links: HashMap::new(),
                timeout: None,
            })),
        }
    }

    /// The conditions new clients get.
    pub fn default_conditions(&self) -> NetworkConditions {
        self.lock().conditions
    }

    /// Sets the conditions new clients get. Existing links keep theirs.
    pub fn set_default_conditions(&self, conditions: NetworkConditions) {
        self.lock().conditions = conditions;
    }

    /// Drops a link whose server or client hears nothing for `timeout` (by its own clock), as
    /// UDP's netcode does; `None`, the default, keeps links open however quiet.
    pub fn set_timeout(&self, timeout: Option<Duration>) {
        self.lock().timeout = timeout;
    }

    /// The conditions on `client`'s link, if it exists.
    pub fn conditions(&self, client: PeerId) -> Option<NetworkConditions> {
        self.lock()
            .links
            .get(&client.0)
            .map(|link| link.to_client.conditions())
    }

    /// Changes the conditions on `client`'s link, both ways, for packets sent from now on.
    /// Returns whether the link exists.
    pub fn set_conditions(&self, client: PeerId, conditions: NetworkConditions) -> bool {
        match self.lock().links.get_mut(&client.0) {
            Some(link) => {
                link.set_conditions(conditions);
                true
            }
            None => false,
        }
    }

    /// The hub's server. `None` while one exists: a hub has one server at a time, and a new
    /// one after the old was dropped does not inherit its clients.
    pub fn server(&self) -> Option<LoopbackServer> {
        let mut hub = self.lock();
        if hub.server_now.is_some() {
            return None;
        }
        hub.server_now = Some(Duration::ZERO);
        Some(LoopbackServer {
            hub: self.clone(),
            core: ServerCore::new(),
        })
    }

    /// A new client with the hub's default conditions. It connects once the server updates.
    pub fn client(&self) -> LoopbackClient {
        let conditions = self.default_conditions();
        self.client_with_conditions(conditions)
    }

    /// A new client whose link has `conditions`.
    pub fn client_with_conditions(&self, conditions: NetworkConditions) -> LoopbackClient {
        let mut hub = self.lock();
        let id = hub.next_client;
        hub.next_client += 1;
        let seed = hub.seed ^ id.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        hub.links.insert(
            id,
            Link {
                state: LinkState::Requested,
                client_now: Duration::ZERO,
                to_server: Conditioner::new(conditions, seed),
                to_client: Conditioner::new(conditions, seed ^ (1 << 32)),
                server_silence: Duration::ZERO,
                client_silence: Duration::ZERO,
            },
        );
        LoopbackClient {
            hub: self.clone(),
            id,
            core: ClientCore::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Hub> {
        self.shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The server end of a [`LoopbackHub`].
#[derive(Debug)]
pub struct LoopbackServer {
    hub: LoopbackHub,
    core: ServerCore,
}

impl LoopbackServer {
    /// The hub this server belongs to.
    pub fn hub(&self) -> &LoopbackHub {
        &self.hub
    }
}

impl Transport for LoopbackServer {
    fn update(&mut self, delta: Duration) {
        let mut hub = self.hub.lock();
        let now = match hub.server_now.as_mut() {
            Some(now) => {
                *now += delta;
                *now
            }
            None => Duration::ZERO,
        };
        self.core.server.update(delta);

        let timeout = hub.timeout;
        let mut gone = Vec::new();
        let mut silent = Vec::new();
        for (&id, link) in hub.links.iter_mut() {
            match link.state {
                LinkState::Requested => {
                    link.state = LinkState::Accepted;
                    self.core.server.add_connection(id, false);
                }
                LinkState::Accepted => {
                    let mut heard = false;
                    while let Some(packet) = link.to_server.pop_ready(now) {
                        // Unknown ids only happen for a client this side already dropped.
                        let _ = self.core.server.process_packet_from(&packet, id);
                        heard = true;
                    }
                    link.server_silence = if heard {
                        Duration::ZERO
                    } else {
                        link.server_silence + delta
                    };
                    if timeout.is_some_and(|t| link.server_silence > t) {
                        link.state = LinkState::Silent;
                        silent.push(id);
                    }
                }
                LinkState::ClosedByClient => {
                    self.core.server.remove_connection(id);
                    gone.push(id);
                }
                LinkState::Abandoned => {
                    link.server_silence += delta;
                    if timeout.is_none_or(|t| link.server_silence > t) {
                        silent.push(id);
                        gone.push(id);
                    }
                }
                LinkState::ClosedByServer | LinkState::Silent => {}
            }
        }
        for id in gone {
            hub.links.remove(&id);
        }
        for id in silent {
            self.core.time_out(id);
        }

        // Clients this side disconnected: tell their links, then forget them.
        for id in self.core.server.disconnections_id() {
            if let Some(link) = hub.links.get_mut(&id) {
                link.state = LinkState::ClosedByServer;
            }
            self.core.server.remove_connection(id);
        }
        drop(hub);
        self.core.drain_events();
    }

    fn flush(&mut self) {
        let mut hub = self.hub.lock();
        for id in self.core.server.clients_id() {
            let Ok(packets) = self.core.server.get_packets_to_send(id) else {
                continue;
            };
            let Some(link) = hub.links.get_mut(&id) else {
                continue;
            };
            if link.state != LinkState::Accepted {
                continue;
            }
            let at = link.client_now;
            for packet in packets {
                link.to_client.push(at, packet);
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
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        let mut hub = self.hub.lock();
        hub.server_now = None;
        hub.links.retain(|_, link| match link.state {
            LinkState::Requested | LinkState::Accepted => {
                link.state = LinkState::ClosedByServer;
                true
            }
            // A silent link stays silent: its client times out as before.
            LinkState::ClosedByServer | LinkState::Silent => true,
            LinkState::ClosedByClient | LinkState::Abandoned => false,
        });
    }
}

/// A client end of a [`LoopbackHub`].
#[derive(Debug)]
pub struct LoopbackClient {
    hub: LoopbackHub,
    id: u64,
    core: ClientCore,
}

impl LoopbackClient {
    /// The id the server knows this client by.
    pub fn id(&self) -> PeerId {
        PeerId(self.id)
    }

    /// The hub this client belongs to.
    pub fn hub(&self) -> &LoopbackHub {
        &self.hub
    }

    /// Changes this client's link conditions, both ways.
    pub fn set_conditions(&self, conditions: NetworkConditions) {
        self.hub.set_conditions(self.id(), conditions);
    }
}

impl Transport for LoopbackClient {
    fn update(&mut self, delta: Duration) {
        self.core.client.update(delta);
        let mut hub = self.hub.lock();
        let timeout = hub.timeout;
        if let Some(link) = hub.links.get_mut(&self.id) {
            link.client_now += delta;
            let now = link.client_now;
            match link.state {
                LinkState::Requested | LinkState::ClosedByClient | LinkState::Abandoned => {}
                LinkState::Accepted => {
                    self.core.client.set_connected();
                    let mut heard = false;
                    while let Some(packet) = link.to_client.pop_ready(now) {
                        self.core.client.process_packet(&packet);
                        heard = true;
                    }
                    link.client_silence = if heard {
                        Duration::ZERO
                    } else {
                        link.client_silence + delta
                    };
                    if timeout.is_some_and(|t| link.client_silence > t) {
                        link.state = LinkState::Abandoned;
                        self.core.disconnect_due_to(DisconnectReason::TimedOut);
                    }
                }
                LinkState::ClosedByServer => {
                    self.core.disconnect_due_to(DisconnectReason::Remote);
                }
                LinkState::Silent => {
                    link.client_silence += delta;
                    if timeout.is_none_or(|t| link.client_silence > t) {
                        link.state = LinkState::ClosedByServer;
                        self.core.disconnect_due_to(DisconnectReason::TimedOut);
                    }
                }
            }
        }
        drop(hub);
        self.core.sync(None);
    }

    fn flush(&mut self) {
        let mut hub = self.hub.lock();
        let Some(at) = hub.server_now else {
            return;
        };
        let Some(link) = hub.links.get_mut(&self.id) else {
            return;
        };
        if link.state != LinkState::Accepted {
            return;
        }
        for packet in self.core.client.get_packets_to_send() {
            link.to_server.push(at, packet);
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
        if peer != PeerId::SERVER {
            return;
        }
        let mut hub = self.hub.lock();
        if let Some(link) = hub.links.get_mut(&self.id)
            && !matches!(link.state, LinkState::ClosedByServer | LinkState::Abandoned)
        {
            link.state = LinkState::ClosedByClient;
        }
        drop(hub);
        self.core.disconnect();
    }

    fn stats(&self, peer: PeerId) -> Option<PeerStats> {
        self.core.stats(peer)
    }
}

impl Drop for LoopbackClient {
    fn drop(&mut self) {
        let mut hub = self.hub.lock();
        let no_server = hub.server_now.is_none();
        let Some(link) = hub.links.get_mut(&self.id) else {
            return;
        };
        if no_server || link.state == LinkState::ClosedByServer {
            hub.links.remove(&self.id);
        } else if link.state != LinkState::Abandoned {
            link.state = LinkState::ClosedByClient;
        }
    }
}
