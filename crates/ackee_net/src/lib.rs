//! Networking: server-authoritative client/server play.
//!
//! Phase 9 builds this crate up in steps. So far:
//! - [`transport`]: the [`Transport`] trait and its implementations: in-process
//!   [`transport::loopback`] for tests and play-in-editor, simulated [`NetworkConditions`] on
//!   any link, and native UDP with connect tokens and encryption in [`transport::udp`].
//! - The simulation model: [`NetConfig`] (`[net]` in `ackee.toml`: tick and snapshot rates),
//!   [`NetRole`]s, and [`session`]: a [`NetServer`] that admits [`NetClient`]s through a
//!   handshake checking the protocol version and the replication schema hash.
//! - Identity: [`NetId`]s derived from authored scene ids or allocated by the server, found
//!   through the [`NetEntityMap`] resource.
//! - The [`Replicated`] component: what the server sends to clients, to whom, and how.
//! - The [`ReplicationRegistry`]: which components and fields go on the wire, in an order
//!   both sides agree on (its schema hash is what the handshake checks), and how values
//!   are encoded with their quantization and entity references as ids.
//! - [`snapshot`]: delta snapshots against acknowledged baselines with relevancy and a
//!   priority budget, plus spawn and despawn messages; [`wire`] names every message kind.
//! - [`input`]: per-tick [`InputCommand`]s from the networked actions, axes and view, the
//!   server's jitter buffer, and the client clock that runs ahead of the server.
//! - [`prediction`]: the history, comparison and smoothing a client uses to simulate its
//!   own entities ahead of the server and re-simulate when the server disagrees.
//! - [`lag`]: where hittable entities were over the last quarter second, so a server can
//!   judge a client's shot against the world that client saw.
//! - [`rpc`]: calls to gameplay functions flagged to run on another machine, and the rate
//!   limit a server holds clients to.
//! - [`fuzzing`]: every decoder a peer's bytes reach, as fuzz targets with valid seeds and a
//!   mutation engine.
//! - [`auth`]: connect tokens, which a server reachable from a network asks for before it
//!   admits a client (Phase 69c).
//! - [`interpolation`]: per-entity pose buffers and the remote clock a client shows other
//!   entities from, a little in the past, smoothly; [`Teleported`] marks a snap.

pub mod auth;
pub mod compress;
pub mod config;
pub mod fuzzing;
pub mod ids;
pub mod input;
pub mod interpolation;
pub mod lag;
pub mod prediction;
pub mod registry;
pub mod replay;
pub mod replicated;
pub mod request;
pub mod role;
pub mod rpc;
pub mod session;
pub mod snapshot;
pub mod transport;
pub mod wire;

pub use auth::{Credential, JoinToken, TicketCheck, TicketState, TokenError, TokenGate, TokenKey};
pub use config::NetConfig;
pub use ids::{
    ALLOCATED_IDS_START, LOCAL_IDS_START, NetEntityMap, NetId, assign_net_id, assign_net_ids,
};
pub use input::{
    ClientClock, InputAck, InputBuffer, InputCommand, InputSchema, InputSender, LocalView,
};
pub use interpolation::{Pose, PoseBuffer, RemoteClock, Sampling, Teleported};
pub use lag::PoseHistory;
pub use prediction::{
    MAX_RESIMULATE_TICKS, Ownership, PredictionHistory, PredictionStats, Smoothing, values_match,
};
pub use registry::{
    FieldCondition, ReplicatedComponent, ReplicationRegistry, ReplicationSource, map_entities,
};
pub use replicated::{Dormant, NetGroups, Owner, Predict, Relevancy, Replicated, SpawnOwner};
pub use request::{NetRequest, split_address};
pub use role::{LocalClient, NetRole};
pub use rpc::{RateLimiter, RpcCall, RpcDesc, RpcError, RpcKind, RpcSchema, RpcStats};
pub use session::{
    Admission, ClientState, HANDSHAKE_TIMEOUT, LeaveReason, NetClient, NetServer, PROTOCOL_VERSION,
    Refusal, Rejoin, SessionEvent, TICKET_TIMEOUT, token_hash,
};
pub use snapshot::{
    ConnectionFilter, Despawn, FieldChange, OriginStamp, ReplicatedEntity, ScaleSettings,
    SnapshotClient, SnapshotError, SnapshotUpdate, Snapshotter, Spawn,
};
pub use transport::conditioned::{Conditioner, NetworkConditions, REORDER_DELAY};
pub use transport::loopback::{LoopbackClient, LoopbackHub, LoopbackServer};
pub use transport::relay::{LoopbackRelay, LoopbackRelayHub, Relay, RelayClient, RelayServer};
pub use transport::{
    Channel, ConnectionState, DisconnectReason, MAX_MESSAGE_BYTES, MAX_PACKET_BYTES,
    PACKET_PAYLOAD_BYTES, PeerId, PeerStats, SendError, Transport, TransportError, TransportEvent,
};
