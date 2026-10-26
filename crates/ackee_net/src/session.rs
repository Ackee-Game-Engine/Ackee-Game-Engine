//! Sessions: a server and its clients above a [`Transport`], with the handshake that turns
//! a connection into a client of the game.
//!
//! A client sends a *hello* as soon as its transport connects: the protocol version, the
//! replication schema hash of its build and the hash of the terrain it loaded. The server
//! answers with a *welcome* (the client's id, the current tick and the rates it runs at) or a
//! *refusal* (another protocol, another schema, another terrain, no room, or a hello it could
//! not read), and drops a refused client once the refusal has had time to arrive. A client
//! that never says hello is dropped after [`HANDSHAKE_TIMEOUT`]. Both sides report what
//! happened as [`SessionEvent`]s.
//!
//! A server starts at most [`HANDSHAKE_RATE`] handshakes a second (up to
//! [`HANDSHAKE_BURST`] at once); connections beyond that are dropped straight away as
//! [`Refusal::Busy`], so a flood of connections cannot hold every slot.
//!
//! The handshake travels on [`Channel::ReliableOrdered`] and is the first message each way;
//! after it, the channels belong to the layers above (snapshots, input, RPCs).

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::time::Duration;

use crate::config::NetConfig;
use crate::rpc::RateLimiter;
use crate::transport::{Channel, DisconnectReason, PeerId, Transport, TransportEvent};

/// The version of everything on the wire. Bumped when a message changes shape. 7 (Phase
/// 55c): far sessions' snapshots ([`crate::wire::SNAPSHOT_FAR`]) and positions past the
/// quantized range sent whole; a session that never leaves it sends the bytes 6 did.
pub const PROTOCOL_VERSION: u32 = 7;

/// How long a server waits for a client's hello.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Handshakes a server starts per second, on average.
pub const HANDSHAKE_RATE: f32 = 10.0;
/// Handshakes a server starts at once: a full server's worth of clients arriving together.
pub const HANDSHAKE_BURST: f32 = 32.0;

/// How long a refusal has to reach the client before the server drops the connection.
const REFUSAL_GRACE: Duration = Duration::from_millis(250);

/// Why a server turned a client away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The builds speak different protocols.
    Protocol { server: u32, client: u32 },
    /// The builds replicate different fields.
    Schema { server: u64, client: u64 },
    /// The machines hold different terrain: another height, another painted layer, an edit
    /// one of them has not got. Ground the two sides disagree about would put players
    /// through it or above it, so they may not play together.
    Terrain { server: u64, client: u64 },
    /// The server has as many clients as it takes.
    Full { max_clients: u32 },
    /// The client's first message was not a hello.
    BadHello,
    /// No hello arrived within [`HANDSHAKE_TIMEOUT`].
    NoHello,
    /// Too many connections arrived too quickly; the server dropped this one unanswered.
    Busy,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Protocol { server, client } => {
                write!(f, "protocol version {client} (the server runs {server})")
            }
            Refusal::Schema { server, client } => write!(
                f,
                "replication schema {client:016x} (the server has {server:016x})"
            ),
            Refusal::Terrain { server, client } => {
                write!(f, "terrain {client:016x} (the server has {server:016x})")
            }
            Refusal::Full { max_clients } => {
                write!(f, "the server is full ({max_clients} clients)")
            }
            Refusal::BadHello => f.write_str("the first message was not a hello"),
            Refusal::NoHello => f.write_str("no hello arrived in time"),
            Refusal::Busy => f.write_str("too many connections at once"),
        }
    }
}

/// What happened to a session's connections. Read them after every update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    /// The handshake finished: on a server a new client, on a client [`PeerId::SERVER`].
    Joined(PeerId),
    /// A joined peer is gone. On a client, also a connection attempt that ended before it
    /// joined for a reason other than a refusal (a timeout, a server that vanished).
    Left {
        peer: PeerId,
        reason: DisconnectReason,
    },
    /// A connection was turned away before it joined: on a server the peer it refused, on a
    /// client the server that refused it.
    Refused { peer: PeerId, refusal: Refusal },
    /// On a server: a joined client's connection timed out, and its seat is kept for the
    /// rejoin grace (Phase 61a). [`SessionEvent::Rejoined`] or, once the grace runs out,
    /// [`SessionEvent::Left`] follows.
    Away {
        peer: PeerId,
        reason: DisconnectReason,
    },
    /// On a server: a client that was away came back as `new`. On a client: this client
    /// joined in the seat it had as `old`.
    Rejoined { old: PeerId, new: PeerId },
}

/// What a client brings to take its seat back: the id it had and the token it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rejoin {
    pub client_id: u64,
    pub token: u64,
}

/// The handshake messages.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Handshake {
    Hello {
        protocol: u32,
        schema_hash: u64,
        terrain_hash: u64,
        rejoin: Option<Rejoin>,
    },
    Welcome {
        client_id: u64,
        tick: u64,
        tick_rate: u32,
        snapshot_rate: u32,
        /// What the client brings to rejoin this seat.
        token: u64,
        /// The id the client had, when it rejoined its seat; 0 for a new seat.
        rejoined_from: u64,
    },
    Refused(Refusal),
}

use crate::wire::{HELLO, REFUSED, WELCOME};

impl Handshake {
    fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(25);
        match self {
            Handshake::Hello {
                protocol,
                schema_hash,
                terrain_hash,
                rejoin,
            } => {
                bytes.push(HELLO);
                bytes.extend_from_slice(&protocol.to_le_bytes());
                bytes.extend_from_slice(&schema_hash.to_le_bytes());
                bytes.extend_from_slice(&terrain_hash.to_le_bytes());
                match rejoin {
                    Some(rejoin) => {
                        bytes.push(1);
                        bytes.extend_from_slice(&rejoin.client_id.to_le_bytes());
                        bytes.extend_from_slice(&rejoin.token.to_le_bytes());
                    }
                    None => bytes.push(0),
                }
            }
            Handshake::Welcome {
                client_id,
                tick,
                tick_rate,
                snapshot_rate,
                token,
                rejoined_from,
            } => {
                bytes.push(WELCOME);
                bytes.extend_from_slice(&client_id.to_le_bytes());
                bytes.extend_from_slice(&tick.to_le_bytes());
                bytes.extend_from_slice(&tick_rate.to_le_bytes());
                bytes.extend_from_slice(&snapshot_rate.to_le_bytes());
                bytes.extend_from_slice(&token.to_le_bytes());
                bytes.extend_from_slice(&rejoined_from.to_le_bytes());
            }
            Handshake::Refused(refusal) => {
                bytes.push(REFUSED);
                let (code, a, b): (u8, u64, u64) = match *refusal {
                    Refusal::Protocol { server, client } => {
                        (0, u64::from(server), u64::from(client))
                    }
                    Refusal::Schema { server, client } => (1, server, client),
                    Refusal::Full { max_clients } => (2, u64::from(max_clients), 0),
                    Refusal::BadHello => (3, 0, 0),
                    Refusal::NoHello => (4, 0, 0),
                    Refusal::Busy => (5, 0, 0),
                    Refusal::Terrain { server, client } => (6, server, client),
                };
                bytes.push(code);
                bytes.extend_from_slice(&a.to_le_bytes());
                bytes.extend_from_slice(&b.to_le_bytes());
            }
        }
        bytes
    }

    fn decode(bytes: &[u8]) -> Option<Handshake> {
        let mut reader = Reader(bytes);
        let message = match reader.u8()? {
            HELLO => Handshake::Hello {
                protocol: reader.u32()?,
                schema_hash: reader.u64()?,
                terrain_hash: reader.u64()?,
                rejoin: match reader.u8()? {
                    0 => None,
                    1 => Some(Rejoin {
                        client_id: reader.u64()?,
                        token: reader.u64()?,
                    }),
                    _ => return None,
                },
            },
            WELCOME => Handshake::Welcome {
                client_id: reader.u64()?,
                tick: reader.u64()?,
                tick_rate: reader.u32()?,
                snapshot_rate: reader.u32()?,
                token: reader.u64()?,
                rejoined_from: reader.u64()?,
            },
            REFUSED => {
                let code = reader.u8()?;
                let a = reader.u64()?;
                let b = reader.u64()?;
                Handshake::Refused(match code {
                    0 => Refusal::Protocol {
                        server: u32::try_from(a).ok()?,
                        client: u32::try_from(b).ok()?,
                    },
                    1 => Refusal::Schema {
                        server: a,
                        client: b,
                    },
                    // Fields a refusal does not use are zero: one encoding per message.
                    2 if b == 0 => Refusal::Full {
                        max_clients: u32::try_from(a).ok()?,
                    },
                    3 if a == 0 && b == 0 => Refusal::BadHello,
                    4 if a == 0 && b == 0 => Refusal::NoHello,
                    5 if a == 0 && b == 0 => Refusal::Busy,
                    6 => Refusal::Terrain {
                        server: a,
                        client: b,
                    },
                    _ => return None,
                })
            }
            _ => return None,
        };
        reader.0.is_empty().then_some(message)
    }
}

/// Valid handshake messages of every kind, for [`crate::fuzzing`].
pub(crate) fn handshake_seeds() -> Vec<Vec<u8>> {
    [
        Handshake::Hello {
            protocol: PROTOCOL_VERSION,
            schema_hash: 0x0123_4567_89ab_cdef,
            terrain_hash: 0xfedc_ba98_7654_3210,
            rejoin: None,
        },
        Handshake::Hello {
            protocol: PROTOCOL_VERSION,
            schema_hash: 1,
            terrain_hash: 2,
            rejoin: Some(Rejoin {
                client_id: 3,
                token: 0xdead_beef,
            }),
        },
        Handshake::Welcome {
            client_id: 7,
            tick: 1234,
            tick_rate: 60,
            snapshot_rate: 30,
            token: 99,
            rejoined_from: 0,
        },
        Handshake::Refused(Refusal::Schema {
            server: 1,
            client: 2,
        }),
        Handshake::Refused(Refusal::Full { max_clients: 16 }),
        Handshake::Refused(Refusal::Terrain {
            server: 3,
            client: 4,
        }),
    ]
    .iter()
    .map(Handshake::encode)
    .collect()
}

/// Decodes `bytes` as a handshake message, for [`crate::fuzzing`]: whether it is one.
/// Whatever decodes encodes back to the same bytes.
pub(crate) fn fuzz_handshake(bytes: &[u8]) -> bool {
    let message = Handshake::decode(bytes);
    if let Some(message) = &message {
        assert_eq!(message.encode(), bytes, "{message:?} round-trips");
    }
    message.is_some()
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let (head, tail) = self.0.split_at_checked(count)?;
        self.0 = tail;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4)
            .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
    }
    fn u64(&mut self) -> Option<u64> {
        self.take(8)
            .map(|b| u64::from_le_bytes(b.try_into().expect("8 bytes")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PeerState {
    /// Connected, waiting for its hello.
    Handshaking { waited: Duration },
    /// Part of the game.
    Joined,
    /// Told why it may not join; dropped once `left` runs out.
    Refusing { left: Duration },
}

/// The server side of a session: accepts clients through the handshake and counts ticks.
#[derive(Debug)]
pub struct NetServer {
    transport: Box<dyn Transport>,
    config: NetConfig,
    schema_hash: u64,
    terrain_hash: u64,
    peers: HashMap<PeerId, PeerState>,
    events: VecDeque<SessionEvent>,
    tick: u64,
    handshakes: RateLimiter,
    /// Each joined or away client's seat, by its rejoin token's [`token_hash`] (Phase 61a):
    /// a seat adopted in a host migration is known only by the hash.
    seats: HashMap<u64, Seat>,
    /// Clients this side dropped: they lose their seat rather than keep it.
    dropped: std::collections::HashSet<PeerId>,
    /// Where rejoin tokens come from.
    tokens: TokenSource,
}

/// Where a server's rejoin tokens come from: a secret key drawn once from the operating
/// system's random source, and a count, put through HMAC-SHA-256. One token says nothing about
/// the next, or about any other server's, so a client that knows its own token and the ids the
/// migration plan names cannot work out another player's and take their seat.
///
/// Tokens are outside the simulation: nothing a game does or reports depends on one, so a run
/// replays the same whatever its tokens were.
struct TokenSource {
    key: [u8; 32],
    count: u64,
}

impl fmt::Debug for TokenSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The key stays out of logs.
        f.debug_struct("TokenSource")
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

impl TokenSource {
    fn new() -> Self {
        Self {
            key: Self::secret_key(),
            count: 0,
        }
    }

    /// The operating system's random source.
    #[cfg(not(target_arch = "wasm32"))]
    fn secret_key() -> [u8; 32] {
        let mut key = [0; 32];
        if let Err(error) = getrandom::getrandom(&mut key) {
            // Every desktop system has one; a server without it must not hand out tokens
            // anyone could guess.
            panic!("no random source for rejoin tokens: {error}");
        }
        key
    }

    /// The web player has no random source without a JavaScript backend (Phase 11): the
    /// standard library's hasher keys, which its runtime seeds, are the best it has.
    #[cfg(target_arch = "wasm32")]
    fn secret_key() -> [u8; 32] {
        use std::hash::{BuildHasher, Hasher};
        let mut key = [0; 32];
        for (i, chunk) in key.chunks_mut(8).enumerate() {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_usize(i);
            chunk.copy_from_slice(&hasher.finish().to_le_bytes());
        }
        key
    }

    fn next(&mut self) -> u64 {
        self.count += 1;
        let mac = hmac_sha256::HMAC::mac(self.count.to_le_bytes(), self.key);
        u64::from_le_bytes(mac[..8].try_into().expect("eight bytes"))
    }
}

/// A client's place in the game, kept while it is away.
#[derive(Debug, Clone)]
struct Seat {
    peer: PeerId,
    /// The client id a rejoin must name: the peer's own, or for a seat adopted in a host
    /// migration, the id the client had under the old host.
    claim: u64,
    /// Away this long, and why; `None` while connected.
    away: Option<(Duration, DisconnectReason)>,
}

/// What a server keeps of a rejoin token: enough to check one, not enough to forge it, so a
/// host can hand every client's to the one that would succeed it (Phase 61b). A one-way hash
/// (SHA-256), since every client of a listen server is sent every other's.
pub fn token_hash(token: u64) -> u64 {
    let mut input = [0; 20];
    input[..12].copy_from_slice(b"ackee rejoin");
    input[12..].copy_from_slice(&token.to_le_bytes());
    let digest = hmac_sha256::Hash::hash(&input);
    u64::from_le_bytes(digest[..8].try_into().expect("eight bytes"))
}

impl NetServer {
    /// A server over `transport` (already listening) whose clients must replicate the same
    /// schema (`schema_hash`). Terrain is unchecked until
    /// [`with_terrain_hash`](Self::with_terrain_hash); a level without terrain leaves it 0 on
    /// both sides.
    pub fn new(transport: impl Transport + 'static, config: NetConfig, schema_hash: u64) -> Self {
        Self {
            transport: Box::new(transport),
            config,
            schema_hash,
            terrain_hash: 0,
            peers: HashMap::new(),
            events: VecDeque::new(),
            tick: 0,
            handshakes: RateLimiter::new(HANDSHAKE_RATE, HANDSHAKE_BURST),
            seats: HashMap::new(),
            dropped: Default::default(),
            tokens: TokenSource::new(),
        }
    }

    /// A rejoin token nobody can guess, from the ones before or anything else
    /// ([`TokenSource`]).
    fn next_token(&mut self) -> u64 {
        self.tokens.next()
    }

    /// Every joined client's id and its rejoin token's hash, by id: what a listen server
    /// sends its clients so that one of them can take over (Phase 61b).
    pub fn seat_hashes(&self) -> Vec<(PeerId, u64)> {
        let mut seats: Vec<(PeerId, u64)> = self
            .seats
            .iter()
            .filter(|(_, seat)| seat.away.is_none())
            .map(|(hash, seat)| (seat.peer, *hash))
            .collect();
        seats.sort();
        seats
    }

    /// Keeps a seat for a client of another server, as if it had dropped from this one
    /// (Phase 61b): the client that rejoins naming `claim` with a token whose hash is
    /// `token_hash` takes it, and until then the seat's peer is `placeholder`, which the
    /// [`SessionEvent::Rejoined`] names as the old id. It is let go after the rejoin grace.
    pub fn adopt_seat(&mut self, claim: u64, token_hash: u64, placeholder: PeerId) {
        self.seats.insert(
            token_hash,
            Seat {
                peer: placeholder,
                claim,
                away: Some((Duration::ZERO, DisconnectReason::Remote)),
            },
        );
    }

    /// The clients whose connection dropped and whose seats are kept for them to rejoin.
    pub fn away_clients(&self) -> Vec<PeerId> {
        let mut away: Vec<PeerId> = self
            .seats
            .values()
            .filter(|seat| seat.away.is_some())
            .map(|seat| seat.peer)
            .collect();
        away.sort();
        away
    }

    /// Admits only clients whose terrain hashes to `terrain_hash` as well. The engine passes
    /// the hash of the level's terrain, so a client with edited or stale ground is turned
    /// away instead of falling through it.
    #[must_use]
    pub fn with_terrain_hash(mut self, terrain_hash: u64) -> Self {
        self.terrain_hash = terrain_hash;
        self
    }

    pub fn config(&self) -> &NetConfig {
        &self.config
    }

    pub fn schema_hash(&self) -> u64 {
        self.schema_hash
    }

    /// The terrain hash clients must bring.
    pub fn terrain_hash(&self) -> u64 {
        self.terrain_hash
    }

    /// How many handshakes the server starts: `rate` a second, up to `burst` at once
    /// (by default [`HANDSHAKE_RATE`] and [`HANDSHAKE_BURST`]).
    pub fn set_handshake_limit(&mut self, rate: f32, burst: f32) {
        self.handshakes = RateLimiter::new(rate, burst);
    }

    /// The simulation tick, counted with [`advance_tick`](Self::advance_tick).
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Counts one simulation tick and returns the new count. The engine calls it once per
    /// fixed step.
    pub fn advance_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    /// The clients that finished the handshake, by id.
    pub fn clients(&self) -> Vec<PeerId> {
        let mut clients: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(_, state)| **state == PeerState::Joined)
            .map(|(&peer, _)| peer)
            .collect();
        clients.sort();
        clients
    }

    pub fn is_joined(&self, peer: PeerId) -> bool {
        self.peers.get(&peer) == Some(&PeerState::Joined)
    }

    pub fn transport(&self) -> &dyn Transport {
        &*self.transport
    }

    pub fn transport_mut(&mut self) -> &mut dyn Transport {
        &mut *self.transport
    }

    /// Reads the transport and runs the handshake with new clients.
    pub fn update(&mut self, delta: Duration) {
        self.transport.update(delta);
        self.handshakes.advance(delta.as_secs_f32());
        while let Some(event) = self.transport.poll_event() {
            match event {
                TransportEvent::Connected(peer) if !self.handshakes.try_take() => {
                    self.transport.disconnect(peer);
                    self.events.push_back(SessionEvent::Refused {
                        peer,
                        refusal: Refusal::Busy,
                    });
                }
                TransportEvent::Connected(peer) => {
                    self.peers.insert(
                        peer,
                        PeerState::Handshaking {
                            waited: Duration::ZERO,
                        },
                    );
                }
                TransportEvent::Disconnected { peer, reason } => {
                    if self.peers.remove(&peer) == Some(PeerState::Joined) {
                        // A connection that went quiet keeps its seat; a client that left, or
                        // that this side dropped, does not.
                        let dropped = self.dropped.remove(&peer);
                        let lost = reason == DisconnectReason::TimedOut;
                        let seat = self.seats.values_mut().find(|seat| seat.peer == peer);
                        match seat {
                            Some(seat)
                                if lost && !dropped && !self.config.rejoin_grace.is_zero() =>
                            {
                                seat.away = Some((Duration::ZERO, reason.clone()));
                                self.events.push_back(SessionEvent::Away { peer, reason });
                            }
                            _ => {
                                self.seats.retain(|_, seat| seat.peer != peer);
                                self.events.push_back(SessionEvent::Left { peer, reason });
                            }
                        }
                    }
                }
            }
        }
        // Seats whose grace ran out: the client is gone.
        let grace = self.config.rejoin_grace;
        let mut expired = Vec::new();
        for (token, seat) in &mut self.seats {
            if let Some((away, reason)) = &mut seat.away {
                *away += delta;
                if *away > grace {
                    expired.push((*token, seat.peer, reason.clone()));
                }
            }
        }
        expired.sort_by_key(|(_, peer, _)| *peer);
        for (token, peer, reason) in expired {
            self.seats.remove(&token);
            self.events.push_back(SessionEvent::Left { peer, reason });
        }

        let mut peers: Vec<PeerId> = self.peers.keys().copied().collect();
        peers.sort();
        for peer in peers {
            let Some(state) = self.peers.get(&peer).copied() else {
                continue;
            };
            let next = match state {
                PeerState::Joined => PeerState::Joined,
                PeerState::Handshaking { waited } => {
                    match self.transport.receive(peer, Channel::ReliableOrdered) {
                        Some(bytes) => self.answer_hello(peer, &bytes),
                        None if waited + delta >= HANDSHAKE_TIMEOUT => {
                            self.events.push_back(SessionEvent::Refused {
                                peer,
                                refusal: Refusal::NoHello,
                            });
                            self.transport.disconnect(peer);
                            PeerState::Refusing {
                                left: Duration::ZERO,
                            }
                        }
                        None => PeerState::Handshaking {
                            waited: waited + delta,
                        },
                    }
                }
                PeerState::Refusing { left } => {
                    let left = left.saturating_sub(delta);
                    if left.is_zero() {
                        self.transport.disconnect(peer);
                    }
                    PeerState::Refusing { left }
                }
            };
            self.peers.insert(peer, next);
        }
    }

    fn answer_hello(&mut self, peer: PeerId, bytes: &[u8]) -> PeerState {
        let (outcome, rejoin) = match Handshake::decode(bytes) {
            Some(Handshake::Hello {
                protocol,
                schema_hash,
                terrain_hash,
                rejoin,
            }) => {
                // A seat kept for the client that held it, with the token it was given.
                let seat = rejoin.and_then(|rejoin| {
                    let hash = token_hash(rejoin.token);
                    self.seats
                        .get(&hash)
                        .filter(|seat| seat.claim == rejoin.client_id && seat.away.is_some())
                        .map(|_| (hash, rejoin.token))
                });
                (
                    self.check(protocol, schema_hash, terrain_hash, seat.is_some()),
                    seat,
                )
            }
            _ => (Err(Refusal::BadHello), None),
        };
        match outcome {
            Ok(()) => {
                let (token, rejoined_from) = match rejoin {
                    Some((hash, token)) => {
                        let seat = self.seats.get_mut(&hash).expect("found above");
                        let old = seat.peer;
                        seat.peer = peer;
                        seat.claim = peer.0;
                        seat.away = None;
                        (token, Some(old))
                    }
                    None => {
                        let token = self.next_token();
                        self.seats.insert(
                            token_hash(token),
                            Seat {
                                peer,
                                claim: peer.0,
                                away: None,
                            },
                        );
                        (token, None)
                    }
                };
                let welcome = Handshake::Welcome {
                    client_id: peer.0,
                    tick: self.tick,
                    tick_rate: self.config.tick_rate,
                    snapshot_rate: self.config.snapshot_rate,
                    token,
                    rejoined_from: rejoined_from.map_or(0, |old| old.0),
                };
                if let Err(error) =
                    self.transport
                        .send(peer, Channel::ReliableOrdered, &welcome.encode())
                {
                    tracing::warn!(%peer, %error, "could not send the welcome");
                }
                self.events.push_back(match rejoined_from {
                    Some(old) => SessionEvent::Rejoined { old, new: peer },
                    None => SessionEvent::Joined(peer),
                });
                PeerState::Joined
            }
            Err(refusal) => {
                let message = Handshake::Refused(refusal.clone());
                if let Err(error) =
                    self.transport
                        .send(peer, Channel::ReliableOrdered, &message.encode())
                {
                    tracing::debug!(%peer, %error, "could not send the refusal");
                }
                self.events
                    .push_back(SessionEvent::Refused { peer, refusal });
                PeerState::Refusing {
                    left: REFUSAL_GRACE,
                }
            }
        }
    }

    fn check(
        &self,
        protocol: u32,
        schema_hash: u64,
        terrain_hash: u64,
        rejoining: bool,
    ) -> Result<(), Refusal> {
        if protocol != PROTOCOL_VERSION {
            return Err(Refusal::Protocol {
                server: PROTOCOL_VERSION,
                client: protocol,
            });
        }
        if schema_hash != self.schema_hash {
            return Err(Refusal::Schema {
                server: self.schema_hash,
                client: schema_hash,
            });
        }
        if terrain_hash != self.terrain_hash {
            return Err(Refusal::Terrain {
                server: self.terrain_hash,
                client: terrain_hash,
            });
        }
        // Seats kept for clients that are away count: a client rejoining takes its own.
        let joined = self
            .peers
            .values()
            .filter(|state| **state == PeerState::Joined)
            .count()
            + self
                .seats
                .values()
                .filter(|seat| seat.away.is_some())
                .count();
        if !rejoining && joined >= self.config.max_clients as usize {
            return Err(Refusal::Full {
                max_clients: self.config.max_clients,
            });
        }
        Ok(())
    }

    /// Sends this frame's packets.
    pub fn flush(&mut self) {
        self.transport.flush();
    }

    pub fn poll_event(&mut self) -> Option<SessionEvent> {
        self.events.pop_front()
    }

    /// Drops a client. It gets a [`SessionEvent::Left`] once the transport confirms, and
    /// loses its seat.
    pub fn disconnect(&mut self, peer: PeerId) {
        self.dropped.insert(peer);
        self.transport.disconnect(peer);
    }
}

/// Where a [`NetClient`] stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientState {
    /// The transport is still connecting.
    Connecting,
    /// Connected; the hello is out, the answer not yet in.
    Handshaking,
    /// Part of the game.
    Joined {
        /// The id the server knows this client by.
        client_id: u64,
        /// The server's tick when it welcomed the client.
        tick: u64,
        tick_rate: u32,
        snapshot_rate: u32,
        /// The id this client had, when it rejoined its seat.
        rejoined_from: Option<u64>,
    },
    /// Over: refused, or disconnected before or after joining.
    Ended(LeaveReason),
}

/// Why a client's session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaveReason {
    Refused(Refusal),
    Disconnected(DisconnectReason),
}

/// The client side of a session: joins a server through the handshake.
#[derive(Debug)]
pub struct NetClient {
    transport: Box<dyn Transport>,
    schema_hash: u64,
    terrain_hash: u64,
    protocol: u32,
    state: ClientState,
    events: VecDeque<SessionEvent>,
    /// The seat to ask for back in the hello.
    rejoin: Option<Rejoin>,
    /// What this client brings to rejoin the seat the server gave it, kept after the session
    /// ends.
    ticket: Option<Rejoin>,
}

impl NetClient {
    /// A client over `transport` (already connecting) with this build's replication schema.
    pub fn new(transport: impl Transport + 'static, schema_hash: u64) -> Self {
        Self::with_protocol(transport, schema_hash, PROTOCOL_VERSION)
    }

    /// As [`new`](Self::new), over a transport already boxed.
    pub fn new_boxed(transport: Box<dyn Transport>, schema_hash: u64) -> Self {
        Self {
            transport,
            schema_hash,
            terrain_hash: 0,
            protocol: PROTOCOL_VERSION,
            state: ClientState::Connecting,
            events: VecDeque::new(),
            rejoin: None,
            ticket: None,
        }
    }

    /// Like [`new`](Self::new), claiming another protocol version: for tests of the version
    /// check.
    pub fn with_protocol(
        transport: impl Transport + 'static,
        schema_hash: u64,
        protocol: u32,
    ) -> Self {
        Self {
            transport: Box::new(transport),
            schema_hash,
            terrain_hash: 0,
            protocol,
            state: ClientState::Connecting,
            events: VecDeque::new(),
            rejoin: None,
            ticket: None,
        }
    }

    /// Asks the server for the seat this ticket names back (Phase 61a): the same entities and
    /// owner under a new id. A seat that is gone is a new seat.
    #[must_use]
    pub fn with_rejoin(mut self, rejoin: Rejoin) -> Self {
        self.rejoin = Some(rejoin);
        self
    }

    /// What this client brings to rejoin its seat, once the server gave it one; kept after
    /// the session ends, to rejoin with.
    pub fn rejoin_ticket(&self) -> Option<Rejoin> {
        self.ticket
    }

    /// Tells the server the hash of the terrain this client loaded. Servers whose terrain
    /// hashes to something else refuse the hello ([`Refusal::Terrain`]).
    #[must_use]
    pub fn with_terrain_hash(mut self, terrain_hash: u64) -> Self {
        self.terrain_hash = terrain_hash;
        self
    }

    /// The terrain hash this client says hello with.
    pub fn terrain_hash(&self) -> u64 {
        self.terrain_hash
    }

    pub fn state(&self) -> &ClientState {
        &self.state
    }

    pub fn is_joined(&self) -> bool {
        matches!(self.state, ClientState::Joined { .. })
    }

    /// The id the server knows this client by, once joined.
    pub fn client_id(&self) -> Option<PeerId> {
        match self.state {
            ClientState::Joined { client_id, .. } => Some(PeerId(client_id)),
            _ => None,
        }
    }

    pub fn transport(&self) -> &dyn Transport {
        &*self.transport
    }

    pub fn transport_mut(&mut self) -> &mut dyn Transport {
        &mut *self.transport
    }

    /// Reads the transport and runs the handshake.
    pub fn update(&mut self, delta: Duration) {
        self.transport.update(delta);
        while let Some(event) = self.transport.poll_event() {
            match event {
                TransportEvent::Connected(_) => {
                    if self.state == ClientState::Connecting {
                        let hello = Handshake::Hello {
                            protocol: self.protocol,
                            schema_hash: self.schema_hash,
                            terrain_hash: self.terrain_hash,
                            rejoin: self.rejoin,
                        };
                        if let Err(error) = self.transport.send(
                            PeerId::SERVER,
                            Channel::ReliableOrdered,
                            &hello.encode(),
                        ) {
                            tracing::warn!(%error, "could not send the hello");
                        }
                        self.state = ClientState::Handshaking;
                    }
                }
                TransportEvent::Disconnected { reason, .. } => {
                    if !matches!(self.state, ClientState::Ended(_)) {
                        self.state = ClientState::Ended(LeaveReason::Disconnected(reason.clone()));
                        self.events.push_back(SessionEvent::Left {
                            peer: PeerId::SERVER,
                            reason,
                        });
                    }
                }
            }
        }

        if self.state != ClientState::Handshaking {
            return;
        }
        let Some(bytes) = self
            .transport
            .receive(PeerId::SERVER, Channel::ReliableOrdered)
        else {
            return;
        };
        match Handshake::decode(&bytes) {
            Some(Handshake::Welcome {
                client_id,
                tick,
                tick_rate,
                snapshot_rate,
                token,
                rejoined_from,
            }) => {
                let rejoined_from = (rejoined_from != 0).then_some(rejoined_from);
                self.state = ClientState::Joined {
                    client_id,
                    tick,
                    tick_rate,
                    snapshot_rate,
                    rejoined_from,
                };
                self.ticket = Some(Rejoin { client_id, token });
                self.events.push_back(SessionEvent::Joined(PeerId::SERVER));
                if let Some(old) = rejoined_from {
                    self.events.push_back(SessionEvent::Rejoined {
                        old: PeerId(old),
                        new: PeerId(client_id),
                    });
                }
            }
            Some(Handshake::Refused(refusal)) => {
                self.state = ClientState::Ended(LeaveReason::Refused(refusal.clone()));
                self.events.push_back(SessionEvent::Refused {
                    peer: PeerId::SERVER,
                    refusal,
                });
                self.transport.disconnect(PeerId::SERVER);
            }
            _ => {
                let reason =
                    DisconnectReason::Protocol("the server's answer was not a welcome".into());
                self.state = ClientState::Ended(LeaveReason::Disconnected(reason.clone()));
                self.events.push_back(SessionEvent::Left {
                    peer: PeerId::SERVER,
                    reason,
                });
                self.transport.disconnect(PeerId::SERVER);
            }
        }
    }

    /// Sends this frame's packets.
    pub fn flush(&mut self) {
        self.transport.flush();
    }

    pub fn poll_event(&mut self) -> Option<SessionEvent> {
        self.events.pop_front()
    }

    /// Leaves the server.
    pub fn disconnect(&mut self) {
        self.transport.disconnect(PeerId::SERVER);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_messages_round_trip() {
        let messages = [
            Handshake::Hello {
                protocol: 1,
                schema_hash: 0xDEAD_BEEF_0000_0001,
                terrain_hash: 0x0000_0002_FEED_FACE,
                rejoin: None,
            },
            Handshake::Hello {
                protocol: 1,
                schema_hash: 2,
                terrain_hash: 3,
                rejoin: Some(Rejoin {
                    client_id: 4,
                    token: 5,
                }),
            },
            Handshake::Welcome {
                client_id: 7,
                tick: 12_345,
                tick_rate: 60,
                snapshot_rate: 30,
                token: 42,
                rejoined_from: 3,
            },
            Handshake::Refused(Refusal::Protocol {
                server: 2,
                client: 1,
            }),
            Handshake::Refused(Refusal::Schema {
                server: 1,
                client: 2,
            }),
            Handshake::Refused(Refusal::Terrain {
                server: 0xAAAA,
                client: 0,
            }),
            Handshake::Refused(Refusal::Full { max_clients: 16 }),
            Handshake::Refused(Refusal::BadHello),
            Handshake::Refused(Refusal::NoHello),
            Handshake::Refused(Refusal::Busy),
        ];
        for message in messages {
            let bytes = message.encode();
            assert_eq!(
                Handshake::decode(&bytes),
                Some(message.clone()),
                "{message:?}"
            );
            assert_eq!(
                Handshake::decode(&bytes[..bytes.len() - 1]),
                None,
                "truncated"
            );
            let mut longer = bytes.clone();
            longer.push(0);
            assert_eq!(Handshake::decode(&longer), None, "trailing bytes");
        }
        assert_eq!(Handshake::decode(&[]), None);
        assert_eq!(Handshake::decode(&[9, 0, 0, 0]), None, "unknown kind");
        assert_eq!(
            Handshake::decode(&[REFUSED, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            None
        );
    }

    #[test]
    fn refusals_explain_themselves() {
        assert_eq!(
            Refusal::Protocol {
                server: 2,
                client: 1
            }
            .to_string(),
            "protocol version 1 (the server runs 2)"
        );
        assert!(
            Refusal::Full { max_clients: 4 }
                .to_string()
                .contains("4 clients")
        );
        assert_eq!(
            Refusal::Terrain {
                server: 0x00ab,
                client: 0
            }
            .to_string(),
            "terrain 0000000000000000 (the server has 00000000000000ab)"
        );
    }
}
