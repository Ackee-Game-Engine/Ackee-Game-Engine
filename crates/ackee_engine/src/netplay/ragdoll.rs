//! Ragdolls in networked play.
//!
//! Every replicated ragdoll's mode goes out in snapshots (the `Ragdoll` replication source).
//! On top of that:
//! - a server captures each ragdoll's `NetworkPose` `NETWORK_POSE_RATE` times a second,
//!   which the replication source sends: the root bone's position for every ragdoll, and
//!   every bone's rotation for `RagdollNetwork::Replicated` ones, which clients show as a
//!   kinematic puppet;
//! - for a `RagdollNetwork::Cosmetic` ragdoll, the server sends what gameplay did to it
//!   (mode changes, impulses, get-ups) to the clients it is relevant to, on the reliable
//!   ordered channel, and they do the same to their own copy, which then simulates by itself
//!   while its root bone is pulled toward the server's.

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_net::{Channel, NetEntityMap, NetId, Replicated, wire};
use ackee_ragdoll::{NETWORK_POSE_RATE, Ragdoll, RagdollCommand, RagdollMode, RagdollNetwork};
use ackee_reflect::binary::{BitReader, BitWriter, DecodeError};

use super::{ClientSession, ServerSession};

const SET_MODE: u64 = 0;
const IMPULSE: u64 = 1;
const GET_UP: u64 = 2;

/// Server, after a simulated tick: captures the ragdolls' poses at their network rate.
pub(super) fn capture(world: &mut World, tick: u64, tick_rate: u32) {
    let interval = u64::from((tick_rate / NETWORK_POSE_RATE).max(1));
    if !tick.is_multiple_of(interval) {
        return;
    }
    let entities: Vec<Entity> = world
        .query_ref::<(Entity, &Ragdoll, &Replicated)>()
        .map(|(e, _, _)| e)
        .collect();
    for entity in entities {
        if let Some(ragdoll) = world.get_mut::<Ragdoll>(entity) {
            ragdoll.capture_network_pose();
        }
    }
}

/// A command as a message.
fn encode(id: NetId, command: &RagdollCommand) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_bits(u64::from(wire::RAGDOLL), 8);
    writer.write_varint(u64::from(id.0));
    let vector = |writer: &mut BitWriter, v: Vec3| {
        for x in v.to_array() {
            writer.write_f32(x);
        }
    };
    match command {
        RagdollCommand::SetMode {
            mode,
            blend_seconds,
        } => {
            writer.write_bits(SET_MODE, 2);
            let (index, root_bone) = match mode {
                RagdollMode::Kinematic => (0, ""),
                RagdollMode::Dynamic => (1, ""),
                RagdollMode::Powered => (2, ""),
                RagdollMode::Partial { root_bone } => (3, root_bone.as_str()),
            };
            writer.write_bits(index, 2);
            writer.write_bytes(root_bone.as_bytes());
            writer.write_f32(*blend_seconds);
        }
        RagdollCommand::Impulse {
            bone,
            impulse,
            point,
        } => {
            writer.write_bits(IMPULSE, 2);
            writer.write_varint(*bone as u64);
            vector(&mut writer, *impulse);
            vector(&mut writer, *point);
        }
        RagdollCommand::GetUp { seconds } => {
            writer.write_bits(GET_UP, 2);
            writer.write_f32(*seconds);
        }
    }
    writer.finish()
}

/// A ragdoll message: `None` for another kind of message.
pub(super) fn decode(bytes: &[u8]) -> Option<Result<(NetId, RagdollCommand), DecodeError>> {
    if wire::kind(bytes) != Some(wire::RAGDOLL) {
        return None;
    }
    let mut reader = BitReader::new(bytes);
    Some((|| {
        reader.read_bits(8)?;
        let id = u32::try_from(reader.read_varint()?)
            .map_err(|_| DecodeError::Invalid("entity id out of range"))?;
        let vector = |reader: &mut BitReader<'_>| -> Result<Vec3, DecodeError> {
            Ok(Vec3::new(
                reader.read_f32()?,
                reader.read_f32()?,
                reader.read_f32()?,
            ))
        };
        let command = match reader.read_bits(2)? {
            SET_MODE => {
                let index = reader.read_bits(2)?;
                let root_bone = String::from_utf8(reader.read_bytes()?)
                    .map_err(|_| DecodeError::Invalid("root bone is not UTF-8"))?;
                let blend_seconds = reader.read_f32()?;
                let mode = match index {
                    0 => RagdollMode::Kinematic,
                    1 => RagdollMode::Dynamic,
                    2 => RagdollMode::Powered,
                    _ => RagdollMode::Partial { root_bone },
                };
                RagdollCommand::SetMode {
                    mode,
                    blend_seconds,
                }
            }
            IMPULSE => {
                let bone = usize::try_from(reader.read_varint()?)
                    .map_err(|_| DecodeError::Invalid("bone out of range"))?;
                RagdollCommand::Impulse {
                    bone,
                    impulse: vector(&mut reader)?,
                    point: vector(&mut reader)?,
                }
            }
            GET_UP => RagdollCommand::GetUp {
                seconds: reader.read_f32()?,
            },
            _ => return Err(DecodeError::Invalid("unknown ragdoll command")),
        };
        if !command_is_finite(&command) {
            return Err(DecodeError::Invalid(
                "a ragdoll command with a non-finite number",
            ));
        }
        Ok((NetId(id), command))
    })())
}

fn command_is_finite(command: &RagdollCommand) -> bool {
    match command {
        RagdollCommand::SetMode { blend_seconds, .. } => blend_seconds.is_finite(),
        RagdollCommand::Impulse { impulse, point, .. } => impulse.is_finite() && point.is_finite(),
        RagdollCommand::GetUp { seconds } => seconds.is_finite(),
    }
}

/// Server, sending: what gameplay did to cosmetic ragdolls, to the clients each is relevant
/// to. Commands of replicated ragdolls are dropped (their pose says it all), and so are those
/// of ragdolls without a network id.
pub(super) fn send_commands(world: &mut World, session: &mut ServerSession) {
    let entities: Vec<Entity> = world
        .query_ref::<(Entity, &Ragdoll)>()
        .map(|(e, _)| e)
        .collect();
    let clients = session.session.clients();
    for entity in entities {
        let id = world.get::<NetId>(entity).copied();
        let replicated = world.has::<Replicated>(entity);
        let Some(ragdoll) = world.get_mut::<Ragdoll>(entity) else {
            continue;
        };
        let commands = ragdoll.take_commands();
        let (Some(id), true, RagdollNetwork::Cosmetic) = (id, replicated, ragdoll.network) else {
            continue;
        };
        for command in &commands {
            let bytes = encode(id, command);
            session.record_reliable(Channel::ReliableOrdered, &bytes);
            for &peer in &clients {
                if !session.snapshots.is_relevant(peer, id) {
                    continue;
                }
                if let Err(error) =
                    session
                        .session
                        .transport_mut()
                        .send(peer, Channel::ReliableOrdered, &bytes)
                {
                    ackee_core::log::warn!(%peer, %error, "could not send a ragdoll command");
                } else {
                    session.stats.ragdoll_commands += 1;
                }
            }
        }
    }
}

/// Client: repeats a command on its copy of the ragdoll.
pub(super) fn apply(world: &mut World, session: &mut ClientSession, bytes: &[u8]) {
    let (id, command) = match decode(bytes) {
        Some(Ok(decoded)) => decoded,
        Some(Err(error)) => {
            ackee_core::log::warn!(%error, "bad ragdoll message");
            return;
        }
        None => return,
    };
    let Some(entity) = world
        .resource::<NetEntityMap>()
        .and_then(|map| map.entity(world, id))
    else {
        return;
    };
    if let Some(ragdoll) = world.get_mut::<Ragdoll>(entity) {
        if let RagdollCommand::Impulse { bone, .. } = &command
            && ragdoll.bone_names().count() <= *bone
        {
            return;
        }
        ragdoll.apply_command(command);
        session.stats.ragdoll_commands += 1;
    }
}

/// Client, sending: a client's own ragdoll commands go nowhere.
pub(super) fn discard_commands(world: &mut World) {
    for (_, ragdoll) in world.query::<(Entity, &mut Ragdoll)>() {
        ragdoll.take_commands();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_round_trip() {
        let commands = [
            RagdollCommand::SetMode {
                mode: RagdollMode::Partial {
                    root_bone: "spine".into(),
                },
                blend_seconds: 0.25,
            },
            RagdollCommand::SetMode {
                mode: RagdollMode::Dynamic,
                blend_seconds: 0.0,
            },
            RagdollCommand::Impulse {
                bone: 7,
                impulse: Vec3::new(1.0, -2.0, 30.5),
                point: Vec3::new(0.25, 1.5, -3.0),
            },
            RagdollCommand::GetUp { seconds: 1.5 },
        ];
        for command in commands {
            let bytes = encode(NetId(42), &command);
            let (id, back) = decode(&bytes).unwrap().unwrap();
            assert_eq!(id, NetId(42));
            assert_eq!(back, command);
            for cut in 1..bytes.len() {
                assert!(
                    !matches!(decode(&bytes[..cut]), Some(Ok(_))),
                    "cut at {cut} of {command:?}"
                );
            }
        }
        assert!(decode(&[wire::ACK]).is_none());
        let bad = encode(NetId(1), &RagdollCommand::GetUp { seconds: f32::NAN });
        assert!(matches!(decode(&bad), Some(Err(_))), "non-finite numbers");
    }
}
