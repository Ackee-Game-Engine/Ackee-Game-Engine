//! UDP with connect tokens and encryption, in the style of netcode.io, through renet2's
//! netcode implementation.
//!
//! A [`UdpServer`] holds a [`PrivateKey`]. A client gets a [`ConnectToken`] made with that
//! key (by the server itself for a listen server, or by a matchmaker that shares the key)
//! over some secure channel, and [`UdpClient::connect`] uses it: the token carries the
//! session keys, so every packet after the handshake is encrypted and authenticated, and a
//! token works for one client id, for a limited time. Without a key the server is
//! *insecure*: anyone who knows the protocol id can connect, which is fine on a LAN or while
//! developing.
//!
//! Packets stay under [`MAX_PACKET_BYTES`](super::MAX_PACKET_BYTES); bigger messages are
//! sliced by the channel layer. Both ends time out after `timeout` without packets.

use std::fmt;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use renet2_netcode::ConnectToken;
use renet2_netcode::{
    ClientAuthentication, ClientSocket, NativeSocket, NetcodeClientTransport,
    NetcodeDisconnectReason, NetcodeServerTransport, NetcodeTransportError, ServerAuthentication,
    ServerSetupConfig, ServerSocket,
};

use super::conditioned::{Conditioner, NetworkConditions};
use super::endpoint::{ClientCore, ServerCore};
use super::{
    Channel, ConnectionState, DisconnectReason, PeerId, PeerStats, SendError, Transport,
    TransportError, TransportEvent,
};

/// Bytes in a [`PrivateKey`].
pub const KEY_BYTES: usize = renet2_netcode::NETCODE_KEY_BYTES;

/// Bytes of user data a connect token can carry to the server (a player name, a session id).
pub const USER_DATA_BYTES: usize = renet2_netcode::NETCODE_USER_DATA_BYTES;

/// Seconds since the Unix epoch: the clock connect tokens are stamped with. Pass it as `now`
/// to servers, clients and tokens made at the same moment.
pub fn unix_now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
}

/// The key a server signs connect tokens with. Never sent to clients.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateKey(pub [u8; KEY_BYTES]);

impl PrivateKey {
    /// A fresh random key.
    pub fn generate() -> Self {
        Self(renet2_netcode::generate_random_bytes())
    }
}

impl fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PrivateKey(..)")
    }
}

/// What goes into a [`ConnectToken`].
#[derive(Debug, Clone)]
pub struct TokenParams {
    /// Must match the server's; a version hash keeps old builds out.
    pub protocol_id: u64,
    /// The id the server will know the client by. Never 0.
    pub client_id: u64,
    /// Where the client should connect; it tries them in order.
    pub server_addresses: Vec<SocketAddr>,
    /// How long the token stays usable.
    pub expire: Duration,
    /// How long either side waits without packets before giving up.
    pub timeout: Duration,
    /// Opaque bytes the server reads back with [`UdpServer::user_data`].
    pub user_data: Option<[u8; USER_DATA_BYTES]>,
}

impl TokenParams {
    /// A token for `client_id` to reach `server`, good for 30 seconds, with a 10-second
    /// connection timeout.
    pub fn new(protocol_id: u64, client_id: u64, server: SocketAddr) -> Self {
        Self {
            protocol_id,
            client_id,
            server_addresses: vec![server],
            expire: Duration::from_secs(30),
            timeout: Duration::from_secs(10),
            user_data: None,
        }
    }
}

/// Makes a connect token with `key`, stamped with `now` (see [`unix_now`]).
pub fn connect_token(
    key: &PrivateKey,
    params: &TokenParams,
    now: Duration,
) -> Result<ConnectToken, TransportError> {
    if params.client_id == 0 {
        return Err(TransportError::InvalidClientId);
    }
    let timeout = i32::try_from(params.timeout.as_secs().max(1)).unwrap_or(i32::MAX);
    ConnectToken::generate(
        now,
        params.protocol_id,
        params.expire.as_secs(),
        params.client_id,
        timeout,
        0,
        params.server_addresses.clone(),
        params.user_data.as_ref(),
        &key.0,
    )
    .map_err(|e| TransportError::Token(e.to_string()))
}

/// A token as bytes, to hand to the client.
pub fn token_to_bytes(token: &ConnectToken) -> Vec<u8> {
    let mut bytes = Vec::new();
    // Writing to a Vec cannot fail.
    let _ = token.write(&mut bytes);
    bytes
}

/// A token back from its bytes.
pub fn token_from_bytes(bytes: &[u8]) -> Result<ConnectToken, TransportError> {
    let mut reader = bytes;
    ConnectToken::read(&mut reader).map_err(|e| TransportError::Token(e.to_string()))
}

/// How a [`UdpServer`] is set up.
#[derive(Debug, Clone)]
pub struct UdpServerConfig {
    /// The local address to bind; port 0 picks a free one.
    pub bind: SocketAddr,
    /// The addresses clients reach the server at (what tokens name). Empty means the bound
    /// address, which is right on one machine or a LAN.
    pub public_addresses: Vec<SocketAddr>,
    /// How many clients may be connected at once.
    pub max_clients: usize,
    /// Only clients with the same protocol id can connect.
    pub protocol_id: u64,
    /// The token key. `None` makes an insecure server that any client with the protocol id
    /// may join.
    pub key: Option<PrivateKey>,
    /// Simulated conditions on packets the server receives.
    pub conditions: NetworkConditions,
    /// The seed for those conditions.
    pub seed: u64,
    /// The current time, see [`unix_now`].
    pub now: Duration,
    /// Also listen for browser clients over WebSocket, at this address (port 0 picks a free
    /// one). Needs the `web-server` feature.
    ///
    /// The same netcode server serves both: a browser client and a native one join the same
    /// session, with the same tokens and the same protocol id. The socket a client arrives on
    /// is [`WEBSOCKET_SOCKET_ID`], which its connect token names.
    pub websocket: Option<SocketAddr>,
}

impl UdpServerConfig {
    /// An insecure server for up to 64 clients, bound to `bind`, on the wall clock.
    pub fn new(bind: SocketAddr, protocol_id: u64) -> Self {
        Self {
            bind,
            public_addresses: Vec::new(),
            max_clients: 64,
            protocol_id,
            key: None,
            conditions: NetworkConditions::PERFECT,
            seed: 0,
            now: unix_now(),
            websocket: None,
        }
    }
}

/// The socket a native client arrives on.
pub const NATIVE_SOCKET_ID: u8 = 0;
/// The socket a browser client arrives on when the server is listening for WebSockets.
pub const WEBSOCKET_SOCKET_ID: u8 = 1;

fn netcode_io(e: renet2_netcode::NetcodeError) -> TransportError {
    TransportError::Io(io::Error::other(e.to_string()))
}

/// Binds the WebSocket listener browser clients connect to, on a tokio runtime of its own.
///
/// The listener is asynchronous where the rest of the server is not, so it gets its own small
/// runtime; the server owns it, and dropping the server stops accepting. Two threads is enough
/// for accepting connections and moving their frames -- the game itself never runs on them.
#[cfg(feature = "web-server")]
fn websocket_socket(
    listen: SocketAddr,
    max_clients: usize,
) -> Result<
    (
        renet2_netcode::BoxedSocket,
        SocketAddr,
        tokio::runtime::Runtime,
    ),
    TransportError,
> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("ackee-websocket")
        .build()
        .map_err(|e| TransportError::Io(io::Error::other(e.to_string())))?;
    let config = renet2_netcode::WebSocketServerConfig::new(listen, max_clients);
    let socket = renet2_netcode::WebSocketServer::new(config, runtime.handle().clone())
        .map_err(|e| TransportError::Io(io::Error::other(e.to_string())))?;
    let addr = socket.addr().map_err(TransportError::Io)?;
    Ok((renet2_netcode::BoxedSocket::new(socket), addr, runtime))
}

/// The server end of a UDP transport.
#[derive(Debug)]
pub struct UdpServer {
    core: ServerCore,
    netcode: NetcodeServerTransport,
    key: Option<PrivateKey>,
    protocol_id: u64,
    /// Where browser clients connect, when this server listens for them.
    websocket_addr: Option<SocketAddr>,
    /// The tokio runtime the WebSocket listener runs on. Dropping it stops the listener, so
    /// the server owns it for as long as it is listening.
    #[cfg(feature = "web-server")]
    _runtime: Option<tokio::runtime::Runtime>,
}

impl UdpServer {
    /// Binds the socket (and the WebSocket listener, if the config asks for one) and starts
    /// listening.
    pub fn bind(config: UdpServerConfig) -> Result<Self, TransportError> {
        let socket = UdpSocket::bind(config.bind)?;
        let local = socket.local_addr()?;
        let public = if config.public_addresses.is_empty() {
            vec![local]
        } else {
            config.public_addresses.clone()
        };
        let native = NativeSocket::new(socket).map_err(netcode_io)?;
        // Only a server that also listens for browsers adds to these.
        #[cfg_attr(not(feature = "web-server"), allow(unused_mut))]
        let mut setup = ServerSetupConfig {
            current_time: config.now,
            max_clients: config.max_clients,
            protocol_id: config.protocol_id,
            socket_addresses: vec![public],
            authentication: match &config.key {
                Some(key) => ServerAuthentication::Secure { private_key: key.0 },
                None => ServerAuthentication::Unsecure,
            },
        };

        let native: renet2_netcode::BoxedSocket = if config.conditions.is_perfect() {
            renet2_netcode::BoxedSocket::new(native)
        } else {
            renet2_netcode::BoxedSocket::new(ConditionedSocket::new(
                native,
                config.conditions,
                config.seed,
            ))
        };
        #[cfg_attr(not(feature = "web-server"), allow(unused_mut))]
        let mut sockets = vec![native];

        #[cfg(feature = "web-server")]
        let mut runtime = None;
        #[cfg_attr(not(feature = "web-server"), allow(unused_mut))]
        let mut websocket_addr = None;
        if let Some(listen) = config.websocket {
            #[cfg(not(feature = "web-server"))]
            {
                let _ = listen;
                return Err(TransportError::Token(
                    "this build cannot listen for browser clients; build ackee_net with the \
                     `web-server` feature"
                        .into(),
                ));
            }
            #[cfg(feature = "web-server")]
            {
                let (socket, addr, tokio) = websocket_socket(listen, config.max_clients)?;
                setup.socket_addresses.push(vec![addr]);
                sockets.push(socket);
                websocket_addr = Some(addr);
                runtime = Some(tokio);
            }
        }

        let netcode = NetcodeServerTransport::new_with_sockets(setup, sockets)?;
        Ok(Self {
            core: ServerCore::new(),
            netcode,
            key: config.key,
            protocol_id: config.protocol_id,
            websocket_addr,
            #[cfg(feature = "web-server")]
            _runtime: runtime,
        })
    }

    /// Where browser clients connect, when this server listens for them.
    pub fn websocket_addr(&self) -> Option<SocketAddr> {
        self.websocket_addr
    }

    /// The address clients connect to.
    pub fn public_addr(&self) -> Option<SocketAddr> {
        self.netcode.addresses().first().copied()
    }

    /// Whether clients need a token from this server's key.
    pub fn is_secure(&self) -> bool {
        self.key.is_some()
    }

    /// A token for `client_id` to connect here, stamped with `now`. Fails on an insecure
    /// server, which needs no tokens.
    pub fn connect_token(
        &self,
        client_id: u64,
        now: Duration,
    ) -> Result<ConnectToken, TransportError> {
        let Some(server) = self.public_addr() else {
            return Err(TransportError::Token("the server has no address".into()));
        };
        self.connect_token_with(&TokenParams::new(self.protocol_id, client_id, server), now)
    }

    /// A token from `params` (whose protocol id is replaced by the server's).
    pub fn connect_token_with(
        &self,
        params: &TokenParams,
        now: Duration,
    ) -> Result<ConnectToken, TransportError> {
        let Some(key) = &self.key else {
            return Err(TransportError::Token(
                "an insecure server issues no tokens; clients connect with the protocol id".into(),
            ));
        };
        let params = TokenParams {
            protocol_id: self.protocol_id,
            ..params.clone()
        };
        connect_token(key, &params, now)
    }

    /// The user data from a connected client's token.
    pub fn user_data(&self, peer: PeerId) -> Option<[u8; USER_DATA_BYTES]> {
        self.netcode.user_data(peer.0)
    }

    /// The address a connected client sends from.
    pub fn client_addr(&self, peer: PeerId) -> Option<SocketAddr> {
        self.netcode.client_addr(peer.0).map(|(_, addr)| addr)
    }
}

impl Transport for UdpServer {
    fn update(&mut self, delta: Duration) {
        if let Err(errors) = self.netcode.update(delta, &mut self.core.server) {
            for error in errors {
                tracing::warn!("UDP server: {error}");
            }
        }
        // Client id 0 is the server's own. A token issuer never hands it out; an insecure
        // client that picks it is sent away.
        if self.core.server.is_connected(PeerId::SERVER.0) {
            self.core.server.disconnect(PeerId::SERVER.0);
        }
        self.core.drain_events();
    }

    fn flush(&mut self) {
        self.netcode.send_packets(&mut self.core.server);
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

/// The netcode protocol id Ackee games use: "ACKEE" and the session protocol version, so
/// builds with another wire format never exchange packets. Which game is running is the
/// handshake's business (its schema hash).
pub const PROTOCOL_ID: u64 = 0x4143_4b45_4500_0000 | crate::session::PROTOCOL_VERSION as u64;

/// A client id for an insecure connection: random, from 1 to 2³¹ − 1 (ids reach gameplay as
/// 32-bit numbers).
pub fn random_client_id() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(unix_now().as_nanos());
    hasher.write_u32(std::process::id());
    (hasher.finish() % ((1 << 31) - 1)) + 1
}

/// The client end of a UDP transport.
#[derive(Debug)]
pub struct UdpClient {
    core: ClientCore,
    netcode: NetcodeClientTransport,
}

impl UdpClient {
    /// Connects to the server named in `token`.
    pub fn connect(token: ConnectToken, now: Duration) -> Result<Self, TransportError> {
        Self::connect_conditioned(token, now, NetworkConditions::PERFECT, 0)
    }

    /// Like [`connect`](Self::connect), with simulated conditions on packets the client
    /// receives.
    pub fn connect_conditioned(
        token: ConnectToken,
        now: Duration,
        conditions: NetworkConditions,
        seed: u64,
    ) -> Result<Self, TransportError> {
        if token.client_id == 0 {
            return Err(TransportError::InvalidClientId);
        }
        let server = token
            .server_addresses
            .iter()
            .flatten()
            .next()
            .copied()
            .ok_or_else(|| TransportError::Token("the token names no server".into()))?;
        let auth = ClientAuthentication::Secure {
            connect_token: token,
        };
        Self::with_auth(auth, server, now, conditions, seed)
    }

    /// Connects to an insecure server as `client_id`.
    pub fn connect_insecure(
        server: SocketAddr,
        protocol_id: u64,
        client_id: u64,
        now: Duration,
    ) -> Result<Self, TransportError> {
        Self::connect_insecure_conditioned(
            server,
            protocol_id,
            client_id,
            now,
            NetworkConditions::PERFECT,
            0,
        )
    }

    /// Like [`connect_insecure`](Self::connect_insecure), with simulated conditions on
    /// packets the client receives.
    pub fn connect_insecure_conditioned(
        server: SocketAddr,
        protocol_id: u64,
        client_id: u64,
        now: Duration,
        conditions: NetworkConditions,
        seed: u64,
    ) -> Result<Self, TransportError> {
        if client_id == 0 {
            return Err(TransportError::InvalidClientId);
        }
        let auth = ClientAuthentication::Unsecure {
            protocol_id,
            client_id,
            socket_id: 0,
            server_addr: server,
            user_data: None,
        };
        Self::with_auth(auth, server, now, conditions, seed)
    }

    fn with_auth(
        auth: ClientAuthentication,
        server: SocketAddr,
        now: Duration,
        conditions: NetworkConditions,
        seed: u64,
    ) -> Result<Self, TransportError> {
        let bind: SocketAddr = if server.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        };
        let socket = UdpSocket::bind(bind)?;
        let native = NativeSocket::new(socket).map_err(netcode_io)?;
        let netcode = if conditions.is_perfect() {
            NetcodeClientTransport::new(now, auth, native)
        } else {
            NetcodeClientTransport::new(now, auth, ConditionedSocket::new(native, conditions, seed))
        }
        .map_err(|e| TransportError::Token(e.to_string()))?;
        Ok(Self {
            core: ClientCore::new(),
            netcode,
        })
    }

    /// The id the server knows this client by.
    pub fn client_id(&self) -> u64 {
        self.netcode.client_id()
    }

    /// The local socket address.
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.netcode.addr().ok()
    }
}

fn map_netcode_reason(reason: NetcodeDisconnectReason) -> DisconnectReason {
    use NetcodeDisconnectReason as R;
    match reason {
        R::ConnectTokenExpired | R::ConnectionDenied => DisconnectReason::Denied,
        R::ConnectionTimedOut | R::ConnectionResponseTimedOut | R::ConnectionRequestTimedOut => {
            DisconnectReason::TimedOut
        }
        R::DisconnectedByClient => DisconnectReason::Local,
        R::DisconnectedByServer => DisconnectReason::Remote,
    }
}

impl Transport for UdpClient {
    fn update(&mut self, delta: Duration) {
        let error = self.netcode.update(delta, &mut self.core.client).err();
        let reason = match error {
            Some(NetcodeTransportError::Netcode(_)) | Some(NetcodeTransportError::IO(_)) => {
                self.netcode.disconnect_reason().map(map_netcode_reason)
            }
            Some(NetcodeTransportError::Renet(_)) | None => None,
        };
        self.core.sync(reason);
    }

    fn flush(&mut self) {
        if let Err(error) = self.netcode.send_packets(&mut self.core.client) {
            tracing::debug!("UDP client: {error}");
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
        // Tells the server right away, before the renet2 state changes.
        self.netcode.disconnect();
        self.core.disconnect();
    }

    fn stats(&self, peer: PeerId) -> Option<PeerStats> {
        self.core.stats(peer)
    }
}

/// A socket that applies [`NetworkConditions`] to the packets it receives, on the wall
/// clock. Wrap both ends to condition both directions.
#[derive(Debug)]
pub struct ConditionedSocket<S> {
    inner: S,
    conditioner: Conditioner<(SocketAddr, Vec<u8>)>,
    start: Instant,
}

impl<S> ConditionedSocket<S> {
    pub fn new(inner: S, conditions: NetworkConditions, seed: u64) -> Self {
        Self {
            inner,
            conditioner: Conditioner::new(conditions, seed),
            start: Instant::now(),
        }
    }

    /// Changes the conditions for packets received from now on.
    pub fn set_conditions(&mut self, conditions: NetworkConditions) {
        self.conditioner.set_conditions(conditions);
    }

    fn conditioned_recv(
        &mut self,
        buffer: &mut [u8],
        recv: impl Fn(&mut S, &mut [u8]) -> io::Result<(usize, SocketAddr)>,
    ) -> io::Result<(usize, SocketAddr)> {
        let now = self.start.elapsed();
        loop {
            match recv(&mut self.inner, buffer) {
                Ok((len, addr)) => self.conditioner.push(now, (addr, buffer[..len].to_vec())),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        match self.conditioner.pop_ready(now) {
            Some((addr, bytes)) => {
                let len = bytes.len().min(buffer.len());
                buffer[..len].copy_from_slice(&bytes[..len]);
                Ok((len, addr))
            }
            None => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

impl<S: ServerSocket> ServerSocket for ConditionedSocket<S> {
    fn is_encrypted(&self) -> bool {
        self.inner.is_encrypted()
    }
    fn is_reliable(&self) -> bool {
        self.inner.is_reliable()
    }
    fn addr(&self) -> io::Result<SocketAddr> {
        self.inner.addr()
    }
    fn is_closed(&mut self) -> bool {
        self.inner.is_closed()
    }
    fn close(&mut self) {
        self.inner.close();
    }
    fn connection_denied(&mut self, addr: SocketAddr) {
        self.inner.connection_denied(addr);
    }
    fn connection_accepted(&mut self, client_id: u64, addr: SocketAddr) {
        self.inner.connection_accepted(client_id, addr);
    }
    fn disconnect(&mut self, addr: SocketAddr) {
        self.inner.disconnect(addr);
    }
    fn preupdate(&mut self) {
        self.inner.preupdate();
    }
    fn try_recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.conditioned_recv(buffer, ServerSocket::try_recv)
    }
    fn postupdate(&mut self) {
        self.inner.postupdate();
    }
    fn send(&mut self, addr: SocketAddr, packet: &[u8]) -> Result<(), NetcodeTransportError> {
        self.inner.send(addr, packet)
    }
}

impl<S: ClientSocket> ClientSocket for ConditionedSocket<S> {
    fn is_encrypted(&self) -> bool {
        self.inner.is_encrypted()
    }
    fn is_reliable(&self) -> bool {
        self.inner.is_reliable()
    }
    fn addr(&self) -> io::Result<SocketAddr> {
        self.inner.addr()
    }
    fn is_closed(&mut self) -> bool {
        self.inner.is_closed()
    }
    fn close(&mut self) {
        self.inner.close();
    }
    fn preupdate(&mut self) {
        self.inner.preupdate();
    }
    fn try_recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.conditioned_recv(buffer, ClientSocket::try_recv)
    }
    fn postupdate(&mut self) {
        self.inner.postupdate();
    }
    fn send(&mut self, addr: SocketAddr, packet: &[u8]) -> Result<(), NetcodeTransportError> {
        self.inner.send(addr, packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_round_trip_through_bytes() {
        let key = PrivateKey::generate();
        let params = TokenParams::new(7, 42, "127.0.0.1:7777".parse().unwrap());
        let token = connect_token(&key, &params, Duration::from_secs(1_000)).unwrap();
        let back = token_from_bytes(&token_to_bytes(&token)).unwrap();
        assert_eq!(back.client_id, 42);
        assert_eq!(back.protocol_id, 7);
        assert_eq!(back.server_addresses[0], Some(params.server_addresses[0]));
    }

    #[test]
    fn client_id_zero_is_refused() {
        let key = PrivateKey::generate();
        let params = TokenParams::new(7, 0, "127.0.0.1:7777".parse().unwrap());
        assert!(matches!(
            connect_token(&key, &params, Duration::ZERO),
            Err(TransportError::InvalidClientId)
        ));
        assert!(matches!(
            UdpClient::connect_insecure("127.0.0.1:7777".parse().unwrap(), 7, 0, Duration::ZERO),
            Err(TransportError::InvalidClientId)
        ));
    }

    #[test]
    fn keys_do_not_print() {
        assert_eq!(
            format!("{:?}", PrivateKey([1; KEY_BYTES])),
            "PrivateKey(..)"
        );
    }
}
