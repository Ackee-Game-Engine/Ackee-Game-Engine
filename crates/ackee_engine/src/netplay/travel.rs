//! Scene travel (ADR 0157): when a server changes its scene, its clients go with it, and a
//! client that joins from a menu goes to the scene the server is in.
//!
//! Level entities are never sent: both sides have them from their own load of the scene. So a
//! server that loads another scene begins again with every client. It lets go of all it knew of
//! their worlds, holds them ([`NetServer::hold`](ackee_net::NetServer::hold)) so that nothing of
//! the game is sent to them or taken from them, and tells each which scene it is in
//! (`wire::TRAVEL`: a count of its scenes, the path in the assets, the terrain's hash). A client
//! loads it as gameplay's `scene_change` does, the scene before it running and drawing its loading
//! screen meanwhile ([`crate::scene_change`]), and once it stands in it says so (`wire::READY`,
//! with the terrain it loaded). Then, and not before, the server sends it what any new client is
//! sent, and the new scene's gameplay hears `on_client_connected` with the id the client has had
//! all along.
//!
//! **Nobody waits for anybody.** The server runs on from the frame it loaded in. A client has
//! `[net] travel_timeout` to be ready before it is let go.
//!
//! **What may be loaded.** The path comes over the network, so a client takes only one that is a
//! `.ron` file inside its own assets, written plainly: no drive, no backslash, no `..`, nothing
//! absolute ([`plain_path`]). Anything else, a scene this build does not have, one that does not
//! load and one whose terrain differs end the session with a [`NetRefusal`] that says so.
//!
//! **Nothing leaks.** Entity ids begin again with each scene, so the same number may name
//! something else in the next. A client forgets every id, record and prediction with the old
//! scene, and refuses snapshots of ticks before the travel, which may still be on their way.
//!
//! A client says in its hello whether it follows ([`NetClient::follow`](ackee_net::NetClient::follow)).
//! One that does is told the scene first thing. One that does not has loaded the level already,
//! and is checked against its terrain in the handshake; once the server has moved it treats
//! every client as one that follows.

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use ackee_core::log;
use ackee_ecs::World;
use ackee_net::snapshot::SnapshotClient;
use ackee_net::{Channel, PeerId, wire};
use ackee_scene::{EngineRequests, SceneChange};

use super::{ClientSession, NetRefusal, ServerSession, judge, send};
use crate::game::GameAssets;

/// A server's word on where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Travel {
    /// How many scenes the server has been in.
    count: u32,
    /// Its tick when it arrived there: what it sent before is of another scene.
    tick: u64,
    terrain: u64,
    /// Relative to the asset directory; empty where the server's scene has no place there.
    path: String,
}

impl Travel {
    fn encode(&self) -> Vec<u8> {
        let mut out = vec![wire::TRAVEL];
        out.extend_from_slice(&self.count.to_le_bytes());
        out.extend_from_slice(&self.tick.to_le_bytes());
        out.extend_from_slice(&self.terrain.to_le_bytes());
        out.extend_from_slice(self.path.as_bytes());
        out
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let rest = bytes.strip_prefix(&[wire::TRAVEL])?;
        let (count, rest) = rest.split_first_chunk()?;
        let (tick, rest) = rest.split_first_chunk()?;
        let (terrain, path) = rest.split_first_chunk()?;
        Some(Self {
            count: u32::from_le_bytes(*count),
            tick: u64::from_le_bytes(*tick),
            terrain: u64::from_le_bytes(*terrain),
            path: std::str::from_utf8(path)
                .ok()
                .filter(|path| path.len() <= wire::MAX_SCENE_PATH_BYTES)?
                .to_owned(),
        })
    }
}

fn encode_ready(count: u32, terrain: u64) -> Vec<u8> {
    let mut out = vec![wire::READY];
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&terrain.to_le_bytes());
    out
}

fn decode_ready(bytes: &[u8]) -> Option<(u32, u64)> {
    let rest = bytes.strip_prefix(&[wire::READY])?;
    let (count, rest) = rest.split_first_chunk()?;
    let terrain = <[u8; 8]>::try_from(rest).ok()?;
    Some((u32::from_le_bytes(*count), u64::from_le_bytes(terrain)))
}

/// Whether a path off the network names a scene the way one is written in a scene file: names
/// between slashes, down from the asset directory, ending in `.ron`.
pub(crate) fn plain_path(path: &str) -> bool {
    path.len() <= wire::MAX_SCENE_PATH_BYTES
        && path.ends_with(".ron")
        && !path.contains(['\\', ':'])
        && !path.contains(char::is_control)
        && path
            .split('/')
            .all(|name| !name.is_empty() && name != "." && name != "..")
}

/// The scene this world is in, relative to its assets; empty for one that is not in them.
fn scene_here(world: &World) -> String {
    world
        .resource::<GameAssets>()
        .and_then(|assets| {
            let path = assets.scene.strip_prefix(&assets.root).ok()?;
            Some(path.to_str()?.replace('\\', "/"))
        })
        .filter(|path| plain_path(path))
        .unwrap_or_default()
}

// ----- The server ------------------------------------------------------------------------------

/// The server's side: which scene it is in and who is on the way there.
#[derive(Debug, Default)]
pub(super) struct ServerTravel {
    /// How many scenes it has been in.
    pub(super) count: u32,
    /// The tick it arrived in this one.
    since: u64,
    /// Clients told of it that are not ready, with how long they have had.
    waiting: BTreeMap<PeerId, Duration>,
    /// The clients this scene's gameplay has been told of.
    known: HashSet<PeerId>,
}

impl ServerTravel {
    /// Whether this scene's gameplay has not heard of `peer`; it has from now on.
    pub(super) fn introduce(&mut self, peer: PeerId) -> bool {
        self.known.insert(peer)
    }

    /// Whether this scene's gameplay had heard of `peer`; not any more.
    pub(super) fn forget(&mut self, peer: PeerId) -> bool {
        self.waiting.remove(&peer);
        self.known.remove(&peer)
    }

    /// A client came back under another id: gameplay that knew it knows it by the new one.
    pub(super) fn rename(&mut self, old: PeerId, new: PeerId) {
        self.waiting.remove(&old);
        if self.known.remove(&old) {
            self.known.insert(new);
        }
    }
}

/// Tells a client which scene the server is in, and holds it until it is there.
pub(super) fn tell(world: &World, session: &mut ServerSession, peer: PeerId) {
    let travel = Travel {
        count: session.travel.count,
        tick: session.travel.since,
        terrain: session.session.terrain_hash(),
        path: scene_here(world),
    };
    session.session.hold(peer);
    session.travel.waiting.insert(peer, Duration::ZERO);
    send(
        &mut session.session,
        peer,
        Channel::ReliableOrdered,
        &travel.encode(),
    );
}

/// Reads the clients on their way: those that are in the scene now, released, in id order. What
/// else they send belongs to the scene they left, and one that takes too long is let go.
pub(super) fn arrivals(session: &mut ServerSession, delta: Duration) -> Vec<PeerId> {
    let limit = session.session.config().travel_timeout;
    let mut ready = Vec::new();
    let waiting: Vec<PeerId> = session.travel.waiting.keys().copied().collect();
    for peer in waiting {
        if !session.session.is_joined(peer) {
            session.travel.waiting.remove(&peer);
            continue;
        }
        let mut arrived = false;
        while !arrived
            && !session.is_kicked(peer)
            && let Some(bytes) = session
                .session
                .transport_mut()
                .receive(peer, Channel::ReliableOrdered)
        {
            match judge(&bytes) {
                Err(offense) => {
                    session.strike(peer, offense);
                }
                Ok(wire::READY) => match decode_ready(&bytes) {
                    Some((count, terrain)) if count == session.travel.count => {
                        if terrain == session.session.terrain_hash() {
                            arrived = true;
                        } else {
                            log::warn!(%peer, "a client loaded the scene with other terrain");
                            session.session.disconnect(peer);
                        }
                    }
                    // Ready for a scene the server has left since.
                    Some(_) => {}
                    None => {
                        session.strike(peer, super::Offense::Malformed);
                    }
                },
                Ok(_) => {}
            }
        }
        if arrived {
            session.travel.waiting.remove(&peer);
            session.session.release(peer);
            ready.push(peer);
            continue;
        }
        // Input and acknowledgements of the scene it left.
        for channel in [
            Channel::Unreliable,
            Channel::UnreliableSequenced,
            Channel::ReliableUnordered,
        ] {
            while session
                .session
                .transport_mut()
                .receive(peer, channel)
                .is_some()
            {}
        }
        if let Some(waited) = session.travel.waiting.get_mut(&peer) {
            *waited += delta;
            if *waited > limit {
                log::warn!(%peer, seconds = limit.as_secs(), "a client did not load the scene in time; letting it go");
                session.travel.waiting.remove(&peer);
                session.session.disconnect(peer);
            }
        }
    }
    ready
}

// ----- The client ------------------------------------------------------------------------------

/// The client's side: the server's scene it is in, or on its way to.
#[derive(Debug, Default)]
pub(super) struct ClientTravel {
    /// The server's count for the scene this world holds, once it is the server's.
    here: Option<u32>,
    going: Option<Travel>,
    /// The world is in the level it started in, as the server's world was: if the server is
    /// there, it need not be loaded again.
    pub(super) fresh: bool,
    /// Gameplay started the session, and has the machine back when it ends (the `joining`
    /// module).
    pub(super) by_gameplay: bool,
}

impl ClientTravel {
    /// A client started in the level it loaded.
    pub(super) fn in_its_level() -> Self {
        Self {
            fresh: true,
            ..Self::default()
        }
    }

    /// Whether the server has taken it anywhere.
    pub(super) fn has_moved(&self) -> bool {
        self.here.is_some() || self.going.is_some()
    }
}

impl ClientSession {
    /// Whether the server's scene is still being loaded: nothing of the game arrives until it
    /// is in, and gameplay of the scene before draws the loading screen.
    pub fn travelling(&self) -> bool {
        self.travel.going.is_some()
    }

    /// Whether this client is in the server's scene, as far as it knows: in one it was taken to,
    /// or in the level it was started in.
    pub fn arrived(&self) -> bool {
        self.travel.going.is_none() && (self.travel.here.is_some() || !self.session.follows())
    }

    /// Gameplay asked for this session, out of a scene it has been playing in.
    pub(super) fn joined_by_gameplay(&mut self) {
        self.travel.by_gameplay = true;
        self.travel.fresh = false;
    }

    pub(super) fn started_by_gameplay(&self) -> bool {
        self.travel.by_gameplay
    }

    /// How many scenes the server had been in when this client arrived in the last one.
    pub(super) fn scene_count(&self) -> u32 {
        self.travel.here.unwrap_or(0)
    }
}

/// Ends the session because of what the server asked for, saying why where gameplay reads it.
fn turn_back(world: &mut World, session: &mut ClientSession, why: String) {
    log::warn!(%why, "cannot follow the server");
    world.insert_resource(NetRefusal(why));
    session.travel.going = None;
    session.reconnect = None;
    session.migration = None;
    session.session.disconnect();
}

/// On a client: the server says where it is.
pub(super) fn told(world: &mut World, session: &mut ClientSession, bytes: &[u8]) {
    let Some(travel) = Travel::decode(bytes) else {
        log::warn!("bad travel message");
        return;
    };
    let fresh = session.travel.here.is_none() && session.travel.fresh;
    if travel.path.is_empty() {
        // A level from outside the assets has no name to load it by. A client started in its own
        // copy of it stays there, if the ground is the same.
        if fresh {
            session.travel.going = Some(travel);
            return arrive(world, session);
        }
        return turn_back(
            world,
            session,
            "the server's level is not in its assets, so no client can load it".into(),
        );
    }
    let root = world
        .resource::<GameAssets>()
        .map(|assets| assets.root.clone())
        .unwrap_or_default();
    if !plain_path(&travel.path) || !ackee_vfs::is_file(root.join(&travel.path)) {
        let why = format!("this game has no scene `{}`", travel.path.escape_default());
        return turn_back(world, session, why);
    }
    // A change of its own the client had begun loses to the server's.
    if world.remove_resource::<SceneChange>().is_some() {
        log::info!("the client's own scene change gives way to the server's");
    }
    let stays = match session.travel.here {
        // Back after a lost connection, and the server has not moved.
        Some(here) => here == travel.count,
        None => fresh && scene_here(world) == travel.path,
    };
    let path = travel.path.clone();
    session.travel.going = Some(travel);
    if stays {
        arrive(world, session);
    } else {
        log::info!(%path, "following the server");
        if let Some(requests) = world.resource_mut::<EngineRequests>() {
            requests.load_scene = None;
            requests.reload = false;
        }
        crate::scene_change::change_scene(world, &path);
    }
}

/// On a client, each frame it travels: a change that has come to nothing ends the session
/// rather than leaving the client nowhere.
pub(super) fn check(world: &mut World, session: &mut ClientSession) {
    let Some(going) = &session.travel.going else {
        return;
    };
    let moving = world.resource::<SceneChange>().is_some()
        || world
            .resource::<EngineRequests>()
            .is_some_and(|r| r.change_scene.is_some() || r.load_scene.is_some());
    if !moving {
        let why = format!("the server's scene `{}` does not load", going.path);
        turn_back(world, session, why);
    }
}

/// On a client standing in the server's scene: forgets the one before, checks the ground and
/// tells the server.
fn arrive(world: &mut World, session: &mut ClientSession) {
    let Some(travel) = session.travel.going.take() else {
        return;
    };
    let terrain = crate::terrain_streaming::terrain_hash(world);
    if terrain != travel.terrain {
        let refusal = ackee_net::Refusal::Terrain {
            server: travel.terrain,
            client: terrain,
        };
        return turn_back(world, session, refusal.to_string());
    }
    super::resync_client_world(world, session);
    session.snapshots = SnapshotClient::after(travel.tick);
    session.terrain_hash = terrain;
    session.server_scenes = Default::default();
    session.origins = vec![ackee_net::snapshot::OriginStamp::START];
    session.restart_remote_clock();
    session.travel.here = Some(travel.count);
    session.travel.fresh = false;
    super::drive_all_remotely(world);
    super::set_weather_authority(world, false);
    let ready = encode_ready(travel.count, terrain);
    if let Err(error) =
        session
            .session
            .transport_mut()
            .send(PeerId::SERVER, Channel::ReliableOrdered, &ready)
    {
        log::warn!(%error, "could not tell the server this client is ready");
    }
}

// ----- Both ------------------------------------------------------------------------------------

/// A scene has been put in place of the world's: what it means for the session. Called by the
/// engine at the end of every load, once the new scene's entities are in the world; `loaded` is
/// false where they are not, because the scene did not spawn.
pub(crate) fn scene_replaced(world: &mut World, loaded: bool) {
    // The ids went with the entities, and begin again as they do in a world that has just
    // started, so that a server and a client number the scene's entities the same.
    if let Some(mut map) = world.remove_resource::<ackee_net::NetEntityMap>() {
        map.begin_again(world);
        world.insert_resource(map);
    }
    if let Some(mut session) = world.remove_resource::<ClientSession>() {
        if session.travel.going.is_some() {
            // Otherwise `check` ends it next frame: the change is over and it is not there.
            if loaded {
                ackee_net::assign_net_ids(world);
                arrive(world, &mut session);
            }
        }
        world.insert_resource(session);
    }
    let Some(mut session) = world.remove_resource::<ServerSession>() else {
        return;
    };
    ackee_net::assign_net_ids(world);
    let terrain = crate::terrain_streaming::terrain_hash(world);
    session.session.move_to(terrain);
    session.begin_level(world);
    super::set_weather_authority(world, true);
    session.travel.count += 1;
    session.travel.since = session.session.tick();
    session.travel.known.clear();
    let clients = session.session.joined();
    if !clients.is_empty() {
        log::info!(scene = %scene_here(world), clients = clients.len(), "taking the clients along");
    }
    for peer in clients {
        tell(world, &mut session, peer);
    }
    world.insert_resource(session);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn messages_round_trip_within_their_limits() {
        let travel = Travel {
            count: 3,
            tick: 1 << 40,
            terrain: u64::MAX - 1,
            path: format!("{}.ron", "a".repeat(wire::MAX_SCENE_PATH_BYTES - 4)),
        };
        let bytes = travel.encode();
        assert!(wire::acceptable_from_server(&bytes));
        assert_eq!(Travel::decode(&bytes), Some(travel));
        for end in 0..21 {
            assert_eq!(Travel::decode(&bytes[..end]), None);
        }
        let ready = encode_ready(7, 9);
        assert!(wire::acceptable_from_client(&ready));
        assert_eq!(decode_ready(&ready), Some((7, 9)));
        assert_eq!(decode_ready(&ready[..12]), None);
        assert_eq!(decode_ready(&[ready.as_slice(), &[0]].concat()), None);
    }

    #[test]
    fn only_plain_paths_down_the_assets_are_scenes() {
        for good in ["hangar.level.ron", "maps/fulda.level.ron", "a b/ü.ron"] {
            assert!(plain_path(good), "{good}");
        }
        for bad in [
            "",
            ".ron/",
            "../secrets.ron",
            "maps/../../x.ron",
            "/etc/x.ron",
            "C:/x.ron",
            "C:x.ron",
            "maps\\x.ron",
            "\\\\host\\share\\x.ron",
            "//host/x.ron",
            "maps//x.ron",
            "./x.ron",
            "x.ron\0",
            "x.exe",
            "https://example.com/x.ron",
        ] {
            assert!(!plain_path(bad), "{bad:?}");
        }
        assert!(!plain_path(&format!("{}.ron", "a".repeat(300))));
    }

    #[test]
    fn a_world_names_its_scene_by_its_assets() {
        let mut world = World::new();
        assert_eq!(scene_here(&world), "");
        let assets = |scene: &str| GameAssets {
            root: Path::new("game/assets").into(),
            scene: scene.into(),
            save_dir: "saves".into(),
        };
        world.insert_resource(assets("game/assets/maps/fulda.level.ron"));
        assert_eq!(scene_here(&world), "maps/fulda.level.ron");
        world.insert_resource(assets("elsewhere/fulda.level.ron"));
        assert_eq!(scene_here(&world), "");
    }
}
