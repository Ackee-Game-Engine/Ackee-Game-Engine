//! Data layers in networked play (Phase 77d): the server switches them, and each client
//! switches its own on the tick the server did.
//!
//! The server sends the whole set of layers that are on with the tick of the frame it switched
//! in -- the tick of the snapshot that frame sends, which is the first to hold whatever the
//! switch did to replicated entities -- on the reliable ordered channel, whenever the set
//! changes and to a client that has just been welcomed. A client keeps what it is sent until
//! its world reaches that tick (the last snapshot it applied is the server's at least that late)
//! and switches then, after the frame's snapshots: on a perfect connection the switch and the
//! snapshot of its tick arrive in the same frame, and the layer's entities appear on the client
//! on the same tick as on the server. A switch whose message is late (a resend after loss) is
//! made as soon as it arrives, and never before its tick.

use ackee_ecs::World;
use ackee_net::{Channel, PeerId, wire};
use ackee_reflect::binary::{BitReader, BitWriter, DecodeError};

use super::{ClientSession, ServerSession, send};
use crate::data_layers::DataLayers;

/// Bytes a layer's name may take on the wire.
const MAX_NAME_BYTES: usize = 64;

/// What a server last told its clients: the layers' generation. Lives on the
/// [`ServerSession`].
#[derive(Debug, Default)]
pub(super) struct DataLayersSync {
    sent: Option<u64>,
}

/// Switches a client has been sent and has yet to reach the tick of, oldest first. A world
/// resource on a client.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PendingDataLayers(pub Vec<(u64, Vec<String>)>);

fn encode(tick: u64, on: &[String]) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_bits(u64::from(wire::DATA_LAYERS), 8);
    writer.write_varint(tick);
    let on = &on[..on.len().min(wire::MAX_DATA_LAYERS)];
    writer.write_varint(on.len() as u64);
    for name in on {
        let mut end = name.len().min(MAX_NAME_BYTES);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        writer.write_bytes(&name.as_bytes()[..end]);
    }
    writer.finish()
}

/// A data layers message: `None` for another kind.
fn decode(bytes: &[u8]) -> Option<Result<(u64, Vec<String>), DecodeError>> {
    if wire::kind(bytes) != Some(wire::DATA_LAYERS) {
        return None;
    }
    let mut reader = BitReader::new(bytes);
    Some((|| {
        reader.read_bits(8)?;
        let tick = reader.read_varint()?;
        let count = usize::try_from(reader.read_varint()?)
            .map_err(|_| DecodeError::Invalid("too many data layers"))?;
        if count > wire::MAX_DATA_LAYERS {
            return Err(DecodeError::Invalid("too many data layers"));
        }
        let mut on = Vec::with_capacity(count);
        for _ in 0..count {
            let name = String::from_utf8(reader.read_bytes()?)
                .map_err(|_| DecodeError::Invalid("a layer name that is not UTF-8"))?;
            if name.is_empty() || name.len() > MAX_NAME_BYTES {
                return Err(DecodeError::Invalid(
                    "a layer name that is empty or too long",
                ));
            }
            on.push(name);
        }
        Ok((tick, on))
    })())
}

fn state(world: &World) -> Option<(u64, Vec<String>)> {
    let layers = world.resource::<DataLayers>()?;
    Some((layers.generation, layers.active_names()))
}

/// Server, after this frame's snapshots: the set to every client if a layer was switched since
/// it was last sent. A scene without data layers sends nothing.
pub(super) fn send_if_changed(world: &World, session: &mut ServerSession) {
    let Some((generation, on)) = state(world) else {
        return;
    };
    let unchanged = match session.data_layers.sent {
        Some(sent) => sent == generation,
        None => generation == 0,
    };
    if unchanged {
        return;
    }
    let bytes = encode(session.session.tick(), &on);
    for peer in session.session.clients() {
        send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
    }
    session.record_reliable(Channel::ReliableOrdered, &bytes);
    session.data_layers.sent = Some(generation);
}

/// The set a client that has just been welcomed is sent, where a layer has been switched.
pub(super) fn joined_message(world: &World, tick: u64) -> Option<Vec<u8>> {
    let (generation, on) = state(world)?;
    (generation > 0).then(|| encode(tick, &on))
}

/// Server: the set to clients that have just been welcomed.
pub(super) fn send_to_joined(world: &World, session: &mut ServerSession, joined: &[PeerId]) {
    let Some(bytes) = joined_message(world, session.session.tick()) else {
        return;
    };
    for &peer in joined {
        send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
    }
}

/// Client: keeps a switch for the tick it was made on.
pub(super) fn receive(world: &mut World, bytes: &[u8]) {
    match decode(bytes) {
        Some(Ok(switch)) => {
            if world.resource::<PendingDataLayers>().is_none() {
                world.insert_resource(PendingDataLayers::default());
            }
            world
                .resource_mut::<PendingDataLayers>()
                .expect("inserted above")
                .0
                .push(switch);
        }
        Some(Err(error)) => ackee_core::log::warn!(%error, "bad data layers message"),
        None => {}
    }
}

/// Client, after the frame's snapshots: makes the switches whose tick its world has reached.
pub(super) fn apply_due(world: &mut World) {
    let Some(pending) = world.resource_mut::<PendingDataLayers>() else {
        return;
    };
    if pending.0.is_empty() {
        return;
    }
    let reached = world
        .resource::<ClientSession>()
        .and_then(|s| s.server_tick);
    let pending = world
        .resource_mut::<PendingDataLayers>()
        .expect("checked above");
    let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut pending.0)
        .into_iter()
        .partition(|(tick, _)| reached.is_none_or(|now| now >= *tick));
    pending.0 = later;
    if let Some((_, on)) = due.into_iter().last() {
        crate::data_layers::apply_set(world, &on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_round_trips_and_bad_ones_are_refused() {
        let on = vec!["night".to_owned(), "quest: bridge built".to_owned()];
        let bytes = encode(1234, &on);
        assert!(wire::acceptable_from_server(&bytes));
        assert_eq!(decode(&bytes), Some(Ok((1234, on))));
        assert_eq!(decode(&[wire::SCENES]), None);
        let mut empty_name = BitWriter::new();
        empty_name.write_bits(u64::from(wire::DATA_LAYERS), 8);
        empty_name.write_varint(1);
        empty_name.write_varint(1);
        empty_name.write_bytes(b"");
        assert!(matches!(decode(&empty_name.finish()), Some(Err(_))));
        let most: Vec<String> = (0..wire::MAX_DATA_LAYERS + 5)
            .map(|i| format!("{i:0>64}"))
            .collect();
        let bytes = encode(u64::MAX, &most);
        assert!(
            wire::acceptable_from_server(&bytes),
            "{} bytes",
            bytes.len()
        );
        assert_eq!(
            decode(&bytes).unwrap().unwrap().1.len(),
            wire::MAX_DATA_LAYERS
        );
    }
}
