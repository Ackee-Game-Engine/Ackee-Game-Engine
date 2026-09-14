//! Networking: server-authoritative client/server play.
//!
//! Phase 9 builds this crate up in steps. So far:
//! - [`transport`]: the [`Transport`] trait and its implementations: in-process
//!   [`transport::loopback`] for tests and play-in-editor, simulated [`NetworkConditions`] on
//!   any link, and native UDP with connect tokens and encryption in [`transport::udp`].

pub mod transport;

pub use transport::conditioned::{Conditioner, NetworkConditions, REORDER_DELAY};
pub use transport::loopback::{LoopbackClient, LoopbackHub, LoopbackServer};
pub use transport::{
    Channel, ConnectionState, DisconnectReason, MAX_MESSAGE_BYTES, MAX_PACKET_BYTES,
    PACKET_PAYLOAD_BYTES, PeerId, PeerStats, SendError, Transport, TransportError, TransportEvent,
};
