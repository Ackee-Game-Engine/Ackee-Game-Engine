//! Message kinds: the first byte of every message a session or the layers above it send,
//! so a receiver knows what it is looking at. One namespace for every channel.

/// A client's first message: protocol version, schema hash and terrain hash (reliable
/// ordered).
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
/// A client's newest applied snapshot tick (unreliable).
pub const ACK: u8 = 7;
/// A client's last few input commands (unreliable).
pub const INPUT: u8 = 8;
/// The server's tick and how many of a client's commands it holds (unreliable).
pub const INPUT_ACK: u8 = 9;
/// Who owns a replicated entity (reliable ordered).
pub const OWNER: u8 = 10;
/// A call to a gameplay function on another machine (reliable ordered or unreliable).
pub const RPC: u8 = 11;
/// Something gameplay did to a cosmetic ragdoll, for clients to repeat (reliable ordered).
pub const RAGDOLL: u8 = 12;
/// The weather and the clock, whole, with the bolts scheduled this tick (reliable ordered).
pub const WEATHER: u8 = 13;
/// The scenes the server has added to the level, whole: each one's namespace and path
/// (reliable ordered, Phase 43e).
pub const SCENES: u8 = 14;
/// A client's voice: one numbered Opus frame (unreliable, Phase 61c).
pub const VOICE: u8 = 15;
/// A voice the server forwards: the speaker's id, then the frame (unreliable, Phase 61c).
pub const VOICE_FROM: u8 = 16;
/// A client muted or unmuted a speaker, so the server stops forwarding them (reliable
/// ordered, Phase 61c).
pub const VOICE_MUTE: u8 = 17;
/// A listen server's clients, each id with its rejoin token's hash, so the one that succeeds
/// the host can keep the others' seats (reliable ordered, Phase 61b).
pub const MIGRATION: u8 = 18;
/// Connections of a destructible the server broke: its network id, then their indices
/// (reliable ordered, Phase 62b).
pub const FRACTURE: u8 = 19;
/// A connect token the host signed for a client's checked auth ticket, which the client says
/// hello again with (reliable ordered, Phase 69c). 21: Phase 55c's [`SNAPSHOT_FAR`] took 20
/// first.
pub const ISSUED: u8 = 21;
/// The most connections one fracture message names; more go in several.
pub const MAX_FRACTURE_CONNECTIONS: usize = 512;
/// Replicated state for one tick in a session whose world origin has moved (Phase 55c): a
/// [`SNAPSHOT`] with the origin its positions are relative to before the rest (unreliable
/// sequenced). A session whose origin never moves sends only [`SNAPSHOT`]s, byte for byte as
/// before.
pub const SNAPSHOT_FAR: u8 = 20;

/// A server's message compressed (Phase 88c): the length it unpacks to, then an LZ4 block of
/// it ([`crate::compress`]). Sent in place of a spawn or snapshot where that is smaller and
/// the server compresses (`net.compression`); never holds another packed message.
pub const PACKED: u8 = 22;
/// An anti-cheat service's message between a client and the server (Phase 88e): opaque bytes
/// the shim on one side hands the one on the other (reliable ordered).
pub const ANTI_CHEAT: u8 = 23;
/// The most bytes of one anti-cheat message, after its kind.
pub const MAX_ANTI_CHEAT_BYTES: usize = 2048;
/// The data layers that are on, and the server tick they were switched on (Phase 77d):
/// reliable ordered, whenever the server switches one and to a client that has just joined.
pub const DATA_LAYERS: u8 = 24;
/// Data layers one message may name.
pub const MAX_DATA_LAYERS: usize = 64;

/// Painted trees the server felled: the terrain's network id, whether they lie already, then
/// each tile's trees and the way they fall (reliable ordered).
pub const TREES: u8 = 25;
/// The most trees one message names; more go in several.
pub const MAX_FELLED_TREES: usize = 512;

/// The scene the server is in, for a client to load: a count of the server's scenes, its tick,
/// the scene's terrain hash and its path in the assets (reliable ordered). Nothing else of the
/// game follows until the client is [`READY`].
pub const TRAVEL: u8 = 26;
/// A client has the scene a [`TRAVEL`] named: its count, and the terrain it loaded (reliable
/// ordered).
pub const READY: u8 = 27;
/// The longest path of a scene a [`TRAVEL`] names.
pub const MAX_SCENE_PATH_BYTES: usize = 255;

/// The kind of a message, if it has one.
pub fn kind(bytes: &[u8]) -> Option<u8> {
    bytes.first().copied()
}

/// The largest message of `kind` a server accepts from a client; `None` for kinds clients
/// never send. A server treats anything else as misbehavior.
///
/// Every limit sits well above the largest message a correct client makes: a hello is
/// at most 1,073 bytes (with a store's auth ticket of [`crate::auth::MAX_TICKET_BYTES`]), an acknowledgement at most 11, an input message with the most actions and axes
/// an input map may have under 800, and an RPC at most [`crate::rpc::MAX_RPC_BYTES`].
pub fn max_from_client(kind: u8) -> Option<usize> {
    match kind {
        HELLO => Some(1200),
        ACK => Some(32),
        INPUT => Some(1024),
        RPC => Some(crate::rpc::MAX_RPC_BYTES),
        // A frame number and an Opus frame of at most 400 bytes; a speaker and a flag.
        VOICE => Some(403),
        VOICE_MUTE => Some(6),
        ANTI_CHEAT => Some(1 + MAX_ANTI_CHEAT_BYTES),
        READY => Some(13),
        _ => None,
    }
}

/// The largest message of `kind` a client accepts from a server; `None` for kinds servers
/// never send.
///
/// Spawns carry every replicated field of an entity and a snapshot may exceed its budget
/// for one large entity, so both may use the transport's whole
/// [`MAX_MESSAGE_BYTES`](crate::MAX_MESSAGE_BYTES); the rest are small. A weather message is
/// the whole state — ten transitions of five floats, the clock and a preset name — plus the
/// bolts of one tick, which comes to a few hundred bytes at most.
pub fn max_from_server(kind: u8) -> Option<usize> {
    match kind {
        WELCOME | REFUSED => Some(64),
        ISSUED => Some(1 + crate::auth::TOKEN_BYTES),
        SPAWN | SNAPSHOT | SNAPSHOT_FAR => Some(crate::MAX_MESSAGE_BYTES),
        DESPAWN | OWNER | INPUT_ACK => Some(64),
        RPC => Some(crate::rpc::MAX_RPC_BYTES),
        RAGDOLL => Some(4096),
        WEATHER => Some(2048),
        // At most `MAX_SENT_SCENES` paths of at most 255 bytes each, with their namespaces.
        SCENES => Some(20_000),
        VOICE_FROM => Some(407),
        // A count, then an id, a token hash and an address for each client a server may have.
        MIGRATION => Some(3 + 24 * crate::NetConfig::MAX_CLIENTS as usize),
        FRACTURE => Some(9 + 4 * MAX_FRACTURE_CONNECTIONS),
        // What it unpacks to is judged again, as the message it holds.
        PACKED => Some(crate::MAX_MESSAGE_BYTES),
        ANTI_CHEAT => Some(1 + MAX_ANTI_CHEAT_BYTES),
        // A tick and a count, then at most `MAX_DATA_LAYERS` names of at most 64 bytes.
        DATA_LAYERS => Some(16 + 66 * MAX_DATA_LAYERS),
        // An id, a flag and an end; a tree takes up to 5 bytes, and 5 more when it starts a tile.
        TREES => Some(16 + 10 * MAX_FELLED_TREES),
        TRAVEL => Some(21 + MAX_SCENE_PATH_BYTES),
        _ => None,
    }
}

/// Whether a server accepts `bytes` from a client, by its kind and size.
pub fn acceptable_from_client(bytes: &[u8]) -> bool {
    kind(bytes)
        .and_then(max_from_client)
        .is_some_and(|max| bytes.len() <= max)
}

/// Whether a client accepts `bytes` from a server, by its kind and size.
pub fn acceptable_from_server(bytes: &[u8]) -> bool {
    kind(bytes)
        .and_then(max_from_server)
        .is_some_and(|max| bytes.len() <= max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_a_direction_and_a_limit() {
        for kind in [HELLO, ACK, INPUT, RPC, VOICE, VOICE_MUTE, ANTI_CHEAT, READY] {
            assert!(max_from_client(kind).is_some(), "clients send {kind}");
        }
        for kind in [
            WELCOME,
            REFUSED,
            SPAWN,
            DESPAWN,
            SNAPSHOT,
            INPUT_ACK,
            OWNER,
            RPC,
            RAGDOLL,
            WEATHER,
            SCENES,
            VOICE_FROM,
            MIGRATION,
            FRACTURE,
            SNAPSHOT_FAR,
            ISSUED,
            PACKED,
            ANTI_CHEAT,
            DATA_LAYERS,
            TREES,
            TRAVEL,
        ] {
            assert!(max_from_server(kind).is_some(), "servers send {kind}");
        }
        for kind in [
            0,
            21,
            200,
            255,
            WELCOME,
            SPAWN,
            SNAPSHOT,
            OWNER,
            RAGDOLL,
            WEATHER,
            SCENES,
            VOICE_FROM,
            MIGRATION,
            FRACTURE,
            SNAPSHOT_FAR,
            PACKED,
            DATA_LAYERS,
            TREES,
            TRAVEL,
        ] {
            assert!(
                max_from_client(kind).is_none(),
                "clients do not send {kind}"
            );
        }
        assert!(max_from_server(HELLO).is_none() && max_from_server(ACK).is_none());
        assert!(max_from_server(READY).is_none());
        assert!(max_from_server(VOICE).is_none() && max_from_server(VOICE_MUTE).is_none());
    }

    #[test]
    fn messages_are_judged_by_kind_and_size() {
        assert!(acceptable_from_client(&[ACK, 1]));
        assert!(!acceptable_from_client(&[]));
        assert!(!acceptable_from_client(&[SNAPSHOT, 1]));
        let mut rpc = vec![RPC; crate::rpc::MAX_RPC_BYTES];
        assert!(acceptable_from_client(&rpc));
        rpc.push(0);
        assert!(!acceptable_from_client(&rpc));
        assert!(acceptable_from_server(&rpc[..100]));
        assert!(!acceptable_from_server(&[INPUT; 8]));
    }
}
