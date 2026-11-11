//! Added scenes in networked play (Phase 43e): the server decides which scenes are in the
//! level, and its clients add and remove the same ones, in the same namespaces.
//!
//! An added scene's authored entities derive their network ids from their namespaced scene ids
//! (`NetId::derived`), so a client that has added a scene in the namespace the server added it
//! in has the server's entities without a spawn message for any of them, exactly as it has the
//! level's own. What it needs is the list: the server sends every added scene's namespace and
//! path, whole, whenever the list changes and to a client that has just been welcomed, on the
//! reliable ordered channel. A client reconciles to it at once: what the server no longer has
//! goes, what it has that the client lacks comes in the server's namespace. Snapshots that name
//! entities of a scene the client has not spawned yet are ignored for those entities until it
//! has, as they are for any entity a client does not know.
//!
//! A client's own `scene_add` and its streaming volumes defer to the server: its volumes do not
//! act (the server's, measuring its own sources, decide), and a scene it adds itself is taken
//! away again on its next frame, held to the list the server last sent (none, before the
//! first).
//!
//! On the server, an added scene's authored entities are level entities like the level's own:
//! their ids are derived, not allocated, so they are never sent as spawns.

use ackee_ecs::World;
use ackee_net::{Channel, PeerId, wire};
use ackee_reflect::binary::{BitReader, BitWriter, DecodeError};
use ackee_scene::AddedScenes;

use super::{ClientSession, ServerSession, send};

/// What a client was last told: the server's added scenes. Lives on the [`ClientSession`].
#[derive(Debug, Default)]
pub(super) struct ServerScenes {
    list: SceneList,
}

/// Added scenes one message may list; a server with more sends the first this many.
pub const MAX_SENT_SCENES: usize = 64;
/// Bytes a path may take on the wire.
const MAX_PATH_BYTES: usize = 255;

/// The scenes as the server lists them: namespace and path, in namespace order.
type SceneList = Vec<(u64, String)>;

/// What the server last told its clients. Lives on the [`ServerSession`].
#[derive(Debug, Default)]
pub(super) struct ScenesSync {
    sent: Option<SceneList>,
}

fn current(world: &World) -> SceneList {
    let mut list: SceneList = world
        .resource::<AddedScenes>()
        .map(|added| {
            added
                .scenes
                .iter()
                .map(|s| (s.namespace, s.path.clone()))
                .collect()
        })
        .unwrap_or_default();
    list.sort();
    list.truncate(MAX_SENT_SCENES);
    list
}

fn encode(list: &SceneList) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_bits(u64::from(wire::SCENES), 8);
    writer.write_varint(list.len() as u64);
    for (namespace, path) in list {
        writer.write_varint(*namespace);
        let mut end = path.len().min(MAX_PATH_BYTES);
        while !path.is_char_boundary(end) {
            end -= 1;
        }
        writer.write_bytes(&path.as_bytes()[..end]);
    }
    writer.finish()
}

/// A scenes message: `None` for another kind of message.
fn decode(bytes: &[u8]) -> Option<Result<SceneList, DecodeError>> {
    if wire::kind(bytes) != Some(wire::SCENES) {
        return None;
    }
    let mut reader = BitReader::new(bytes);
    Some((|| {
        reader.read_bits(8)?;
        let count = usize::try_from(reader.read_varint()?)
            .map_err(|_| DecodeError::Invalid("too many scenes"))?;
        if count > MAX_SENT_SCENES {
            return Err(DecodeError::Invalid("too many scenes"));
        }
        let mut list = Vec::with_capacity(count);
        for _ in 0..count {
            let namespace = reader.read_varint()?;
            if !(1..=ackee_scene::ids::MAX_NAMESPACES).contains(&namespace) {
                return Err(DecodeError::Invalid("a namespace out of range"));
            }
            let path = String::from_utf8(reader.read_bytes()?)
                .map_err(|_| DecodeError::Invalid("a path that is not UTF-8"))?;
            if path.is_empty() || path.len() > MAX_PATH_BYTES {
                return Err(DecodeError::Invalid("a path that is empty or too long"));
            }
            list.push((namespace, path));
        }
        Ok(list)
    })())
}

/// Server, after this frame's snapshots: sends the list to every client if it has changed.
/// A game that never adds a scene sends nothing at all.
pub(super) fn send_if_changed(world: &World, session: &mut ServerSession) {
    let list = current(world);
    let unchanged = match &session.scenes.sent {
        Some(sent) => *sent == list,
        None => list.is_empty(),
    };
    if unchanged {
        return;
    }
    let bytes = encode(&list);
    for peer in session.session.clients() {
        send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
        session.stats.scene_messages += 1;
    }
    session.record_reliable(Channel::ReliableOrdered, &bytes);
    session.scenes.sent = Some(list);
}

/// The list a client that has just been welcomed is sent, where there is one.
pub(super) fn joined_message(world: &World) -> Option<Vec<u8>> {
    let list = current(world);
    (!list.is_empty()).then(|| encode(&list))
}

/// Server: the list to clients that have just been welcomed, where there is one.
pub(super) fn send_to_joined(world: &World, session: &mut ServerSession, joined: &[PeerId]) {
    let Some(bytes) = joined_message(world) else {
        return;
    };
    for &peer in joined {
        send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
        session.stats.scene_messages += 1;
    }
}

/// Client: makes its added scenes the server's.
pub(super) fn apply(world: &mut World, session: &mut ClientSession, bytes: &[u8]) {
    let list = match decode(bytes) {
        Some(Ok(list)) => list,
        Some(Err(error)) => {
            ackee_core::log::warn!(%error, "bad scenes message");
            return;
        }
        None => return,
    };
    session.stats.scene_messages += 1;
    reconcile(world, &list);
    session.server_scenes.list = list;
}

/// Client, every frame while joined: a scene this machine added itself, that the server's list
/// does not have, goes again. Only removals: what the server has comes with its list.
pub(super) fn hold_to_server(world: &mut World, session: &ClientSession) {
    let Some(added) = world.resource_mut::<AddedScenes>() else {
        return;
    };
    let list = &session.server_scenes.list;
    let own: Vec<u32> = added
        .scenes
        .iter()
        .filter(|s| !list.iter().any(|(n, p)| *n == s.namespace && *p == s.path))
        .map(|s| s.handle)
        .collect();
    for handle in own {
        ackee_core::log::debug!(handle, "a client's own added scene; the server decides");
        added.remove(handle);
    }
}

/// Removes the added scenes `list` does not have and adds the ones it has that are missing, in
/// its namespaces.
fn reconcile(world: &mut World, list: &SceneList) {
    if world.resource::<AddedScenes>().is_none() {
        world.insert_resource(AddedScenes::default());
    }
    let added = world.resource_mut::<AddedScenes>().expect("inserted above");
    let stale: Vec<u32> = added
        .scenes
        .iter()
        .filter(|s| !list.iter().any(|(n, p)| *n == s.namespace && *p == s.path))
        .map(|s| s.handle)
        .collect();
    for handle in stale {
        added.remove(handle);
    }
    for (namespace, path) in list {
        let present = added
            .scenes
            .iter()
            .any(|s| s.namespace == *namespace && s.path == *path);
        if !present && added.add_in(*namespace, path).is_none() {
            ackee_core::log::warn!(%path, namespace, "cannot add the server's scene");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_round_trips() {
        let list = vec![
            (1, "arena/crates.ron".to_owned()),
            (3, "levels/east.ron".to_owned()),
        ];
        let bytes = encode(&list);
        assert!(wire::acceptable_from_server(&bytes));
        assert_eq!(decode(&bytes).unwrap().unwrap(), list);
        assert!(decode(&[wire::ACK]).is_none());
    }

    #[test]
    fn a_list_out_of_range_does_not_get_in() {
        let bytes = encode(&vec![(0, "a.ron".to_owned())]);
        assert!(decode(&bytes).unwrap().is_err());
        let bytes = encode(&vec![(2, String::new())]);
        assert!(decode(&bytes).unwrap().is_err());
    }

    #[test]
    fn a_client_takes_the_servers_scenes_in_its_namespaces() {
        let mut world = World::new();
        let mut mine = AddedScenes::default();
        // One the server also has, one it does not, and one in the wrong namespace.
        mine.add_in(1, "arena/crates.ron");
        mine.add_in(2, "levels/mine.ron");
        mine.add_in(3, "levels/east.ron");
        world.insert_resource(mine);
        reconcile(
            &mut world,
            &vec![
                (1, "arena/crates.ron".to_owned()),
                (2, "levels/east.ron".to_owned()),
            ],
        );
        let added = world.resource::<AddedScenes>().unwrap();
        let now: Vec<(u64, &str)> = added
            .scenes
            .iter()
            .map(|s| (s.namespace, s.path.as_str()))
            .collect();
        assert_eq!(now, [(1, "arena/crates.ron"), (2, "levels/east.ron")]);
        let removing: Vec<&str> = added.removing.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(removing, ["levels/mine.ron", "levels/east.ron"]);
    }
}
