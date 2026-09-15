//! Message kinds: the first byte of every message a session or the layers above it send,
//! so a receiver knows what it is looking at. One namespace for every channel.

/// A client's first message: protocol version and schema hash (reliable ordered).
pub const HELLO: u8 = 1;
/// The server's answer to a hello it accepts (reliable ordered).
pub const WELCOME: u8 = 2;
/// The server's answer to a hello it refuses (reliable ordered).
pub const REFUSED: u8 = 3;
/// An entity that was not in the level appeared (reliable ordered).
pub const SPAWN: u8 = 4;
/// An entity went away (reliable ordered).
pub const DESPAWN: u8 = 5;
/// Replicated state for one tick (unreliable sequenced).
pub const SNAPSHOT: u8 = 6;
/// A client's newest applied snapshot tick (unreliable sequenced).
pub const ACK: u8 = 7;

/// The kind of a message, if it has one.
pub fn kind(bytes: &[u8]) -> Option<u8> {
    bytes.first().copied()
}
