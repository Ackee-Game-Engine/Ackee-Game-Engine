//! Networked play: the server and client sessions of a game, and the systems that send and
//! apply replicated state.
//!
//! [`start_server`] and [`start_client`] put a [`ServerSession`] or [`ClientSession`] in the
//! world (and set the [`NetRole`]). The game schedule then runs [`net_receive`] at the start
//! of every frame, [`net_tick`] at the end of every fixed step on a server, and [`net_send`]
//! at the end of the frame:
//! - a server admits clients, tells them about entities that were not in the level (spawn
//!   and despawn messages with the entity's prefab and replicated values), and every
//!   snapshot interval sends each client a delta snapshot of the entities relevant to it;
//! - a client applies spawns, despawns and snapshots to its own world through the
//!   [`ReplicationRegistry`], and acknowledges the newest snapshot tick;
//! - calls to RPC-flagged gameplay functions go where their flags say (see the `rpc`
//!   module): a server checks and runs what clients call, a client what the server calls;
//! - the server owns the weather and sends it whole at every transition, on every bolt and
//!   once a second (see the `weather` module), and a client advances the same simulation
//!   between messages;
//! - a server that changes its scene takes its clients along, and one that joins goes to the
//!   scene the server is in (see the `travel` module).
//!
//! A server holds clients to the protocol: a message of a kind clients do not send, over
//! its kind's size limit ([`wire::max_from_client`]), malformed, over the RPC rate limit, or
//! calling an RPC the client may not call earns [`Offense`] points, which drain at
//! [`STRIKE_DECAY`] a second; a client over [`ServerSession::strike_limit`] is disconnected.
//! A client drops messages from the server over their limits.
//!
//! **Who may join (Phase 69c).** A server reachable from a network ([`host_udp`], a store's
//! relay) takes only clients with a connect token, unless [`NetSecurity::Insecure`] says
//! otherwise (`--insecure`); see the `security` module. In-process sessions are open.
//!
//! Level entities need no spawn message: both sides derive their network ids from the
//! scene. A dynamic entity must come from a prefab ([`PrefabSource`]), so a client can
//! instantiate the same thing.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::time::Duration;

use ackee_core::FixedTime;
use ackee_core::Time;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, SystemAccess, World, WorldView};
use ackee_net::input::decode_input;
use ackee_net::interpolation::{Pose, PoseBuffer, RemoteClock, Sampling, Teleported};
use ackee_net::lag::PoseHistory;
use ackee_net::prediction::{
    MAX_RESIMULATE_TICKS, Ownership, PredictionHistory, PredictionStats, Smoothing, values_match,
};
use ackee_net::rpc::{RateLimiter, RpcSchema, RpcStats};
use ackee_net::session::ClientState;
use ackee_net::snapshot::{
    Despawn, FieldChange, ReplicatedEntity, SnapshotClient, Snapshotter, Spawn, decode_ack,
    encode_ack,
};
use ackee_net::snapshot::{EntityValues, OriginStamp, SnapshotUpdate};
use ackee_net::{
    Admission, Channel, Credential, NetClient, NetConfig, NetEntityMap, NetId, NetRole, NetServer,
    Owner, PeerId, Rejoin, Replicated, ReplicationRegistry, SessionEvent, Transport, wire,
};
use ackee_net::{
    ClientClock, InputAck, InputBuffer, InputCommand, InputSchema, InputSender, LocalView,
};
use ackee_net::{Dormant, NetGroups, ScaleSettings};
use ackee_net::{Predict, wire::OWNER};
use ackee_physics::{Physics, RigidBody};
use ackee_platform::{Input, InputMap};
use ackee_reflect::{FieldFlags, PropertyValue};
use ackee_scene::format::{BodyKind, EntityDesc, SceneFile};
use ackee_scene::hierarchy::world_transform;
use ackee_scene::hierarchy::{GlobalTransform, Parent};
use ackee_scene::{PrefabSource, Transform};
use ackee_script_host::{EntityInputSource, ScriptHost};

use crate::game::{GameAssets, attach_entity_tree, despawn_entity, finish_entity_refs};
use crate::rollback::SimulationSnapshot;

/// An entity spawned after the level loaded, and what a joining client needs to make it.
#[derive(Debug, Clone)]
struct DynamicEntity {
    entity: Entity,
    prefab: String,
    owner: Owner,
}

/// A body the server drives on this client: its kind before the client made it kinematic,
/// restored when the session ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteBody {
    pub kind: BodyKind,
}

impl ackee_ecs::Component for RemoteBody {}

/// Makes a replicated entity's dynamic body kinematic, so snapshots move it and the local
/// simulation does not fight them. (Prediction, a later milestone, exempts what the client
/// simulates itself.)
mod anti_cheat;
mod data_layers;
mod joining;
mod lag;
mod migration;
mod ragdoll;
mod replay;
mod rpc;
mod scenes;
pub(crate) mod security;
mod travel;
mod weather;

pub use data_layers::PendingDataLayers;
pub use joining::{NetState, apply_net_request, net_state};
pub use migration::{HostAgain, HostMigration, JoinSuccessor, OLD_HOST, Successor};
pub use security::{NetCredential, NetSecurity, issue_token, server_audience};
pub(crate) use travel::scene_replaced;

pub use anti_cheat::{NetAntiCheat, anti_cheat, use_anti_cheat_client, use_anti_cheat_server};
pub use lag::{LagStats, raycast_as_seen_by, view_tick_of};
pub use replay::{
    NetReplay, RecordSettings, ReplayRequest, ReplayState, apply_replay_request, recording,
    recording_to_save, replay_seek, replay_state, request_replay, request_stop_replay,
    start_recording, start_replay, stop_recording, stop_replay,
};

fn drive_remotely(world: &mut World, entity: Entity) {
    let Some(body) = world.get::<RigidBody>(entity) else {
        return;
    };
    if body.0.kind != BodyKind::Dynamic || world.has::<RemoteBody>(entity) {
        return;
    }
    let kind = body.0.kind;
    let _ = world.insert(entity, RemoteBody { kind });
    if let Some(body) = world.get_mut::<RigidBody>(entity) {
        body.0.kind = BodyKind::Kinematic;
    }
    if let Some(physics) = world.resource_mut::<Physics>() {
        physics.set_body_kind(entity, BodyKind::Kinematic);
    }
}

fn drive_all_remotely(world: &mut World) {
    let entities: Vec<Entity> = world
        .query_ref::<(Entity, &Replicated, &RigidBody)>()
        .map(|(entity, _, _)| entity)
        .collect();
    for entity in entities {
        drive_remotely(world, entity);
    }
}

/// Gives bodies the client drove remotely their own kind back.
fn restore_bodies(world: &mut World) {
    let entities: Vec<(Entity, BodyKind)> = world
        .query_ref::<(Entity, &RemoteBody)>()
        .map(|(entity, remote)| (entity, remote.kind))
        .collect();
    for (entity, kind) in entities {
        world.remove::<RemoteBody>(entity);
        if let Some(body) = world.get_mut::<RigidBody>(entity) {
            body.0.kind = kind;
        }
        if let Some(physics) = world.resource_mut::<Physics>() {
            physics.set_body_kind(entity, kind);
        }
    }
}

/// Counts of what a session sent or received, for stats overlays and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionStats {
    pub snapshots: u64,
    pub snapshot_bytes: u64,
    pub spawns: u64,
    pub despawns: u64,
    /// Snapshots a client could not apply (stale, unknown baseline, malformed).
    pub rejected: u64,
    /// Input messages received (server) or sent (client).
    pub inputs: u64,
    /// Input acknowledgements received (client).
    pub input_acks: u64,
    /// Ragdoll commands sent to clients (server) or repeated (client).
    pub ragdoll_commands: u64,
    /// Weather messages sent (server, counted once per client) or applied (client).
    pub weather_messages: u64,
    /// Added-scene lists sent (server, counted once per client) or applied (client).
    pub scene_messages: u64,
    /// Messages from clients a server judged misbehavior (see [`Offense`]), and messages from
    /// the server a client dropped for their kind or size.
    pub offenses: u64,
    /// Clients a server disconnected for misbehaving.
    pub kicked: u64,
    /// Times the world origin moved in networked play (Phase 55c): the server's rebases, or
    /// the ones a client followed.
    pub rebases: u64,
}

/// Something a client did that a correct client never does, and what it costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offense {
    /// A message longer than its kind's limit.
    Oversized,
    /// A message of a kind clients do not send, or on a channel they do not use.
    Unexpected,
    /// A message that does not decode.
    Malformed,
    /// An RPC over the client's rate limit.
    RateLimited,
    /// An RPC the client may not call: not a server RPC, or on an entity it does not own.
    /// Correct clients do this rarely (an entity despawned as they called on it).
    Refused,
}

impl Offense {
    /// The strike points it earns.
    pub fn points(self) -> f32 {
        match self {
            Offense::Oversized => 20.0,
            Offense::Unexpected | Offense::Malformed => 10.0,
            Offense::Refused => 1.0,
            Offense::RateLimited => 0.25,
        }
    }
}

/// Strike points a client may hold before the server disconnects it: a few bad messages, or
/// a sustained RPC flood.
pub const STRIKE_LIMIT: f32 = 50.0;
/// Metres a replicated entity may move in one simulated tick before the server treats the
/// move as a teleport: 240 m/s at 60 Hz, faster than anything gameplay moves smoothly.
pub const TELEPORT_DISTANCE: f32 = 4.0;

/// Strike points that drain from every client each second.
pub const STRIKE_DECAY: f32 = 10.0;

/// The server side of networked play: a world resource while a server runs.
#[derive(Debug)]
pub struct ServerSession {
    pub session: NetServer,
    snapshots: Snapshotter,
    /// Entities the level came with: clients have them from their own scene load.
    level: HashSet<NetId>,
    /// Entities spawned since, by id.
    dynamic: HashMap<NetId, DynamicEntity>,
    last_snapshot_tick: Option<u64>,
    /// Replicated entities without a prefab, warned about once.
    unspawnable: HashSet<NetId>,
    /// Each client's commands by tick.
    inputs: HashMap<PeerId, InputBuffer>,
    schema: InputSchema,
    /// The owner each client was last told about, per entity.
    owners: HashMap<NetId, Owner>,
    /// The RPCs both sides agreed on in the handshake.
    rpcs: RpcSchema,
    /// Each client's RPC allowance.
    rpc_limiters: HashMap<PeerId, RateLimiter>,
    /// The allowance a client starts with; change it before clients join.
    pub rpc_limit: RateLimiter,
    pub rpc_stats: RpcStats,
    /// Where hittable entities were over the last quarter second.
    hitboxes: PoseHistory,
    pub lag_stats: LagStats,
    pub stats: SessionStats,
    /// Each client's strike points.
    strikes: HashMap<PeerId, f32>,
    /// Clients disconnected for misbehaving, until the transport confirms.
    kicked: HashSet<PeerId>,
    /// The strike points a client may hold ([`STRIKE_LIMIT`] by default).
    pub strike_limit: f32,
    /// Where each replicated entity was after the last tick, to notice teleports.
    positions: HashMap<Entity, Vec3>,
    /// Metres a replicated entity may move in one tick before clients are told it teleported
    /// ([`TELEPORT_DISTANCE`] by default).
    pub teleport_distance: f32,
    /// The first snapshot tick that carried each entity's teleport mark.
    teleport_marks: HashMap<Entity, u64>,
    /// What the clients have yet to be told about the weather (see the `weather` module).
    weather: weather::WeatherSync,
    /// The added scenes the clients were last told of (see the `scenes` module).
    scenes: scenes::ScenesSync,
    /// The data layers the clients were last told of (Phase 77d, the `data_layers` module).
    data_layers: data_layers::DataLayersSync,
    /// The seats last sent to clients for host migration (Phase 61b).
    migration_sent: Vec<migration::PlannedSeat>,
    /// After a migration: the stand-in peers holding the other clients' seats, with the id
    /// each client had under the old host, which is what gameplay hears it rejoin from.
    adopted: HashMap<PeerId, PeerId>,
    /// How this host carries on as a client if it is ever one again; kept from a migration.
    pub migration: Option<HostMigration>,
    /// The first tick simulated at the world origin as it is now (Phase 55c), which a far
    /// session's snapshots carry.
    origin_since: u64,
    /// The recorder, while the session is recorded (Phase 88d).
    recorder: Option<replay::NetRecorder>,
    /// Dormant entities' values as they froze, with the epoch they froze at (Phase 88c).
    dormant: HashMap<NetId, (u32, EntityValues)>,
    /// The scene the server is in and the clients on their way to it (see the `travel` module).
    travel: travel::ServerTravel,
}

impl ServerSession {
    /// Records a reliable message every client is sent, while recording (Phase 88d).
    fn record_reliable(&mut self, channel: Channel, bytes: &[u8]) {
        let tick = self.session.tick();
        if let Some(recorder) = self.recorder.as_mut() {
            recorder.reliable(tick, channel, bytes);
        }
    }

    /// The replication groups `peer` sees (Phase 88c): an entity with [`NetGroups`] goes only
    /// to clients that see one of its groups, and to its owner.
    pub fn set_client_groups(&mut self, peer: PeerId, groups: u64) {
        self.snapshots.set_groups(peer, groups);
    }

    /// The groups `peer` sees.
    pub fn client_groups(&self, peer: PeerId) -> u64 {
        self.snapshots.groups(peer)
    }

    /// Lets every entity through to `peer` (Phase 88d): a spectator.
    pub fn set_spectator(&mut self, peer: PeerId, on: bool) {
        self.snapshots.set_sees_everything(peer, on);
    }

    /// A connection filter over relevancy and groups (Phase 88c); `None` removes it.
    pub fn set_connection_filter(&mut self, filter: Option<ackee_net::ConnectionFilter>) {
        self.snapshots.set_filter(filter);
    }

    /// `peer`'s snapshot budget in bytes (it adapts when `net.adaptive_budget` is on).
    pub fn snapshot_budget(&self, peer: PeerId) -> usize {
        self.snapshots.budget(peer)
    }

    /// Records that `peer` misbehaved, and disconnects it once its points pass the limit.
    /// Returns whether the client is (now) disconnected.
    pub fn strike(&mut self, peer: PeerId, offense: Offense) -> bool {
        if self.kicked.contains(&peer) {
            return true;
        }
        self.stats.offenses += 1;
        let points = self.strikes.entry(peer).or_insert(0.0);
        *points += offense.points();
        if *points <= self.strike_limit {
            return false;
        }
        ackee_core::log::warn!(%peer, ?offense, "disconnecting a misbehaving client");
        self.session.disconnect(peer);
        self.kicked.insert(peer);
        self.stats.kicked += 1;
        true
    }

    /// The strike points `peer` holds.
    pub fn strikes(&self, peer: PeerId) -> f32 {
        self.strikes.get(&peer).copied().unwrap_or(0.0)
    }

    /// Whether `peer` was disconnected for misbehaving (until it is gone).
    pub fn is_kicked(&self, peer: PeerId) -> bool {
        self.kicked.contains(&peer)
    }

    /// Whether `id` is a level entity: present when the server started, or authored in a scene
    /// added since, whose ids are derived as the level's are (Phase 43e). Clients have these from
    /// their own load; they are never sent as spawns.
    pub fn is_level_entity(&self, id: NetId) -> bool {
        self.level.contains(&id) || !id.is_allocated()
    }

    /// The ids of entities spawned after the level loaded.
    pub fn dynamic_entities(&self) -> Vec<NetId> {
        let mut ids: Vec<NetId> = self.dynamic.keys().copied().collect();
        ids.sort();
        ids
    }

    /// The newest snapshot tick `peer` acknowledged.
    pub fn acked(&self, peer: PeerId) -> Option<u64> {
        self.snapshots.acked(peer)
    }

    /// The networked actions and axes, as both sides derived them from the input map.
    pub fn input_schema(&self) -> &InputSchema {
        &self.schema
    }

    /// The command of `peer` in force for the tick being simulated.
    pub fn command_of(&self, peer: PeerId) -> Option<&InputCommand> {
        self.inputs.get(&peer)?.current()
    }

    /// Where `peer` looks, from its current command.
    pub fn view_of(&self, peer: PeerId) -> Option<LocalView> {
        let command = self.command_of(peer)?;
        Some(LocalView {
            yaw: command.yaw,
            pitch: command.pitch,
        })
    }

    /// Ticks simulated with `peer`'s own command, and with a repeated one.
    pub fn input_stats(&self, peer: PeerId) -> Option<(u64, u64)> {
        let buffer = self.inputs.get(&peer)?;
        Some((buffer.hits, buffer.misses))
    }
}

/// Why the server refused this client the last time it tried (Phase 69c): a world resource from
/// the refusal until the next connection starts, what ABI 1.51's `net_refusal` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetRefusal(pub String);

/// The client side of networked play: a world resource while connected.
#[derive(Debug)]
pub struct ClientSession {
    pub session: NetClient,
    snapshots: SnapshotClient,
    /// The server tick of the newest snapshot applied.
    pub server_tick: Option<u64>,
    /// Entities the server spawned here through spawn messages.
    dynamic: HashSet<NetId>,
    sender: InputSender,
    clock: Option<ClientClock>,
    schema: InputSchema,
    /// The fixed step from the settings (the clock runs steps up to 5% faster or slower,
    /// each still this long).
    base_step: Duration,
    /// The replicated values of the predicted entities after each tick.
    prediction: PredictionHistory,
    /// The command being replayed while re-simulating, in place of live input.
    replaying: Option<InputCommand>,
    /// Corrections still fading on screen, with whether the render transform is ours.
    smoothing: HashMap<Entity, (Smoothing, bool)>,
    /// Keep whole physics snapshots per tick and restore them before re-simulating, so
    /// predicted rigid bodies interact with the rest of the world exactly as the server's
    /// do. Costly, and only bit-exact across machines with deterministic physics.
    pub predict_world: bool,
    physics_history: PhysicsHistory,
    pub prediction_stats: PredictionStats,
    /// Recent poses of the remote entities shown interpolated, by id.
    interpolation: HashMap<NetId, PoseBuffer>,
    /// The client's estimate of the server's clock, once joined.
    remote_clock: Option<RemoteClock>,
    pub interpolation_stats: InterpolationStats,
    /// The RPCs both sides agreed on in the handshake.
    rpcs: RpcSchema,
    pub rpc_stats: RpcStats,
    pub stats: SessionStats,
    /// What the handshake says hello with, kept to say it again when rejoining.
    schema_hash: u64,
    terrain_hash: u64,
    /// How to connect again when the server is lost (Phase 61a); `None`, the session ends.
    pub reconnect: Option<Reconnect>,
    /// How to carry on when a listen server's host leaves (Phase 61b).
    pub migration: Option<HostMigration>,
    /// The listen server's clients, their token hashes and addresses, as it last said.
    migration_plan: Vec<migration::PlannedSeat>,
    /// Every seat a plan has named, by token hash: the id it had last, to follow players who
    /// come back under another id.
    seat_ids: HashMap<u64, u64>,
    /// The added scenes the server last listed (Phase 43e).
    server_scenes: scenes::ServerScenes,
    /// The server's world origin this client is following (Phase 55c), and the last few it
    /// followed, newest last, to place a spawn made before the latest rebase.
    origins: Vec<OriginStamp>,
    /// What this client says hello with, kept to say it again when reconnecting (Phase 69c).
    credential: Credential,
    /// The server's scene this client is in or on its way to (see the `travel` module).
    travel: travel::ClientTravel,
}

/// Makes a new connection to the same server, for a client to rejoin with.
pub type ConnectAgain = Box<dyn FnMut() -> Result<Box<dyn Transport>, String> + Send + Sync>;

/// How a client finds its way back to a server it lost (Phase 61a): a new connection every
/// `every`, with the ticket the server gave it, until it is back or `give_up` has passed.
pub struct Reconnect {
    connect: ConnectAgain,
    /// Between attempts.
    pub every: Duration,
    /// How long to keep trying: the server's rejoin grace, by default.
    pub give_up: Duration,
    /// Lost this long, while trying.
    lost_for: Option<Duration>,
    since_attempt: Duration,
    /// The connection being tried is a rejoin: the world is resynced when it joins.
    rejoining: bool,
    /// Rejoins that took, for diagnostics.
    pub rejoins: u32,
    /// The seat to ask for back.
    ticket: Option<Rejoin>,
}

impl std::fmt::Debug for Reconnect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reconnect")
            .field("every", &self.every)
            .field("give_up", &self.give_up)
            .field("lost_for", &self.lost_for)
            .field("rejoins", &self.rejoins)
            .finish_non_exhaustive()
    }
}

impl Reconnect {
    pub fn new(connect: ConnectAgain) -> Self {
        Self {
            connect,
            every: Duration::from_secs(1),
            give_up: NetConfig::default().rejoin_grace,
            lost_for: None,
            since_attempt: Duration::ZERO,
            rejoining: false,
            rejoins: 0,
            ticket: None,
        }
    }

    /// Whether the client lost the server and is trying to get back.
    pub fn trying(&self) -> bool {
        self.lost_for.is_some()
    }
}

/// What happened to clients' connections this frame, for gameplay to read (Phase 61a).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectionEvents {
    /// Clients whose connection dropped, kept for the rejoin grace (on a server).
    pub away: Vec<u32>,
    /// Clients that came back, as (old id, new id): on a server any, on a client itself.
    pub rejoined: Vec<(u32, u32)>,
    /// On a client: the server was lost and it is trying to get back.
    pub lost: bool,
    /// On a client: the server was lost this frame.
    pub lost_now: bool,
    /// The listen server's host left and this machine took over as the host (Phase 61b).
    pub became_host: bool,
    /// On a client: the host left and another client is taking over; this one is
    /// reconnecting to it (Phase 61b).
    pub host_left: bool,
}

impl ClientSession {
    /// The replicated values the client holds for `id` from the newest snapshot applied
    /// (the server's state at [`server_tick`](Self::server_tick)).
    pub fn replicated_values(&self, id: NetId) -> Option<&EntityValues> {
        self.snapshots.values(id)
    }

    /// The tick of the newest snapshot applied (Phase 88d).
    pub fn snapshot_tick(&self) -> Option<u64> {
        self.snapshots.latest()
    }

    /// Where the client's clock is: the tick of the command it builds next, less one.
    pub fn client_tick(&self) -> Option<u64> {
        self.clock.as_ref().map(|c| c.tick)
    }
}

/// Counts of how remote entities were placed, for stats overlays and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InterpolationStats {
    /// Frames an entity was placed between two known poses.
    pub interpolated: u64,
    /// Frames an entity was carried on past its newest pose.
    pub extrapolated: u64,
    /// Frames an entity was held at its newest (or oldest) pose.
    pub held: u64,
    /// Poses that arrived flagged as teleports.
    pub teleports: u64,
}

/// Simulation snapshots by tick, for `predict_world`: the physics, and the destruction and
/// soft bodies beside it (Phase 62).
#[derive(Default)]
struct PhysicsHistory(Vec<(u64, SimulationSnapshot)>);

impl std::fmt::Debug for PhysicsHistory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|(t, _)| t))
            .finish()
    }
}

impl PhysicsHistory {
    fn record(&mut self, tick: u64, snapshot: SimulationSnapshot) {
        self.0.retain(|(t, _)| *t != tick);
        self.0.push((tick, snapshot));
        while self.0.len() > ackee_net::prediction::HISTORY_TICKS {
            self.0.remove(0);
        }
    }

    fn at(&self, tick: u64) -> Option<&SimulationSnapshot> {
        self.0.iter().find(|(t, _)| *t == tick).map(|(_, s)| s)
    }
}

impl ClientSession {
    /// The ids of entities the server spawned here.
    pub fn dynamic_entities(&self) -> Vec<NetId> {
        let mut ids: Vec<NetId> = self.dynamic.iter().copied().collect();
        ids.sort();
        ids
    }

    /// The client's tick clock, once joined.
    pub fn clock(&self) -> Option<&ClientClock> {
        self.clock.as_ref()
    }

    /// The commands built so far, oldest first.
    pub fn commands(&self) -> impl Iterator<Item = &InputCommand> + '_ {
        self.sender.commands()
    }

    pub fn input_schema(&self) -> &InputSchema {
        &self.schema
    }
}

/// The networked actions and axes of the world's input map.
fn input_schema(world: &World) -> InputSchema {
    match world.resource::<InputMap>() {
        Some(map) => InputSchema::new(&map.networked.actions, &map.networked.axes),
        None => InputSchema::default(),
    }
}

fn set_input_source(world: &mut World, on: bool) {
    if let Some(host) = world.resource_mut::<ScriptHost>() {
        host.set_input_source(on.then(|| Box::new(NetInputSource) as Box<dyn EntityInputSource>));
    }
}

/// Answers the script input API per entity: on a server, from the commands of the client
/// that owns the entity; on a client, nothing for entities it does not own. `None` leaves
/// it to the local input map.
#[derive(Debug)]
struct NetInputSource;

impl NetInputSource {
    /// `None`: local input. `Some(None)`: no input at all. `Some(Some(..))`: a command.
    fn command(world: &World, entity: Entity) -> Option<Option<(&InputCommand, &InputSchema)>> {
        let owner = world.get::<Replicated>(entity)?.owner;
        if let Some(server) = world.resource::<ServerSession>() {
            return match owner {
                Owner::Server => None,
                Owner::Client(peer) => Some(server.command_of(peer).map(|c| (c, &server.schema))),
            };
        }
        if let Some(client) = world.resource::<ClientSession>() {
            let mine = client
                .session
                .client_id()
                .is_some_and(|id| owner == Owner::Client(id));
            // The client's own entity simulates the command it sends (at wire precision),
            // live or replayed, so prediction agrees with the server.
            let live = client.sender.latest().filter(|c| {
                client
                    .clock
                    .as_ref()
                    .is_some_and(|clock| clock.tick == c.tick)
            });
            return match (mine, client.replaying.as_ref().or(live)) {
                (true, Some(command)) => Some(Some((command, &client.schema))),
                (true, None) => None,
                (false, _) => Some(None),
            };
        }
        None
    }
}

impl EntityInputSource for NetInputSource {
    fn action_down(&self, world: &World, entity: Entity, action: &str) -> Option<bool> {
        Self::command(world, entity).map(|command| {
            command.is_some_and(|(c, schema)| {
                schema
                    .action_index(action)
                    .is_some_and(|i| c.action_down(i))
            })
        })
    }

    fn action_pressed(&self, world: &World, entity: Entity, action: &str) -> Option<bool> {
        Self::command(world, entity).map(|command| {
            command.is_some_and(|(c, schema)| {
                schema
                    .action_index(action)
                    .is_some_and(|i| c.action_pressed(i))
            })
        })
    }

    fn axis(&self, world: &World, entity: Entity, axis: &str) -> Option<f32> {
        Self::command(world, entity).map(|command| {
            command.map_or(0.0, |(c, schema)| {
                schema.axis_index(axis).map_or(0.0, |i| c.axis(i))
            })
        })
    }
}

/// Starts serving the current world over `transport` as `role` (a server role). The
/// level's entities must already be loaded: everything with a network id now counts as
/// part of the level, and the terrain it holds is the terrain clients must bring
/// ([`terrain_hash`](crate::terrain_streaming::terrain_hash)).
///
/// The server is open: in-process transports (the loopback, play in the editor) need no tokens.
/// A server opened to a network goes through [`start_server_with`] with its admission.
pub fn start_server(
    world: &mut World,
    transport: impl Transport + 'static,
    role: NetRole,
) -> Result<(), String> {
    start_server_with(world, transport, role, Admission::Open)
}

/// As [`start_server`], letting in only whom `admission` says (Phase 69c).
pub fn start_server_with(
    world: &mut World,
    transport: impl Transport + 'static,
    role: NetRole,
    admission: Admission,
) -> Result<(), String> {
    if !role.is_server() {
        return Err(format!("{role} is not a server role"));
    }
    if world.resource::<ServerSession>().is_some() || world.resource::<ClientSession>().is_some() {
        return Err("a session is already running".into());
    }
    let config = world.resource::<NetConfig>().cloned().unwrap_or_default();
    let tick_secs = config.tick_step().as_secs_f64();
    let schema_hash = world
        .resource::<ReplicationRegistry>()
        .ok_or("no replication registry (start the game plugin first)")?
        .schema_hash();
    // The level's entities may not have ids yet (the game assigns them in its first frame).
    ackee_net::assign_net_ids(world);
    let level = level_ids(world);
    let schema = input_schema(world);
    let rpcs = rpc::rpc_schema(world);
    let terrain_hash = crate::terrain_streaming::terrain_hash(world);
    world.insert_resource(ServerSession {
        session: NetServer::new(transport, config, schema_hash ^ schema.hash() ^ rpcs.hash())
            .with_terrain_hash(terrain_hash)
            .with_admission(admission),
        snapshots: Snapshotter::new(),
        level,
        dynamic: HashMap::new(),
        last_snapshot_tick: None,
        unspawnable: HashSet::new(),
        inputs: HashMap::new(),
        schema,
        owners: HashMap::new(),
        rpcs,
        rpc_limiters: HashMap::new(),
        rpc_limit: RateLimiter::default(),
        rpc_stats: RpcStats::default(),
        hitboxes: PoseHistory::new(tick_secs),
        lag_stats: LagStats::default(),
        stats: SessionStats::default(),
        strikes: HashMap::new(),
        kicked: HashSet::new(),
        strike_limit: STRIKE_LIMIT,
        positions: HashMap::new(),
        teleport_distance: TELEPORT_DISTANCE,
        teleport_marks: HashMap::new(),
        weather: weather::WeatherSync::default(),
        scenes: scenes::ScenesSync::default(),
        data_layers: data_layers::DataLayersSync::default(),
        migration_sent: Vec::new(),
        adopted: HashMap::new(),
        migration: None,
        origin_since: 0,
        recorder: None,
        dormant: HashMap::new(),
        travel: travel::ServerTravel::default(),
    });
    world.insert_resource(role);
    release_time(world);
    // A server decides what the weather does, which is what it was already doing standalone.
    set_weather_authority(world, true);
    set_input_source(world, true);
    rpc::set_function_router(world, true);
    Ok(())
}

/// Everything with a network id now: what a scene's clients have from their own load of it.
fn level_ids(world: &World) -> HashSet<NetId> {
    world
        .resource::<NetEntityMap>()
        .map(|map| map.iter().map(|(id, _)| id).collect())
        .unwrap_or_default()
}

impl ServerSession {
    /// Another scene is in the world: what the session knew of the one before goes, and the
    /// clients are in none of it until each is let in again.
    fn begin_level(&mut self, world: &World) {
        for peer in self.session.joined() {
            self.snapshots.remove_client(peer);
        }
        self.level = level_ids(world);
        self.dynamic.clear();
        self.last_snapshot_tick = None;
        self.unspawnable.clear();
        self.inputs.clear();
        self.owners.clear();
        self.hitboxes = PoseHistory::new(self.session.config().tick_step().as_secs_f64());
        self.positions.clear();
        self.teleport_marks.clear();
        self.weather = Default::default();
        self.scenes = Default::default();
        self.data_layers = Default::default();
        self.origin_since = self.session.tick() + 1;
        self.dormant.clear();
        // A recording is of one level: it ends here, kept for whoever asks for it.
        if let Some(recorder) = self.recorder.as_mut() {
            recorder.end();
            self.snapshots
                .remove_client(ackee_net::replay::REPLAY_CLIENT);
        }
    }
}

/// Connects the current world to a server over `transport`. The level must be loaded (the
/// same one the server runs), so level entities line up by id and the terrain the handshake
/// sends is the one this machine will walk on.
pub fn start_client(world: &mut World, transport: impl Transport + 'static) -> Result<(), String> {
    if world.resource::<ServerSession>().is_some() || world.resource::<ClientSession>().is_some() {
        return Err("a session is already running".into());
    }
    let schema_hash = world
        .resource::<ReplicationRegistry>()
        .ok_or("no replication registry (start the game plugin first)")?
        .schema_hash();
    ackee_net::assign_net_ids(world);
    drive_all_remotely(world);
    let schema = input_schema(world);
    let base_step = world
        .resource::<NetConfig>()
        .map_or(Duration::from_secs_f64(1.0 / 60.0), NetConfig::tick_step);
    let rpcs = rpc::rpc_schema(world);
    let terrain_hash = crate::terrain_streaming::terrain_hash(world);
    let hello_hash = schema_hash ^ schema.hash() ^ rpcs.hash();
    let credential = world
        .resource::<NetCredential>()
        .map(|credential| credential.0.clone())
        .unwrap_or_default();
    // A new connection forgets why the last one was refused.
    world.remove_resource::<NetRefusal>();
    // The tick effects predicted here are made at, which `net_input` moves on (Phase 54b).
    world.insert_resource(crate::gameplay::PredictionTick(0));
    world.insert_resource(ClientSession {
        session: client_connection(
            Box::new(transport),
            hello_hash,
            terrain_hash,
            credential.clone(),
        ),
        snapshots: SnapshotClient::new(),
        server_tick: None,
        dynamic: HashSet::new(),
        sender: InputSender::new(),
        clock: None,
        schema,
        base_step,
        prediction: PredictionHistory::new(),
        replaying: None,
        smoothing: HashMap::new(),
        predict_world: false,
        physics_history: PhysicsHistory::default(),
        prediction_stats: PredictionStats::default(),
        interpolation: HashMap::new(),
        remote_clock: None,
        interpolation_stats: InterpolationStats::default(),
        rpcs,
        rpc_stats: RpcStats::default(),
        stats: SessionStats::default(),
        schema_hash: hello_hash,
        terrain_hash,
        reconnect: None,
        migration: None,
        migration_plan: Vec::new(),
        seat_ids: HashMap::new(),
        server_scenes: Default::default(),
        origins: vec![OriginStamp::START],
        credential,
        travel: travel::ClientTravel::in_its_level(),
    });
    world.insert_resource(NetRole::Client);
    release_time(world);
    set_input_source(world, true);
    rpc::set_function_router(world, true);
    // The server owns the weather from here: this machine goes on advancing the same
    // simulation between messages, but it stops drawing bolts of its own.
    set_weather_authority(world, false);
    Ok(())
}

/// A client's side of one connection to a server: the first it makes ([`start_client`]) and
/// every one after it, to rejoin its seat or to follow a host's successor (`try_reconnect`).
/// Each reads through [`Unpacking`](ackee_net::compress::Unpacking), because any server may
/// pack its spawns and snapshots (Phase 88c). A connection without it drops every packed
/// snapshot unread and acknowledges none, so the server goes on sending whole ones, packed
/// again, and the client never hears of the world after the spawns it arrived to.
fn client_connection(
    transport: Box<dyn Transport>,
    hello_hash: u64,
    terrain_hash: u64,
    credential: Credential,
) -> NetClient {
    let transport = Box::new(ackee_net::compress::Unpacking::new(transport));
    NetClient::new_boxed(transport, hello_hash)
        .with_terrain_hash(terrain_hash)
        .with_credential(credential)
}

/// Connects as [`start_client`] does, and when the server is lost, connects again with
/// `connect` to rejoin the seat it held (Phase 61a), for up to the `[net]` rejoin grace.
pub fn start_client_rejoining(
    world: &mut World,
    transport: impl Transport + 'static,
    connect: ConnectAgain,
) -> Result<(), String> {
    start_client(world, transport)?;
    let grace = world
        .resource::<NetConfig>()
        .map_or(NetConfig::default().rejoin_grace, |c| c.rejoin_grace);
    let session = world
        .resource_mut::<ClientSession>()
        .expect("started above");
    let mut reconnect = Reconnect::new(connect);
    reconnect.give_up = grace;
    session.reconnect = Some(reconnect);
    Ok(())
}

/// Connects as [`start_client_rejoining`] does, to a listen server: when its host leaves, the
/// client with the lowest id takes over from the world it holds and the others reconnect to
/// it, as `migration` says how (Phase 61b).
pub fn start_client_migrating(
    world: &mut World,
    transport: impl Transport + 'static,
    connect: ConnectAgain,
    migration: HostMigration,
) -> Result<(), String> {
    start_client_rejoining(world, transport, connect)?;
    world
        .resource_mut::<ClientSession>()
        .expect("started above")
        .migration = Some(migration);
    Ok(())
}

/// A session runs on the real clock: a pause or a time scale set before it started is let go
/// (Phase 32a), because every peer must step the same ticks in the same time, and while it runs
/// both are refused ([`set_time_paused`], [`set_time_scale`]).
fn release_time(world: &mut World) {
    if let Some(time) = world.resource_mut::<Time>() {
        time.reset_scale_and_pause();
    }
}

pub use ackee_net::role::{set_time_paused, set_time_scale};

/// Says whether this machine decides what the weather does, where it has any.
fn set_weather_authority(world: &mut World, authority: bool) {
    if let Some(weather) = world.resource_mut::<crate::weather::Weather>() {
        weather.set_authority(authority);
    }
}

/// The conditions `net.lag_ms`, `net.jitter_ms` and `net.loss` ask for on packets received
/// (Phase 85b): perfect, as before, unless a development build sets them.
pub fn simulated_conditions() -> ackee_net::NetworkConditions {
    let ms = |name| std::time::Duration::from_secs_f64(ackee_core::cvar::float(name) / 1000.0);
    ackee_net::NetworkConditions {
        latency: ms("net.lag_ms"),
        jitter: ms("net.jitter_ms"),
        loss: ackee_core::cvar::float("net.loss") as f32,
        ..ackee_net::NetworkConditions::PERFECT
    }
}

/// Serves the current world over UDP at `bind` (port 0 picks a free one) as `role`, with the
/// `[net]` settings' client limit. The handshake admits only builds of the same game, and only
/// clients with a connect token unless the world's [`NetSecurity`] is
/// [`Insecure`](NetSecurity::Insecure) (Phase 69c), which the log says. Returns the address it
/// is bound to.
pub fn host_udp(world: &mut World, bind: SocketAddr, role: NetRole) -> Result<SocketAddr, String> {
    use ackee_net::transport::udp::{PROTOCOL_ID, UdpServer, UdpServerConfig, unix_now};
    let config = world.resource::<NetConfig>().cloned().unwrap_or_default();
    let server = UdpServer::bind(UdpServerConfig {
        max_clients: config.max_clients as usize,
        now: unix_now(),
        conditions: simulated_conditions(),
        ..UdpServerConfig::new(bind, PROTOCOL_ID)
    })
    .map_err(|e| format!("cannot listen on {bind}: {e}"))?;
    let address = server
        .public_addr()
        .ok_or_else(|| format!("the server bound to {bind} has no address"))?;
    let admission = security::network_admission(world, &format!("UDP {address}"));
    start_server_with(world, server, role, admission)?;
    Ok(address)
}

/// Connects the current world to a server started with [`host_udp`], under a random client
/// id, which it returns. It says hello with the world's [`NetCredential`] (`--token`), or the
/// store's auth ticket where the platform services have one (Phase 69c).
pub fn join_udp(world: &mut World, server: SocketAddr) -> Result<u64, String> {
    use ackee_net::transport::udp::{PROTOCOL_ID, UdpClient, random_client_id, unix_now};
    let credential = security::network_credential(world);
    world.insert_resource(NetCredential(credential));
    let id = random_client_id();
    let conditions = simulated_conditions();
    let client = UdpClient::connect_insecure_conditioned(
        server,
        PROTOCOL_ID,
        id,
        unix_now(),
        conditions,
        id,
    )
    .map_err(|e| format!("cannot connect to {server}: {e}"))?;
    // Lost, it dials the same server again under a new id, and asks for its seat back.
    let connect: ConnectAgain = Box::new(move || {
        let id = random_client_id();
        UdpClient::connect_insecure_conditioned(server, PROTOCOL_ID, id, unix_now(), conditions, id)
            .map(|client| Box::new(client) as Box<dyn Transport>)
            .map_err(|e| format!("cannot connect to {server}: {e}"))
    });
    start_client_rejoining(world, client, connect)?;
    // The server may have moved on from the level this machine was started in.
    if let Some(session) = world.resource_mut::<ClientSession>() {
        session.session.follow();
    }
    Ok(id)
}

/// Ends whichever session runs and goes back to standalone play. Entities the server
/// spawned on a client stay as they are.
pub fn stop(world: &mut World) {
    if let Some(mut session) = world.remove_resource::<ServerSession>() {
        for peer in session.session.joined() {
            session.session.disconnect(peer);
        }
        // UDP tells its clients as it next updates, and there is no next time.
        session.session.transport_mut().update(Duration::ZERO);
        session.session.flush();
    }
    if let Some(mut session) = world.remove_resource::<ClientSession>() {
        session.session.disconnect();
        session.session.flush();
        restore_bodies(world);
        if let Some(fixed) = world.resource_mut::<FixedTime>() {
            fixed.set_rate(1.0);
        }
        for (entity, (_, ours)) in session.smoothing {
            if ours {
                world.remove::<GlobalTransform>(entity);
            }
        }
    }
    set_input_source(world, false);
    rpc::set_function_router(world, false);
    world.remove_resource::<ackee_net::LocalClient>();
    world.insert_resource(NetRole::Standalone);
    // Standalone play decides for itself again, so a client that has left goes on having
    // weather rather than being stuck in whatever the server last said.
    set_weather_authority(world, true);
}

fn frame_delta(world: &World) -> Duration {
    world.resource::<Time>().map_or(Duration::ZERO, Time::delta)
}

/// Pre-update: reads the network. A server admits clients and takes their
/// acknowledgements; a client applies spawns, despawns and snapshots.
pub fn net_receive(world: &mut World) {
    crate::terrain_trees::begin_frame(world);
    server_receive(world);
    replay::feed(world, frame_delta(world).as_secs_f64());
    client_receive(world);
    joining::settle(world);
}

/// Fixed update, before scripts: a client builds this tick's command from the networked
/// actions, axes and its view; a server picks each client's command for the tick it is
/// about to simulate (repeating the last one when the client's is missing).
pub fn net_input(world: &mut impl WorldView) {
    if let Some(session) = world.resource_mut::<ServerSession>() {
        let next = session.session.tick() + 1;
        for buffer in session.inputs.values_mut() {
            buffer.advance(next);
        }
        return;
    }
    // The session is held, not taken out: building the command needs it and the world's input
    // at the same time, which is the one borrow `with_resource_mut` exists for.
    world.with_resource_mut::<ClientSession, _>(|session, world| {
        if let Some(clock) = session.clock.as_mut()
            && session.session.is_joined()
        {
            let tick = clock.advance();
            apply_tick_replay(world, tick);
            // Effects gameplay predicts this tick are made at it (Phase 54b).
            if let Some(at) = world.resource_mut::<crate::gameplay::PredictionTick>() {
                at.0 = tick;
            }
            let mut command = InputCommand::empty(tick, &session.schema);
            if let (Some(map), Some(input)) =
                (world.resource::<InputMap>(), world.resource::<Input>())
            {
                for (index, action) in session.schema.actions().iter().enumerate() {
                    command.set_action(
                        index,
                        map.action_down(input, action),
                        map.action_pressed(input, action),
                    );
                }
                for (index, axis) in session.schema.axes().iter().enumerate() {
                    command.axes[index] = map.axis(input, axis);
                }
            }
            if let Some(view) = world.resource::<LocalView>() {
                command.yaw = view.yaw;
                command.pitch = view.pitch;
            }
            command.view_tick = session
                .remote_clock
                .as_ref()
                .and_then(RemoteClock::render_tick);
            // What the server will read, which is also what this tick predicts with.
            session.sender.push(command.quantized(&session.schema));
        }
    });
}

/// What [`net_input`] touches: the sessions, the recorded replay it advances, and the input it
/// reads the command from. No components at all, which is why it can run beside
/// `interpolation`.
pub fn net_input_access() -> SystemAccess {
    SystemAccess::new()
        .resource_mut::<ServerSession>()
        .resource_mut::<ClientSession>()
        .resource_mut::<TickInputReplay>()
        .resource_mut::<Input>()
        .resource_mut::<crate::gameplay::PredictionTick>()
        .resource::<InputMap>()
        .resource::<LocalView>()
}

/// Replays recorded input on a client by the tick of the command it goes into rather than
/// by frame: each event's `frame` names a tick. Commands then carry the same input for the
/// same server ticks whatever the link does to the client's clock, so a lossy run and a
/// clean one can be compared tick for tick (tests and bots).
#[derive(Debug, Clone, Default)]
pub struct TickInputReplay {
    pub recording: ackee_platform::InputRecording,
    /// The last tick whose events were applied.
    applied_through: Option<u64>,
}

impl TickInputReplay {
    pub fn new(recording: ackee_platform::InputRecording) -> Self {
        Self {
            recording,
            applied_through: None,
        }
    }
}

/// Client, before building the command for `tick`: applies the events up to it (ticks the
/// clock jumped over included; nothing again when it jumps back).
fn apply_tick_replay(world: &mut impl WorldView, tick: u64) {
    // Same shape as `net_input` one level down: the replay is held while the input it writes
    // into is borrowed. Nothing happens when the world has no recording, as before.
    world.with_resource_mut::<TickInputReplay, _>(|replay, world| {
        let from = replay.applied_through.map_or(0, |t| t + 1);
        if tick >= from {
            if let Some(input) = world.resource_mut::<Input>() {
                for t in from..=tick {
                    replay.recording.apply(t, input);
                }
            }
            replay.applied_through = Some(tick);
        }
    });
}

/// Fixed update, after physics: a server counts the tick.
pub fn net_tick(world: &mut World) {
    if let Some(session) = world.resource_mut::<ServerSession>() {
        session.session.advance_tick();
        let (tick, tick_rate) = (session.session.tick(), session.session.config().tick_rate);
        lag::record(world);
        detect_teleports(world);
        ragdoll::capture(world, tick, tick_rate);
        // This step's bolts, before the next step clears them.
        if let Some(mut session) = world.remove_resource::<ServerSession>() {
            weather::capture(world, &mut session);
            world.insert_resource(session);
        }
        return;
    }
    let Some(tick) = world
        .resource::<ClientSession>()
        .filter(|s| s.session.is_joined())
        .and_then(|s| s.clock.as_ref().map(|c| c.tick))
    else {
        return;
    };
    let Some(registry) = world.remove_resource::<ReplicationRegistry>() else {
        return;
    };
    record_prediction(world, &registry, tick);
    world.insert_resource(registry);
}

/// Server, after a simulated tick: marks replicated entities that moved farther than
/// [`ServerSession::teleport_distance`] since the last tick as [`Teleported`], so clients
/// snap them instead of sliding them there (a respawn, say). Gameplay may still insert the
/// marker itself for shorter jumps.
fn detect_teleports(world: &mut World) {
    let now: Vec<(Entity, Vec3)> = world
        .query_ref::<(Entity, &Replicated)>()
        .filter_map(|(entity, _)| Some((entity, world_transform(world, entity)?.translation)))
        .collect();
    let Some(session) = world.resource_mut::<ServerSession>() else {
        return;
    };
    let limit = session.teleport_distance;
    let mut jumped = Vec::new();
    let mut positions = HashMap::with_capacity(now.len());
    for (entity, position) in now {
        if session
            .positions
            .get(&entity)
            .is_some_and(|before| before.distance(position) > limit)
        {
            jumped.push(entity);
        }
        positions.insert(entity, position);
    }
    session.positions = positions;
    for entity in jumped {
        let _ = world.insert(entity, Teleported);
    }
}

/// Post-update: a server sends spawns, despawns and this interval's snapshots; a client
/// acknowledges the newest snapshot. Both flush their transports.
pub fn net_send(world: &mut World) {
    server_send(world);
    client_send(world);
}

fn server_receive(world: &mut World) {
    let Some(mut session) = world.remove_resource::<ServerSession>() else {
        return;
    };
    let delta = frame_delta(world);
    // Clients joining this frame are told whether this host allows cheats (ABI 1.51).
    session
        .session
        .set_allow_cheats(ackee_core::cvar::flag("net.allow_cheats"));
    session.session.update(delta);
    for limiter in session.rpc_limiters.values_mut() {
        limiter.advance(delta.as_secs_f32());
    }
    let drained = STRIKE_DECAY * delta.as_secs_f32();
    session.strikes.retain(|_, points| {
        *points -= drained;
        *points > 0.0
    });
    let mut joined = Vec::new();
    let mut left = Vec::new();
    let mut events = ConnectionEvents::default();
    // Clients that came back: sent the world like a new client, without gameplay being told
    // anyone arrived.
    let mut resync = Vec::new();
    while let Some(event) = session.session.poll_event() {
        match event {
            SessionEvent::Joined(peer) => {
                anti_cheat::joined(world, peer);
                match session.session.follows(peer) {
                    true => travel::tell(world, &mut session, peer),
                    false => joined.push(peer),
                }
            }
            SessionEvent::Away { peer, reason } => {
                // The seat, its entities and their owner stay for the rejoin grace; nothing is
                // sent to the client or read from it meanwhile.
                ackee_core::log::info!(%peer, %reason, "client lost; keeping its seat");
                session.snapshots.remove_client(peer);
                session.inputs.remove(&peer);
                session.rpc_limiters.remove(&peer);
                session.strikes.remove(&peer);
                events.away.push(peer.0 as u32);
            }
            SessionEvent::Rejoined { old, new } => {
                ackee_core::log::info!(%old, %new, "client rejoined its seat");
                session.travel.rename(old, new);
                // What the client owned is the new connection's: the next send tells everyone.
                for (_, replicated) in world.query::<(Entity, &mut Replicated)>() {
                    if replicated.owner == Owner::Client(old) {
                        replicated.owner = Owner::Client(new);
                    }
                }
                match session.session.follows(new) {
                    true => travel::tell(world, &mut session, new),
                    false => resync.push(new),
                }
                anti_cheat::left(world, old);
                anti_cheat::joined(world, new);
                // A seat adopted in a host migration came back from the id gameplay knew it
                // by under the old host, not from the stand-in that held it.
                let from = session.adopted.remove(&old).unwrap_or(old);
                events.rejoined.push((from.0 as u32, new.0 as u32));
                if let Some(voice) = world.resource_mut::<crate::voice_chat::VoiceChat>() {
                    voice.renumber(old.0 as u32, new.0 as u32);
                }
            }
            SessionEvent::Left { peer, reason } => {
                ackee_core::log::info!(%peer, %reason, "client left");
                session.snapshots.remove_client(peer);
                session.inputs.remove(&peer);
                session.rpc_limiters.remove(&peer);
                session.strikes.remove(&peer);
                session.kicked.remove(&peer);
                if session.travel.forget(peer) {
                    left.push(peer);
                }
                anti_cheat::left(world, peer);
                if let Some(voice) = world.resource_mut::<crate::voice_chat::VoiceChat>() {
                    voice.forget(peer.0 as u32);
                }
            }
            SessionEvent::Refused {
                peer,
                refusal: refusal @ ackee_net::Refusal::Busy,
            } => {
                ackee_core::log::debug!(%peer, %refusal, "connection dropped");
            }
            SessionEvent::Refused { peer, refusal } => {
                ackee_core::log::warn!(%peer, %refusal, "client refused");
            }
        }
    }
    // And the clients that have loaded the server's scene by now: new ones, ones that came
    // back, and after a change of scene all of them.
    joined.extend(travel::arrivals(&mut session, delta));
    // A new client needs every dynamic entity that exists now, and so does one that came
    // back.
    let arrivals: Vec<PeerId> = joined.iter().chain(&resync).copied().collect();
    for &peer in &arrivals {
        session.snapshots.add_client(peer);
        session.inputs.insert(peer, InputBuffer::new());
    }
    if !arrivals.is_empty() {
        // The plan for a host that leaves is sent again: those that were away missed it.
        session.migration_sent.clear();
    }
    // Gameplay hears of a client once in a scene, however often its connection comes back.
    joined.retain(|&peer| session.travel.introduce(peer));
    if !arrivals.is_empty() {
        for (bytes, is_spawn) in entities_to_catch_up(world, &session) {
            for &peer in &arrivals {
                send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
                if is_spawn {
                    session.stats.spawns += 1;
                }
            }
        }
    }
    // And the weather, so a client that joins mid-storm is in the storm on its first frame
    // rather than at the next beat.
    if !arrivals.is_empty() {
        weather::send_to_joined(world, &mut session, &arrivals);
        // And the scenes added to the level, which it adds before anything else of them.
        scenes::send_to_joined(world, &mut session, &arrivals);
        // And the data layers that are on (Phase 77d).
        data_layers::send_to_joined(world, &mut session, &arrivals);
        // And what has broken (Phase 62b).
        for (id, broken) in crate::destruction::all_broken(world) {
            for bytes in crate::destruction::encode_breaks(id, &broken) {
                for &peer in &arrivals {
                    send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
                }
            }
        }
        // And the trees that are down.
        for bytes in crate::terrain_trees::joined_messages(world) {
            for &peer in &arrivals {
                send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
            }
        }
    }
    world.insert_resource(events);
    let mut calls = Vec::new();
    'peers: for peer in session.session.clients() {
        // Reliable: RPCs, in the order the client made them.
        while !session.is_kicked(peer)
            && let Some(bytes) = session
                .session
                .transport_mut()
                .receive(peer, Channel::ReliableOrdered)
        {
            match judge(&bytes) {
                Err(offense) => {
                    session.strike(peer, offense);
                }
                Ok(wire::RPC) => {
                    calls.extend(rpc::server_accept(&mut session, world, peer, &bytes));
                }
                Ok(wire::VOICE_MUTE) => {
                    if !crate::voice_chat::server_accept(world, peer, &bytes) {
                        session.strike(peer, Offense::Malformed);
                    }
                }
                Ok(wire::ANTI_CHEAT) => anti_cheat::server_message(world, peer, &bytes),
                Ok(_) => {
                    session.strike(peer, Offense::Unexpected);
                }
            }
        }
        while !session.is_kicked(peer)
            && let Some(bytes) = session
                .session
                .transport_mut()
                .receive(peer, Channel::Unreliable)
        {
            match judge(&bytes) {
                Err(offense) => {
                    session.strike(peer, offense);
                }
                Ok(wire::RPC) => {
                    calls.extend(rpc::server_accept(&mut session, world, peer, &bytes));
                }
                Ok(wire::VOICE) => {
                    if !crate::voice_chat::server_accept(world, peer, &bytes) {
                        session.strike(peer, Offense::Malformed);
                    }
                }
                Ok(wire::ACK) => match decode_ack(&bytes) {
                    Some(tick) => session.snapshots.ack(peer, tick),
                    None => {
                        session.strike(peer, Offense::Malformed);
                    }
                },
                Ok(wire::INPUT) => match decode_input(&bytes, &session.schema) {
                    Some(Ok(commands)) => {
                        session.stats.inputs += 1;
                        if let Some(buffer) = session.inputs.get_mut(&peer) {
                            buffer.receive(commands);
                        }
                    }
                    _ => {
                        ackee_core::log::debug!(%peer, "bad input message");
                        session.strike(peer, Offense::Malformed);
                    }
                },
                Ok(_) => {
                    session.strike(peer, Offense::Unexpected);
                }
            }
        }
        // Clients send nothing on the other channels.
        for channel in [Channel::UnreliableSequenced, Channel::ReliableUnordered] {
            while let Some(_bytes) = session.session.transport_mut().receive(peer, channel) {
                if session.strike(peer, Offense::Unexpected) {
                    continue 'peers;
                }
            }
        }
    }
    world.insert_resource(session);
    // Gameplay hears about arrivals and departures before any of the new client's calls.
    if (!joined.is_empty() || !left.is_empty()) && world.resource::<ScriptHost>().is_some() {
        world.resource_scope::<ScriptHost, _>(|world, host| {
            for peer in &joined {
                host.client_connected(world, peer.0 as u32);
            }
            for peer in &left {
                host.client_disconnected(world, peer.0 as u32);
            }
        });
    }
    // Run clients' calls with the session in the world, so they can make calls of their own.
    rpc::server_run(world, calls);
}

/// A client's message by its kind and size: the kind, or what is wrong with it.
fn judge(bytes: &[u8]) -> Result<u8, Offense> {
    let kind = wire::kind(bytes).ok_or(Offense::Malformed)?;
    let max = wire::max_from_client(kind).ok_or(Offense::Unexpected)?;
    if bytes.len() > max {
        return Err(Offense::Oversized);
    }
    Ok(kind)
}

fn send(session: &mut NetServer, peer: PeerId, channel: Channel, bytes: &[u8]) {
    if let Err(error) = session.transport_mut().send(peer, channel, bytes) {
        ackee_core::log::warn!(%peer, %error, "could not send to client");
    }
}

/// The dynamic entities that exist now and their owners, as the spawn and ownership messages
/// a client that has just arrived is sent (with whether each is a spawn).
fn entities_to_catch_up(world: &World, session: &ServerSession) -> Vec<(Vec<u8>, bool)> {
    let Some(registry) = world.resource::<ReplicationRegistry>() else {
        return Vec::new();
    };
    let tick = session.session.tick();
    let mut out = Vec::new();
    let mut ids: Vec<NetId> = session.dynamic.keys().copied().collect();
    ids.sort();
    for id in ids {
        let dynamic = &session.dynamic[&id];
        if !world.is_alive(dynamic.entity) {
            continue;
        }
        let spawn = Spawn {
            tick,
            id,
            owner: dynamic.owner,
            prefab: dynamic.prefab.clone(),
            values: gather_values(world, registry, dynamic.entity),
        };
        out.push((spawn.encode(registry, world), true));
    }
    let mut owned: Vec<(NetId, Owner)> = session
        .owners
        .iter()
        .filter(|(_, owner)| **owner != Owner::Server)
        .map(|(id, owner)| (*id, *owner))
        .collect();
    owned.sort_by_key(|(id, _)| *id);
    for (id, owner) in owned {
        out.push((Ownership { tick, id, owner }.encode(), false));
    }
    out
}

/// Everything a client arriving now is told before its first snapshot (Phase 88d: what a new
/// recording starts with): the dynamic entities, owners, weather, added scenes and breaks.
fn catch_up_messages(world: &World) -> Vec<Vec<u8>> {
    let Some(session) = world.resource::<ServerSession>() else {
        return Vec::new();
    };
    let mut out: Vec<Vec<u8>> = entities_to_catch_up(world, session)
        .into_iter()
        .map(|(bytes, _)| bytes)
        .collect();
    out.extend(weather::joined_message(world));
    out.extend(scenes::joined_message(world));
    out.extend(data_layers::joined_message(world, session.session.tick()));
    for (id, broken) in crate::destruction::all_broken(world) {
        out.extend(crate::destruction::encode_breaks(id, &broken));
    }
    out.extend(crate::terrain_trees::joined_messages(world));
    out
}

/// Sends a spawn or snapshot, packed when that is smaller and the server compresses (Phase
/// 88c, `net.compression`).
fn send_packable(
    session: &mut NetServer,
    peer: PeerId,
    channel: Channel,
    bytes: &[u8],
    compress: bool,
) {
    match compress.then(|| ackee_net::compress::pack(bytes)).flatten() {
        Some(packed) => send(session, peer, channel, &packed),
        None => send(session, peer, channel, bytes),
    }
}

/// How the snapshot pass scales, from the console variables (Phase 88c).
fn scale_settings() -> ScaleSettings {
    let registry = ackee_core::cvar::global();
    ScaleSettings {
        adaptive_budget: registry.flag("net.adaptive_budget"),
        parallel_from: usize::try_from(registry.int("net.parallel_snapshots_from")).unwrap_or(0),
    }
}

/// Every replicated component's values on `entity`, for snapshots and spawns.
fn gather_values(
    world: &World,
    registry: &ReplicationRegistry,
    entity: Entity,
) -> Vec<(usize, Vec<ackee_reflect::PropertyValue>)> {
    registry
        .components_on(world, entity)
        .into_iter()
        .filter_map(|component| Some((component, registry.read(world, entity, component)?)))
        .collect()
}

/// Every replicated entity with its position, values and groups. A dormant one's values are
/// the ones it froze at, read once a flush rather than every snapshot (Phase 88c).
fn gather_entities(
    world: &World,
    registry: &ReplicationRegistry,
    dormant: &mut HashMap<NetId, (u32, EntityValues)>,
) -> Vec<ReplicatedEntity> {
    let mut entities: Vec<ReplicatedEntity> = world
        .query_ref::<(Entity, &NetId, &Replicated)>()
        .map(|(entity, id, replicated)| {
            let sleeping = world.get::<Dormant>(entity).map(|d| d.epoch);
            let values = match sleeping {
                Some(epoch) => match dormant.get(id) {
                    Some((frozen, values)) if *frozen == epoch => values.clone(),
                    _ => {
                        let values = gather_values(world, registry, entity);
                        dormant.insert(*id, (epoch, values.clone()));
                        values
                    }
                },
                None => {
                    dormant.remove(id);
                    gather_values(world, registry, entity)
                }
            };
            let mut gathered = ReplicatedEntity::new(
                *id,
                world_transform(world, entity).map_or(Vec3::ZERO, |t| t.translation),
                replicated.clone(),
                values,
            );
            gathered.groups = world.get::<NetGroups>(entity).map_or(0, |g| g.0);
            gathered.dormant = sleeping;
            gathered
        })
        .collect();
    entities.sort_by_key(|e| e.id);
    if dormant.len() > entities.len() {
        dormant.retain(|id, _| entities.binary_search_by_key(id, |e| e.id).is_ok());
    }
    entities
}

/// Where `peer` sees from: the first entity it owns.
fn view_of(peer: PeerId, entities: &[ReplicatedEntity]) -> Option<Vec3> {
    entities
        .iter()
        .find(|e| e.replicated.owner == Owner::Client(peer))
        .map(|e| e.position)
}

fn server_send(world: &mut World) {
    let Some(mut session) = world.remove_resource::<ServerSession>() else {
        return;
    };
    let Some(registry) = world.resource::<ReplicationRegistry>() else {
        world.insert_resource(session);
        return;
    };
    let tick = session.session.tick();
    let clients = session.session.clients();

    // Entities that appeared since the level loaded, and ones that went away.
    let mut spawned = Vec::new();
    for (entity, id, replicated) in world.query_ref::<(Entity, &NetId, &Replicated)>() {
        if session.is_level_entity(*id) || session.dynamic.contains_key(id) {
            continue;
        }
        let Some(prefab) = world.get::<PrefabSource>(entity) else {
            if session.unspawnable.insert(*id) {
                ackee_core::log::warn!(
                    id = id.0,
                    "a replicated entity spawned without a prefab cannot be sent to clients"
                );
            }
            continue;
        };
        session.dynamic.insert(
            *id,
            DynamicEntity {
                entity,
                prefab: prefab.0.clone(),
                owner: replicated.owner,
            },
        );
        spawned.push(*id);
    }
    let mut gone: Vec<NetId> = session
        .dynamic
        .iter()
        .filter(|(_, d)| !world.is_alive(d.entity))
        .map(|(id, _)| *id)
        .collect();
    gone.sort();
    for id in gone {
        session.dynamic.remove(&id);
        let bytes = Despawn { tick, id }.encode();
        for &peer in &clients {
            send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
            session.stats.despawns += 1;
        }
        session.record_reliable(Channel::ReliableOrdered, &bytes);
    }
    let compress = ackee_core::cvar::flag("net.compression");
    spawned.sort();
    for id in spawned {
        let dynamic = session.dynamic[&id].clone();
        let spawn = Spawn {
            tick,
            id,
            owner: dynamic.owner,
            prefab: dynamic.prefab,
            values: gather_values(world, registry, dynamic.entity),
        };
        let bytes = spawn.encode(registry, world);
        for &peer in &clients {
            send_packable(
                &mut session.session,
                peer,
                Channel::ReliableOrdered,
                &bytes,
                compress,
            );
            session.stats.spawns += 1;
        }
        session.record_reliable(Channel::ReliableOrdered, &bytes);
    }

    // Owners that changed since clients were last told.
    let mut changed_owners = Vec::new();
    for (_, id, replicated) in world.query_ref::<(Entity, &NetId, &Replicated)>() {
        let known = session.owners.get(id).copied().unwrap_or(Owner::Server);
        if known != replicated.owner {
            session.owners.insert(*id, replicated.owner);
            changed_owners.push(Ownership {
                tick,
                id: *id,
                owner: replicated.owner,
            });
        }
    }
    changed_owners.sort_by_key(|o| o.id);
    for ownership in changed_owners {
        let bytes = ownership.encode();
        for &peer in &clients {
            send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
        }
        session.record_reliable(Channel::ReliableOrdered, &bytes);
    }

    // Snapshots on the interval.
    let interval = u64::from(session.session.config().ticks_per_snapshot());
    let due = session
        .last_snapshot_tick
        .is_none_or(|last| tick.saturating_sub(last) >= interval);
    if due && (!clients.is_empty() || session.recorder.is_some()) {
        let entities = gather_entities(world, registry, &mut session.dormant);
        session.snapshots.begin(&entities);
        // A session whose origin has moved says where it is (Phase 55c).
        let origin = world
            .resource::<crate::world_origin::WorldOrigin>()
            .filter(|o| o.moved() || o.epoch > 0)
            .map(|o| OriginStamp {
                epoch: o.epoch,
                offset: o.offset,
                since: session.origin_since,
            });
        // Every client's snapshot in one pass, on the worker pool from enough clients
        // (Phase 88c); the recorder's last, a whole one at each keyframe (Phase 88d).
        session.snapshots.set_settings(scale_settings());
        let mut requests: Vec<(PeerId, Option<Vec3>)> = clients
            .iter()
            .map(|&peer| (peer, view_of(peer, &entities)))
            .collect();
        for &peer in &clients {
            if let Some(stats) = session.session.transport().stats(peer) {
                session.snapshots.set_link_loss(peer, stats.packet_loss);
            }
        }
        let keyframe = session
            .recorder
            .as_ref()
            .filter(|recorder| recorder.is_recording())
            .map(|recorder| recorder.keyframe_due(tick));
        if let Some(keyframe) = keyframe {
            if keyframe {
                session
                    .snapshots
                    .forget_ack(ackee_net::replay::REPLAY_CLIENT);
            }
            requests.push((ackee_net::replay::REPLAY_CLIENT, None));
        }
        let built = session
            .snapshots
            .build_all(&requests, tick, &entities, registry, world, origin);
        for ((peer, _), built) in requests.iter().zip(built) {
            if *peer == ackee_net::replay::REPLAY_CLIENT {
                session.snapshots.ack(*peer, tick);
                if let Some(recorder) = session.recorder.as_mut() {
                    recorder.snapshot(tick, built.bytes, keyframe == Some(true));
                }
                continue;
            }
            session.stats.snapshots += 1;
            session.stats.snapshot_bytes += built.bytes.len() as u64;
            send_packable(
                &mut session.session,
                *peer,
                Channel::UnreliableSequenced,
                &built.bytes,
                compress,
            );
        }
        session.last_snapshot_tick = Some(tick);
        // A teleport mark stays (and goes out in every snapshot) until each client has
        // acknowledged a snapshot that carried it: a lost snapshot must not lose the snap.
        let marked: Vec<Entity> = world
            .query_ref::<(Entity, &Teleported)>()
            .map(|(e, _)| e)
            .collect();
        session
            .teleport_marks
            .retain(|entity, _| marked.contains(entity));
        for entity in marked {
            let sent = *session.teleport_marks.entry(entity).or_insert(tick);
            let seen_by_all = clients.iter().all(|&peer| {
                session
                    .snapshots
                    .acked(peer)
                    .is_some_and(|acked| acked >= sent)
            });
            if seen_by_all {
                world.remove::<Teleported>(entity);
                session.teleport_marks.remove(&entity);
            }
        }
    }
    // What gameplay did to cosmetic ragdolls, after this frame's spawns and snapshots.
    ragdoll::send_commands(world, &mut session);
    // The weather, at every transition, whenever a bolt struck, and once a second regardless.
    weather::send_if_due(world, &mut session);
    // The added scenes, whenever the server's list changes (Phase 43e).
    scenes::send_if_changed(world, &mut session);
    // The data layers, whenever one is switched (Phase 77d).
    data_layers::send_if_changed(world, &mut session);
    // What broke this step (Phase 62b).
    for (id, broke) in crate::destruction::take_unsent(world) {
        for bytes in crate::destruction::encode_breaks(id, &broke) {
            for &peer in &clients {
                send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
            }
            session.record_reliable(Channel::ReliableOrdered, &bytes);
        }
    }
    // And which trees were felled.
    for bytes in crate::terrain_trees::unsent_messages(world) {
        for &peer in &clients {
            send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
        }
        session.record_reliable(Channel::ReliableOrdered, &bytes);
    }
    // Who plays here, for a client to take over if the host leaves (Phase 61b).
    migration::send_plan(world, &mut session);
    // Voices, to whoever should hear them (Phase 61c).
    let joined = session.session.clients();
    crate::voice_chat::server_send(world, &mut session.session, &joined);
    // The anti-cheat service's messages, and its kicks (Phase 88e).
    anti_cheat::server_send(world, &mut session);
    // Tell each client how far ahead its commands run.
    for peer in session.session.clients() {
        let buffered = session
            .inputs
            .get(&peer)
            .and_then(|buffer| buffer.buffered(tick));
        let ack = InputAck {
            server_tick: tick,
            buffered,
        };
        send(
            &mut session.session,
            peer,
            Channel::Unreliable,
            &ack.encode(),
        );
    }
    session.session.flush();
    world.insert_resource(session);
}

/// A client that lost its server tries a new connection now and then, asking for its seat.
fn try_reconnect(session: &mut ClientSession, delta: Duration) {
    let Some(reconnect) = session.reconnect.as_mut() else {
        return;
    };
    let Some(lost_for) = reconnect.lost_for.as_mut() else {
        return;
    };
    *lost_for += delta;
    if *lost_for > reconnect.give_up {
        ackee_core::log::warn!("could not get back to the server; giving up");
        reconnect.lost_for = None;
        reconnect.rejoining = false;
        return;
    }
    reconnect.since_attempt += delta;
    // One attempt at a time: the last must have ended first.
    if reconnect.since_attempt < reconnect.every
        || !matches!(session.session.state(), ClientState::Ended(_))
    {
        return;
    }
    reconnect.since_attempt = Duration::ZERO;
    // To the client that took over from a host that left, or back to the same server.
    let attempt = match migration::connect(session) {
        Some(attempt) => attempt,
        None => (session.reconnect.as_mut().expect("checked above").connect)(),
    };
    let reconnect = session.reconnect.as_mut().expect("checked above");
    match attempt {
        Ok(transport) => {
            let mut client = client_connection(
                transport,
                session.schema_hash,
                session.terrain_hash,
                session.credential.clone(),
            );
            if session.session.follows() || session.travel.has_moved() {
                client.follow();
            }
            if let Some(ticket) = reconnect.ticket {
                client = client.with_rejoin(ticket);
            }
            session.session = client;
            reconnect.rejoining = true;
        }
        Err(error) => ackee_core::log::debug!(%error, "cannot reach the server yet"),
    }
}

/// A client back from a lost connection starts over from what the server sends: the dynamic
/// entities, their values and its predictions are dropped, and the server's resync rebuilds
/// them.
fn resync_client_world(world: &mut World, session: &mut ClientSession) {
    let mut ids: Vec<NetId> = session.dynamic.drain().collect();
    ids.sort();
    for id in ids {
        despawn_dynamic(world, id);
    }
    session.snapshots = SnapshotClient::new();
    session.server_tick = None;
    session.sender = InputSender::new();
    session.prediction = PredictionHistory::new();
    session.physics_history = PhysicsHistory::default();
    session.replaying = None;
    session.interpolation.clear();
    for (entity, (_, ours)) in session.smoothing.drain() {
        if ours {
            world.remove::<GlobalTransform>(entity);
        }
    }
}

fn client_receive(world: &mut World) {
    let Some(mut session) = world.remove_resource::<ClientSession>() else {
        return;
    };
    let delta = frame_delta(world);
    try_reconnect(&mut session, delta);
    session.session.update(delta);
    let mut events = ConnectionEvents {
        lost: session.reconnect.as_ref().is_some_and(Reconnect::trying),
        ..Default::default()
    };
    let mut promote = false;
    while let Some(event) = session.session.poll_event() {
        match event {
            SessionEvent::Joined(_) => {
                ackee_core::log::info!("joined the server");
                if let Some(reconnect) = session.reconnect.as_mut()
                    && reconnect.rejoining
                {
                    reconnect.rejoining = false;
                    reconnect.lost_for = None;
                    reconnect.rejoins += 1;
                    events.lost = false;
                    resync_client_world(world, &mut session);
                    // The server may have lost this machine's mutes with the connection (a new
                    // host has none of them): it is told them all again.
                    if let Some(voice) = world.resource_mut::<crate::voice_chat::VoiceChat>() {
                        voice.resend_mutes();
                    }
                }
                if let Some(id) = session.session.client_id() {
                    world.insert_resource(ackee_net::LocalClient(id));
                }
                anti_cheat::client_joined(world);
                let tick = match session.session.state() {
                    ClientState::Joined { tick, .. } => *tick,
                    _ => 0,
                };
                let rtt = session
                    .session
                    .transport()
                    .stats(PeerId::SERVER)
                    .map_or(Duration::ZERO, |s| s.rtt);
                let half_rtt_ticks =
                    (rtt.as_secs_f64() / 2.0 / session.base_step.as_secs_f64()).round() as u64;
                session.clock = Some(ClientClock::start(tick, half_rtt_ticks));
                session.restart_remote_clock();
            }
            SessionEvent::Left { reason, .. } => {
                ackee_core::log::info!(%reason, "left the server");
                world.remove_resource::<ackee_net::LocalClient>();
                anti_cheat::client_left(world);
                // A listen server's host that left: one client takes over, the others go to it.
                // Only a host this client was in a game with: an attempt to reach the successor
                // that ends is not another host leaving.
                if reason == ackee_net::transport::DisconnectReason::Remote
                    && session.migration.is_some()
                    && !session.migration_plan.is_empty()
                    && !session.reconnect.as_ref().is_some_and(Reconnect::trying)
                {
                    promote = migration::host_left(world, &mut session);
                    events.host_left = !promote;
                    events.lost = !promote;
                    continue;
                }
                // A lost connection, not one this side ended: try to get back to the seat.
                // A server gameplay asked for that never answered, or that sent this player away,
                // is not one to get back to: the machine is the game's again.
                let was_in = session.session.rejoin_ticket().is_some()
                    && reason != ackee_net::transport::DisconnectReason::Remote;
                if let Some(reconnect) = session.reconnect.as_mut()
                    && reason != ackee_net::transport::DisconnectReason::Local
                    && !reconnect.trying()
                    && (was_in || !session.travel.by_gameplay)
                {
                    reconnect.ticket = session.session.rejoin_ticket().or(reconnect.ticket);
                    reconnect.lost_for = Some(Duration::ZERO);
                    reconnect.since_attempt = reconnect.every;
                    events.lost = true;
                    events.lost_now = true;
                }
            }
            SessionEvent::Refused { refusal, .. } => {
                ackee_core::log::warn!(%refusal, "the server refused us");
                // For gameplay to tell the player why (ABI 1.51's `net_refusal`).
                world.insert_resource(NetRefusal(refusal.to_string()));
            }
            SessionEvent::Rejoined { old, new } => {
                ackee_core::log::info!(%old, %new, "back in our seat");
                // After a host migration the new host held the seat under a stand-in's id;
                // gameplay hears the id this machine had under the old host.
                let ticket = session.reconnect.as_ref().and_then(|r| r.ticket);
                let from = match ticket {
                    Some(ticket) if old == migration::adopted(ticket.client_id) => {
                        PeerId(ticket.client_id)
                    }
                    _ => old,
                };
                events.rejoined.push((from.0 as u32, new.0 as u32));
            }
            SessionEvent::Away { .. } => {}
        }
    }
    world.insert_resource(events);
    if promote {
        migration::promote(world, session);
        return;
    }
    if let Some(clock) = session.remote_clock.as_mut() {
        clock.advance(delta.as_secs_f32());
    }
    if !session.session.is_joined() {
        world.insert_resource(session);
        return;
    }
    let Some(mut registry) = world.remove_resource::<ReplicationRegistry>() else {
        world.insert_resource(session);
        return;
    };

    // Reliable: spawns and despawns, in order.
    enum Reliable {
        Spawn(Spawn, Vec<FieldChange>),
        Despawn(Despawn),
        Owner(Ownership),
        /// Decoded when its turn comes, so it can name entities spawned just before it.
        Rpc(Vec<u8>),
        Ragdoll(Vec<u8>),
        Weather(Vec<u8>),
        Scenes(Vec<u8>),
        Fracture(Vec<u8>),
        Trees(Vec<u8>),
        Travel(Vec<u8>),
    }
    let mut reliable = Vec::new();
    while let Some(bytes) = session
        .session
        .transport_mut()
        .receive(PeerId::SERVER, Channel::ReliableOrdered)
    {
        if !server_message_fits(&mut session, &bytes) {
            continue;
        }
        match wire::kind(&bytes) {
            Some(wire::SPAWN) => match Spawn::decode(&bytes, &registry, world) {
                Some(Ok((spawn, changes))) => reliable.push(Reliable::Spawn(spawn, changes)),
                Some(Err(error)) => ackee_core::log::warn!(%error, "bad spawn message"),
                None => {}
            },
            Some(wire::DESPAWN) => match Despawn::decode(&bytes) {
                Some(Ok(despawn)) => reliable.push(Reliable::Despawn(despawn)),
                Some(Err(error)) => ackee_core::log::warn!(%error, "bad despawn message"),
                None => {}
            },
            Some(OWNER) => match Ownership::decode(&bytes) {
                Some(Ok(ownership)) => reliable.push(Reliable::Owner(ownership)),
                Some(Err(error)) => ackee_core::log::warn!(%error, "bad ownership message"),
                None => {}
            },
            Some(wire::RPC) => reliable.push(Reliable::Rpc(bytes)),
            Some(wire::RAGDOLL) => reliable.push(Reliable::Ragdoll(bytes)),
            Some(wire::WEATHER) => reliable.push(Reliable::Weather(bytes)),
            Some(wire::SCENES) => reliable.push(Reliable::Scenes(bytes)),
            Some(wire::FRACTURE) => reliable.push(Reliable::Fracture(bytes)),
            Some(wire::TREES) => reliable.push(Reliable::Trees(bytes)),
            Some(wire::TRAVEL) => reliable.push(Reliable::Travel(bytes)),
            Some(wire::ANTI_CHEAT) => anti_cheat::client_message(world, &bytes),
            Some(wire::DATA_LAYERS) => data_layers::receive(world, &bytes),
            Some(wire::MIGRATION) => match migration::decode_plan(&bytes) {
                Some(plan) => {
                    migration::follow_renames(world, &mut session, &plan);
                    session.migration_plan = plan;
                }
                None => ackee_core::log::warn!("bad migration message"),
            },
            _ => {}
        }
    }
    let my_id = session.session.client_id();
    for message in reliable {
        match message {
            Reliable::Spawn(spawn, mut changes) => {
                // Made at an origin this client has since followed away from (Phase 55c).
                if let Some(delta) = session.origin_shift_since(spawn.tick) {
                    shift_changes(&registry, &mut changes, delta);
                }
                if spawn_dynamic(world, &registry, &spawn, &changes, my_id) {
                    session.dynamic.insert(spawn.id);
                    session.stats.spawns += 1;
                }
            }
            Reliable::Owner(ownership) => {
                apply_ownership(world, ownership, my_id);
            }
            Reliable::Ragdoll(bytes) => ragdoll::apply(world, &mut session, &bytes),
            Reliable::Weather(bytes) => weather::apply(world, &mut session, &bytes),
            Reliable::Scenes(bytes) => scenes::apply(world, &mut session, &bytes),
            Reliable::Fracture(bytes) => {
                if !crate::destruction::apply_message(world, &bytes) {
                    ackee_core::log::warn!("bad fracture message");
                }
            }
            Reliable::Travel(bytes) => travel::told(world, &mut session, &bytes),
            Reliable::Trees(bytes) => {
                if let Err(error) = crate::terrain_trees::apply_message(world, &bytes) {
                    ackee_core::log::warn!(%error, "bad trees message");
                }
            }
            Reliable::Rpc(bytes) => {
                // The call runs gameplay code, which may use the session.
                world.insert_resource(session);
                rpc::client_run(world, &bytes);
                let Some(back) = world.remove_resource::<ClientSession>() else {
                    world.insert_resource(registry);
                    return;
                };
                session = back;
            }
            Reliable::Despawn(despawn) => {
                if despawn_dynamic(world, despawn.id) {
                    session.dynamic.remove(&despawn.id);
                    session.stats.despawns += 1;
                }
            }
        }
    }
    travel::check(world, &mut session);
    if session.travelling() {
        // What else arrives is of the scene the server has left.
        for channel in [Channel::Unreliable, Channel::UnreliableSequenced] {
            while session
                .session
                .transport_mut()
                .receive(PeerId::SERVER, channel)
                .is_some()
            {}
        }
        world.insert_resource(session);
        world.insert_resource(registry);
        return;
    }
    // Scenes this machine added itself go again: the server decides (Phase 43e).
    scenes::hold_to_server(world, &session);

    // Unreliable: the server's word on our input timing, and unreliable RPCs.
    let mut unreliable_calls = Vec::new();
    while let Some(bytes) = session
        .session
        .transport_mut()
        .receive(PeerId::SERVER, Channel::Unreliable)
    {
        if !server_message_fits(&mut session, &bytes) {
            continue;
        }
        if wire::kind(&bytes) == Some(wire::RPC) {
            unreliable_calls.push(bytes);
            continue;
        }
        if wire::kind(&bytes) == Some(wire::VOICE_FROM) {
            if !crate::voice_chat::client_receive(world, &bytes) {
                session.stats.rejected += 1;
            }
            continue;
        }
        if let Some(ack) = InputAck::decode(&bytes)
            && let Some(clock) = session.clock.as_mut()
        {
            clock.feedback(ack);
            session.stats.input_acks += 1;
            if let Some(fixed) = world.resource_mut::<FixedTime>() {
                fixed.set_rate(clock.rate());
            }
        }
    }

    // Unreliable sequenced: snapshots, newest last.
    let mut updates = Vec::new();
    while let Some(bytes) = session
        .session
        .transport_mut()
        .receive(PeerId::SERVER, Channel::UnreliableSequenced)
    {
        if !server_message_fits(&mut session, &bytes)
            || !matches!(
                wire::kind(&bytes),
                Some(wire::SNAPSHOT | wire::SNAPSHOT_FAR)
            )
        {
            continue;
        }
        // A far session's snapshot says where the server's origin is (Phase 55c). When it
        // has moved, what arrived before is applied where it was, then this client's world
        // moves with the server's, and only then is the snapshot read against records that
        // moved too.
        if let Ok(Some(stamp)) = SnapshotClient::peek_origin(&bytes)
            && session.follows(&stamp)
        {
            world.insert_resource(session);
            for update in updates.drain(..) {
                apply_snapshot(world, &registry, update);
            }
            world.insert_resource(registry);
            follow_origin(world, stamp);
            let (Some(back), Some(registry_back)) = (
                world.remove_resource::<ClientSession>(),
                world.remove_resource::<ReplicationRegistry>(),
            ) else {
                return;
            };
            session = back;
            registry = registry_back;
        }
        match session.snapshots.decode(&bytes, &registry, world) {
            Ok(update) => {
                session.server_tick = Some(update.tick);
                session.stats.snapshots += 1;
                session.stats.snapshot_bytes += bytes.len() as u64;
                updates.push(update);
            }
            Err(error) => {
                session.stats.rejected += 1;
                ackee_core::log::debug!(%error, "snapshot not applied");
            }
        }
    }
    // Applying needs the session in the world: re-simulation runs scripts, which read the
    // replayed commands through it.
    world.insert_resource(session);
    for bytes in unreliable_calls {
        rpc::client_run(world, &bytes);
    }
    for update in updates {
        apply_snapshot(world, &registry, update);
    }
    world.insert_resource(registry);
    // The data layers the server switched by the tick this world has reached (Phase 77d).
    data_layers::apply_due(world);
}

impl ClientSession {
    /// The clock remote entities are shown by, started again from the snapshots that follow.
    fn restart_remote_clock(&mut self) {
        let interval = match self.session.state() {
            ClientState::Joined {
                tick_rate,
                snapshot_rate,
                ..
            } => tick_rate / (*snapshot_rate).max(1),
            _ => 2,
        };
        self.remote_clock = Some(RemoteClock::new(
            self.base_step.as_secs_f64(),
            interval.max(1),
        ));
    }

    /// The server's world origin this client has followed to (Phase 55c).
    pub fn world_origin(&self) -> OriginStamp {
        self.origins.last().copied().unwrap_or(OriginStamp::START)
    }

    /// Whether a snapshot's origin is one to move to: a later one, or the first word of an
    /// origin that moved before this client joined.
    fn follows(&self, stamp: &OriginStamp) -> bool {
        let now = self.world_origin();
        stamp.epoch > now.epoch || (stamp.epoch == now.epoch && stamp.offset != now.offset)
    }

    /// How far the world moved since the origin a message of `tick` was made at, when it is
    /// not the one followed now and is still remembered.
    fn origin_shift_since(&self, tick: u64) -> Option<[f32; 3]> {
        let now = self.world_origin();
        let then = self.origins.iter().rev().find(|o| o.since <= tick)?;
        (then.epoch != now.epoch).then(|| now.delta_from(then))
    }
}

/// Moves the world positions among `changes` by `-delta` (Phase 55c).
fn shift_changes(registry: &ReplicationRegistry, changes: &mut [FieldChange], delta: [f32; 3]) {
    for change in changes {
        if let PropertyValue::Vec3(v) = &mut change.value
            && registry.is_position(change.component, change.field)
        {
            *v = [v[0] - delta[0], v[1] - delta[1], v[2] - delta[2]];
        }
    }
}

/// A client moves its world as its server's moved (Phase 55c): by the difference between the
/// origin it followed last and `stamp`, through the same [`shift_world`] a standalone rebase
/// takes, which moves this session's records, predictions and interpolation with everything
/// else. The client's [`WorldOrigin`] is then the server's.
///
/// [`shift_world`]: crate::world_origin::shift_world
/// [`WorldOrigin`]: crate::world_origin::WorldOrigin
fn follow_origin(world: &mut World, stamp: OriginStamp) {
    let Some(now) = world
        .resource::<ClientSession>()
        .map(ClientSession::world_origin)
    else {
        return;
    };
    let delta = stamp.delta_from(&now);
    if world
        .resource::<crate::world_origin::WorldOrigin>()
        .is_none()
    {
        crate::world_origin::install(world, None, None);
    }
    crate::world_origin::shift_world(world, Vec3::from_array(delta));
    if let Some(origin) = world.resource_mut::<crate::world_origin::WorldOrigin>() {
        origin.offset = stamp.offset;
        origin.epoch = stamp.epoch;
    }
    if let Some(session) = world.resource_mut::<ClientSession>() {
        session.origins.push(stamp);
        if session.origins.len() > ORIGINS_KEPT {
            session.origins.remove(0);
        }
        session.stats.rebases += 1;
    }
}

/// Origins a client remembers, to place spawns made before a rebase.
const ORIGINS_KEPT: usize = 8;

/// What a rebase of the world by `delta` does to networked play (Phase 55c), called by
/// [`shift_world`](crate::world_origin::shift_world): a server's records of what each client
/// holds, where its entities were last tick and its hitbox history move with the world, and
/// the first tick at the new origin is noted for its snapshots; a client's records,
/// predictions and interpolation buffers move, and its whole-world physics snapshots (taken
/// for `predict_world`) are dropped, as they cannot be moved.
pub(crate) fn shift_origin(world: &mut World, delta: Vec3) {
    let Some(registry) = world.remove_resource::<ReplicationRegistry>() else {
        return;
    };
    let d = delta.to_array();
    if let Some(server) = world.resource_mut::<ServerSession>() {
        server.snapshots.shift_positions(&registry, d);
        for position in server.positions.values_mut() {
            *position -= delta;
        }
        server.hitboxes.shift(delta);
        server.origin_since = server.session.tick() + 1;
        server.stats.rebases += 1;
    }
    if let Some(client) = world.resource_mut::<ClientSession>() {
        client.snapshots.shift_positions(&registry, d);
        client.prediction.shift_positions(&registry, d);
        for buffer in client.interpolation.values_mut() {
            buffer.shift(delta);
        }
        client.physics_history = PhysicsHistory::default();
    }
    world.insert_resource(registry);
}

/// Where a server keeps the world near (Phase 55c): what each client sees from (the first
/// entity it owns) and, on a listen server, the host's camera, the middle of all of them. `None`
/// with nobody to keep it near.
pub(crate) fn server_focus(world: &World, camera: Option<Vec3>) -> Option<Vec3> {
    let session = world.resource::<ServerSession>()?;
    let mut points: Vec<Vec3> = Vec::new();
    for peer in session.session.clients() {
        let first = world
            .query_ref::<(Entity, &NetId, &Replicated)>()
            .filter(|(_, _, r)| r.owner == Owner::Client(peer))
            .min_by_key(|(_, id, _)| **id)
            .and_then(|(entity, _, _)| world_transform(world, entity))
            .map(|t| t.translation);
        points.extend(first);
    }
    let listen = world.resource::<NetRole>() == Some(&NetRole::ListenServer);
    if listen || points.is_empty() {
        points.extend(camera);
    }
    let first = *points.first()?;
    let (min, max) = points
        .iter()
        .fold((first, first), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    Some((min + max) * 0.5)
}

/// Whether a message from the server is of a kind servers send and within its size limit;
/// counts it as an offense if not.
fn server_message_fits(session: &mut ClientSession, bytes: &[u8]) -> bool {
    if wire::acceptable_from_server(bytes) {
        return true;
    }
    session.stats.offenses += 1;
    ackee_core::log::debug!(
        kind = ?wire::kind(bytes),
        len = bytes.len(),
        "dropped a message from the server"
    );
    false
}

/// The entities this client predicts: its own, marked `Predict::Owner`.
fn predicted_entities(world: &World, my_id: Option<PeerId>) -> Vec<(Entity, NetId)> {
    let Some(my_id) = my_id else {
        return Vec::new();
    };
    let mut entities: Vec<(Entity, NetId)> = world
        .query_ref::<(Entity, &NetId, &Replicated)>()
        .filter(|(_, _, r)| r.predict == Predict::Owner && r.owner == Owner::Client(my_id))
        .map(|(e, id, _)| (e, *id))
        .collect();
    entities.sort_by_key(|(_, id)| *id);
    entities
}

/// Applies a snapshot: other entities take the server's values as they are; the
/// predicted ones are compared with the prediction made for that tick and, on a
/// mismatch, put back to the server's state and re-simulated to the present.
fn apply_snapshot(world: &mut World, registry: &ReplicationRegistry, update: SnapshotUpdate) {
    let my_id = world
        .resource::<ClientSession>()
        .and_then(|s| s.session.client_id());
    let predicted = predicted_entities(world, my_id);
    let predicted_ids: HashSet<NetId> = predicted.iter().map(|(_, id)| *id).collect();
    let (mine, others): (Vec<FieldChange>, Vec<FieldChange>) = update
        .changes
        .into_iter()
        .partition(|c| predicted_ids.contains(&c.id));
    let tick = update.tick;

    // Remote entities shown interpolated get their transform through a pose buffer, at
    // the render tick, rather than the moment the snapshot lands.
    let transform_index = registry.index_of("Transform");
    let interpolated_ids: HashSet<NetId> = world
        .query_ref::<(Entity, &NetId, &Replicated)>()
        .filter(|(_, id, r)| r.interpolate && !predicted_ids.contains(id))
        .map(|(_, id, _)| *id)
        .collect();
    let (buffered, direct): (Vec<FieldChange>, Vec<FieldChange>) = others
        .into_iter()
        .partition(|c| Some(c.component) == transform_index && interpolated_ids.contains(&c.id));
    apply_changes(world, registry, &direct);
    settle_superseded_effects(world, registry, &predicted_ids, tick);
    if let (Some(transform_index), Some(session)) =
        (transform_index, world.resource_mut::<ClientSession>())
    {
        let mut ids: Vec<NetId> = buffered.iter().map(|c| c.id).collect();
        ids.sort();
        ids.dedup();
        for id in ids {
            let Some(values) = session.snapshots.values(id) else {
                continue;
            };
            let Some((_, fields)) = values.iter().find(|(c, _)| *c == transform_index) else {
                continue;
            };
            let Some(pose) = pose_of(fields) else {
                continue;
            };
            let buffer = session.interpolation.entry(id).or_default();
            let flagged = matches!(fields.get(2), Some(PropertyValue::Bool(true)));
            buffer.arrive(tick, pose, flagged, TELEPORT_DISTANCE);
            if buffer.take_teleport() {
                session.interpolation_stats.teleports += 1;
            }
        }
        if let Some(clock) = session.remote_clock.as_mut() {
            clock.arrived(tick);
        }
    }
    if mine.is_empty() {
        return;
    }
    let touched: HashSet<NetId> = mine.iter().map(|c| c.id).collect();

    // Compare the server's state at `tick` with what was predicted for it.
    let (mismatch, missing, checked) = {
        let session = world
            .resource::<ClientSession>()
            .expect("inserted by the caller");
        let mut mismatch = false;
        let mut missing = false;
        let mut checked = false;
        for (_, id) in &predicted {
            if !touched.contains(id) {
                continue;
            }
            let Some(server_state) = session.snapshots.values(*id) else {
                continue;
            };
            match session.prediction.state(tick, *id) {
                Some(predicted_state) => {
                    checked = true;
                    if !values_match(predicted_state, server_state) {
                        mismatch = true;
                    }
                }
                None => missing = true,
            }
        }
        (mismatch, missing, checked)
    };
    if checked && let Some(session) = world.resource_mut::<ClientSession>() {
        session.prediction_stats.checks += 1;
    }
    if !mismatch && !missing {
        // The server's state agrees with what was predicted for `tick`: so do the effects
        // predicted up to it (Phase 54b).
        for (entity, _) in &predicted {
            if let Some(state) = world.get_mut::<crate::gameplay::GameplayAttributes>(*entity) {
                state.effects.confirm_through(tick);
            }
        }
        // And the abilities activated with them (Phase 87b).
        let entities: Vec<Entity> = predicted.iter().map(|(e, _)| *e).collect();
        crate::abilities::settle_predicted(world, &entities, tick, true);
        return;
    }
    // Activations predicted on these entities are taken back first (Phase 87b): the effects
    // they applied are predictions undone just below.
    let entities: Vec<Entity> = predicted.iter().map(|(e, _)| *e).collect();
    crate::abilities::settle_predicted(world, &entities, tick, false);
    // It does not: like the movement below, every effect predicted on these entities is taken
    // away and undone, the server's state taken, and the ticks since played again, which
    // predicts the later ones again.
    for (entity, _) in &predicted {
        if let Some(state) = world.get_mut::<crate::gameplay::GameplayAttributes>(*entity) {
            let crate::gameplay::GameplayAttributes {
                attributes,
                effects,
            } = state;
            effects.reject_predictions(attributes);
        }
    }

    // Remember what is on screen, then take the server's state at `tick`.
    let shown: Vec<(Entity, Transform)> = predicted
        .iter()
        .filter_map(|(e, _)| world.get::<Transform>(*e).map(|t| (*e, *t)))
        .collect();
    let (current, predict_world) = {
        let session = world
            .resource_mut::<ClientSession>()
            .expect("inserted by the caller");
        if mismatch {
            session.prediction_stats.corrections += 1;
        } else {
            session.prediction_stats.adopted += 1;
        }
        (
            session.clock.as_ref().map_or(tick, |c| c.tick),
            session.predict_world,
        )
    };
    if predict_world {
        let snapshot = world
            .resource::<ClientSession>()
            .and_then(|s| s.physics_history.at(tick).cloned());
        if let Some(snapshot) = snapshot {
            crate::rollback::restore_simulation(world, &snapshot);
        }
    }
    let server_states: Vec<(Entity, EntityValues)> = {
        let session = world
            .resource::<ClientSession>()
            .expect("inserted by the caller");
        predicted
            .iter()
            .filter_map(|(e, id)| session.snapshots.values(*id).map(|v| (*e, v.clone())))
            .collect()
    };
    // What the notify-flagged fields hold now, to announce what the correction changes.
    let flagged_before: Vec<(Entity, usize, usize, Option<PropertyValue>)> = server_states
        .iter()
        .flat_map(|(entity, state)| {
            state.iter().flat_map(move |(component, fields)| {
                (0..fields.len()).map(move |field| (*entity, *component, field))
            })
        })
        .filter(|(_, component, field)| is_rep_notify(registry, *component, *field))
        .map(|(entity, component, field)| {
            let value = field_value(world, registry, entity, component, field);
            (entity, component, field, value)
        })
        .collect();
    for (entity, state) in &server_states {
        for (component, fields) in state {
            for (field, value) in fields.iter().enumerate() {
                let _ = registry.write(world, *entity, *component, field, value);
            }
        }
    }

    // Re-simulate the ticks since, replaying the commands sent for them.
    let behind = current.saturating_sub(tick);
    if behind > MAX_RESIMULATE_TICKS {
        if let Some(session) = world.resource_mut::<ClientSession>() {
            session.prediction_stats.snapped += 1;
            session.prediction.forget_before(current + 1);
        }
    } else {
        let entities: HashSet<Entity> = predicted.iter().map(|(e, _)| *e).collect();
        let step = world
            .resource::<FixedTime>()
            .map_or(1.0 / 60.0, FixedTime::step_secs);
        record_prediction(world, registry, tick);
        for t in tick + 1..=current {
            if let Some(session) = world.resource_mut::<ClientSession>() {
                session.replaying = session.sender.command(t).cloned();
            }
            if let Some(at) = world.resource_mut::<crate::gameplay::PredictionTick>() {
                at.0 = t;
            }
            world.resource_scope::<ScriptHost, _>(|world, host| {
                host.fixed_update_entities(world, step, &entities);
                // And the systems flagged `predicted` (Phase 26), over the same entities.
                host.fixed_update_systems_entities(world, &entities);
            });
            world.resource_scope::<Physics, _>(|world, physics| physics.step_fixed(world));
            if let Some(session) = world.resource_mut::<ClientSession>() {
                session.replaying = None;
                session.prediction_stats.resimulated_ticks += 1;
            }
            record_prediction(world, registry, t);
        }
    }

    // A correction that changed a notify-flagged value (the server's word, not something the
    // client predicted) announces it like any other replicated change.
    let changed: Vec<(Entity, usize, usize)> = flagged_before
        .into_iter()
        .filter(|(entity, component, field, before)| {
            *before != field_value(world, registry, *entity, *component, *field)
        })
        .map(|(entity, component, field, _)| (entity, component, field))
        .collect();
    notify_fields(world, registry, changed);

    // Hide the jump: keep showing the old place and fade towards the new one.
    let mut offsets = Vec::new();
    for (entity, old) in shown {
        if let Some(new) = world.get::<Transform>(entity) {
            offsets.push((
                entity,
                Smoothing::between(old.translation, old.rotation, new.translation, new.rotation),
            ));
        }
    }
    let session = world
        .resource_mut::<ClientSession>()
        .expect("checked above");
    for (entity, smoothing) in offsets {
        let entry = session
            .smoothing
            .entry(entity)
            .or_insert((smoothing, false));
        entry.0 = smoothing;
    }
}

/// Entities the client does not predict that carry effects it predicted (Phase 54b): once the
/// server's state for a tick at or after a prediction is in, that state answers it, whether
/// the server applied the effect or not. The server's attributes as of `tick` are laid over
/// the entity's (the snapshot holds them even when nothing changed, so a prediction the
/// server never applied is answered too), the predictions up to `tick` go, and the instant
/// ones predicted since are done again over it, so a predicted hit stays shown until the
/// server's word on it arrives.
fn settle_superseded_effects(
    world: &mut World,
    registry: &ReplicationRegistry,
    predicted: &HashSet<NetId>,
    tick: u64,
) {
    settle_superseded_abilities(world, registry, predicted, tick);
    let Some(component) = registry.index_of("GameplayAttributes") else {
        return;
    };
    let mut waiting: Vec<(Entity, NetId)> = world
        .query_ref::<(Entity, &NetId, &crate::gameplay::GameplayAttributes)>()
        .filter(|(_, id, state)| {
            !predicted.contains(id)
                && state
                    .effects
                    .predictions()
                    .iter()
                    .any(|(_, at)| *at <= tick)
        })
        .map(|(entity, id, _)| (entity, *id))
        .collect();
    waiting.sort_by_key(|(_, id)| *id);
    for (entity, id) in waiting {
        let fields: Option<Vec<PropertyValue>> = world
            .resource::<ClientSession>()
            .and_then(|session| session.snapshots.values(id))
            .and_then(|values| values.iter().find(|(c, _)| *c == component))
            .map(|(_, fields)| fields.clone());
        let Some(fields) = fields else {
            continue;
        };
        for (field, value) in fields.iter().enumerate() {
            let _ = registry.write(world, entity, component, field, value);
        }
        if let Some(state) = world.get_mut::<crate::gameplay::GameplayAttributes>(entity) {
            let crate::gameplay::GameplayAttributes {
                attributes,
                effects,
            } = state;
            effects.supersede_through(attributes, tick);
            effects.replay_after(attributes, tick);
        }
    }
}

/// Entities the client does not predict that carry abilities it predicted activating (Phase
/// 87b): the server's activation counts as of `tick` answer the activations predicted up to
/// it, kept where the server made them too and taken back where it did not. Their cost and
/// cooldown are effects, answered by [`settle_superseded_effects`].
fn settle_superseded_abilities(
    world: &mut World,
    registry: &ReplicationRegistry,
    predicted: &HashSet<NetId>,
    tick: u64,
) {
    let Some(component) = registry.index_of("GameplayAbilities") else {
        return;
    };
    let mut waiting: Vec<(Entity, NetId)> = world
        .query_ref::<(Entity, &NetId, &crate::abilities::GameplayAbilities)>()
        .filter(|(_, id, abilities)| {
            !predicted.contains(id) && abilities.0.predictions().iter().any(|(_, at)| *at <= tick)
        })
        .map(|(entity, id, _)| (entity, *id))
        .collect();
    waiting.sort_by_key(|(_, id)| *id);
    for (entity, id) in waiting {
        let counts = world
            .resource::<ClientSession>()
            .and_then(|session| session.snapshots.values(id))
            .and_then(|values| values.iter().find(|(c, _)| *c == component))
            .and_then(|(_, fields)| fields.first().cloned());
        let Some(counts) = counts else {
            continue;
        };
        let counts = match world.get::<crate::abilities::GameplayAbilities>(entity) {
            Some(abilities) => crate::replication::ability_counts(&abilities.0, &counts),
            None => continue,
        };
        crate::abilities::settle_superseded(world, entity, tick, &counts);
    }
}

/// Records the predicted entities' values (and, with `predict_world`, the physics world)
/// after `tick`.
fn record_prediction(world: &mut World, registry: &ReplicationRegistry, tick: u64) {
    let my_id = world
        .resource::<ClientSession>()
        .and_then(|s| s.session.client_id());
    let predicted = predicted_entities(world, my_id);
    let states: Vec<(NetId, EntityValues)> = predicted
        .iter()
        .map(|(entity, id)| (*id, gather_values(world, registry, *entity)))
        .collect();
    let snapshot = world
        .resource::<ClientSession>()
        .is_some_and(|s| s.predict_world)
        .then(|| crate::rollback::snapshot_simulation(world))
        .flatten();
    if let Some(session) = world.resource_mut::<ClientSession>() {
        session.prediction.record(tick, states);
        if let Some(snapshot) = snapshot {
            session.physics_history.record(tick, snapshot);
        }
    }
}

/// Post-update, after transforms: keeps a corrected entity where it was shown and fades
/// the difference away, through its render transform.
pub fn net_smooth(world: &mut impl WorldView) {
    let seconds = world.resource::<Time>().map_or(0.0, Time::delta_secs);
    // The session is held across the component pass, so the write-back at the end no longer
    // needs a second fetch — and there is no window where the two could disagree.
    world.with_resource_mut::<ClientSession, _>(|session, world| {
        if session.smoothing.is_empty() {
            return;
        }
        let mut entries: Vec<(Entity, Smoothing, bool)> = session
            .smoothing
            .iter()
            .map(|(e, (s, ours))| (*e, *s, *ours))
            .collect();
        let mut done = Vec::new();
        for (entity, smoothing, ours) in entries.iter_mut() {
            let Some(transform) = world.get::<Transform>(*entity).copied() else {
                done.push((*entity, *ours));
                continue;
            };
            if !smoothing.decay(seconds) {
                done.push((*entity, *ours));
                continue;
            }
            if world.get::<Parent>(*entity).is_some() {
                // Under a parent the render transform is the hierarchy's; leave it.
                done.push((*entity, false));
                continue;
            }
            let (translation, rotation) =
                smoothing.apply(transform.translation, transform.rotation);
            let had = world.get::<GlobalTransform>(*entity).is_some();
            // Adding the render override moves the entity between archetypes, so it is queued
            // and lands when the stage applies its commands — still inside `PostUpdate`, and
            // still before anything renders. Nothing between here and then reads
            // `GlobalTransform`: `net send` replicates ids, prefabs and registry values.
            world.commands().insert(
                *entity,
                GlobalTransform(Transform {
                    translation,
                    rotation,
                    scale: transform.scale,
                }),
            );
            if !had {
                *ours = true;
            }
        }
        for (entity, ours) in &done {
            if *ours {
                world.commands().remove::<GlobalTransform>(*entity);
            }
        }
        for (entity, _) in &done {
            session.smoothing.remove(entity);
        }
        for (entity, smoothing, ours) in entries {
            if let Some(entry) = session.smoothing.get_mut(&entity) {
                *entry = (smoothing, ours);
            }
        }
    });
}

/// What [`net_smooth`] touches. It only *reads* `GlobalTransform`: the override it computes is
/// queued, because adding or removing a component is structural.
pub fn net_smooth_access() -> SystemAccess {
    SystemAccess::new()
        .resource::<Time>()
        .resource_mut::<ClientSession>()
        .reads::<Transform>()
        .reads::<Parent>()
        .reads::<GlobalTransform>()
        .commands()
}

/// The pose in a Transform component's replicated values (rotation, scale, teleport,
/// translation).
fn pose_of(fields: &[PropertyValue]) -> Option<Pose> {
    match (fields.first()?, fields.get(1)?, fields.get(3)?) {
        (PropertyValue::Quat(r), PropertyValue::Vec3(s), PropertyValue::Vec3(t)) => Some(Pose {
            translation: Vec3::from_array(*t),
            rotation: Quat::from_array(*r).normalize(),
            scale: Vec3::from_array(*s),
        }),
        _ => None,
    }
}

/// Pre-update, after receiving: places every remote entity shown interpolated at the pose
/// its buffer gives for the render tick (two snapshot intervals plus the jitter behind the
/// server's clock), extrapolating a little past the newest pose and snapping on teleports.
pub fn net_interpolate(world: &mut World) {
    let Some(session) = world.resource::<ClientSession>() else {
        return;
    };
    let Some(render_tick) = session
        .remote_clock
        .as_ref()
        .and_then(RemoteClock::render_tick)
    else {
        return;
    };
    let max_extrapolation = session
        .remote_clock
        .as_ref()
        .map_or(0.0, RemoteClock::max_extrapolation_ticks);
    let Some(mut session) = world.remove_resource::<ClientSession>() else {
        return;
    };
    for (id, buffer) in session.interpolation.iter_mut() {
        let Some(entity) = world
            .resource::<NetEntityMap>()
            .and_then(|map| map.entity(world, *id))
        else {
            continue;
        };
        let Some((pose, how)) = buffer.sample(render_tick, max_extrapolation) else {
            continue;
        };
        if let Some(transform) = world.get_mut::<Transform>(entity) {
            transform.translation = pose.translation;
            transform.rotation = pose.rotation;
            transform.scale = pose.scale;
        }
        match how {
            Sampling::Interpolated => session.interpolation_stats.interpolated += 1,
            Sampling::Extrapolated => session.interpolation_stats.extrapolated += 1,
            Sampling::Held | Sampling::Early => session.interpolation_stats.held += 1,
        }
    }
    world.insert_resource(session);
}

/// Takes the server's word on who owns an entity, and predicts or stops predicting it.
fn apply_ownership(world: &mut World, ownership: Ownership, my_id: Option<PeerId>) {
    let Some(entity) = world
        .resource::<NetEntityMap>()
        .and_then(|map| map.entity(world, ownership.id))
    else {
        return;
    };
    if let Some(replicated) = world.get_mut::<Replicated>(entity) {
        replicated.owner = ownership.owner;
    }
    update_prediction_role(world, entity, my_id);
}

/// A predicted entity of ours simulates its own body; anything else is driven remotely.
fn update_prediction_role(world: &mut World, entity: Entity, my_id: Option<PeerId>) {
    let predicted = world.get::<Replicated>(entity).is_some_and(|r| {
        r.predict == Predict::Owner && my_id.is_some_and(|id| r.owner == Owner::Client(id))
    });
    if predicted {
        if let (Some(id), Some(session)) = (
            world.get::<NetId>(entity).copied(),
            world.resource_mut::<ClientSession>(),
        ) {
            session.interpolation.remove(&id);
        }
        if let Some(remote) = world.remove::<RemoteBody>(entity) {
            if let Some(body) = world.get_mut::<RigidBody>(entity) {
                body.0.kind = remote.kind;
            }
            if let Some(physics) = world.resource_mut::<Physics>() {
                physics.set_body_kind(entity, remote.kind);
            }
        }
    } else {
        drive_remotely(world, entity);
    }
}

/// Writes snapshot changes into the entities they name; unknown ids are skipped (their
/// spawn has not arrived, or they were never relevant).
fn apply_changes(world: &mut World, registry: &ReplicationRegistry, changes: &[FieldChange]) {
    // Properties marked `notify` whose value the changes altered, notified afterwards.
    let mut notify: Vec<(Entity, usize, usize)> = Vec::new();
    for change in changes {
        let Some(entity) = world
            .resource::<NetEntityMap>()
            .and_then(|map| map.entity(world, change.id))
        else {
            continue;
        };
        let flagged = registry
            .component(change.component)
            .and_then(|c| c.fields().get(change.field))
            .is_some_and(|f| f.meta.flags.contains(FieldFlags::REP_NOTIFY));
        let value_now = |world: &World| {
            registry
                .read(world, entity, change.component)
                .and_then(|values| values.get(change.field).cloned())
        };
        let before = if flagged { value_now(world) } else { None };
        if let Err(error) =
            registry.write(world, entity, change.component, change.field, &change.value)
        {
            ackee_core::log::debug!(id = change.id.0, %error, "replicated value not applied");
            continue;
        }
        if flagged
            && before != value_now(world)
            && !notify.contains(&(entity, change.component, change.field))
        {
            notify.push((entity, change.component, change.field));
        }
    }
    notify_fields(world, registry, notify);
}

/// Whether a replicated field calls its component's notify function when it changes.
fn is_rep_notify(registry: &ReplicationRegistry, component: usize, field: usize) -> bool {
    registry
        .component(component)
        .and_then(|c| c.fields().get(field))
        .is_some_and(|f| f.meta.flags.contains(FieldFlags::REP_NOTIFY))
}

fn field_value(
    world: &World,
    registry: &ReplicationRegistry,
    entity: Entity,
    component: usize,
    field: usize,
) -> Option<PropertyValue> {
    registry
        .read(world, entity, component)
        .and_then(|values| values.get(field).cloned())
}

/// Calls the notify functions of fields whose replicated value changed, in order.
fn notify_fields(
    world: &mut World,
    registry: &ReplicationRegistry,
    notify: Vec<(Entity, usize, usize)>,
) {
    if notify.is_empty() || world.resource::<ScriptHost>().is_none() {
        return;
    }
    world.resource_scope::<ScriptHost, _>(|world, host| {
        for (entity, component, field) in notify {
            let Some(component) = registry.component(component) else {
                continue;
            };
            let field = &component.fields()[field].name;
            if let Err(error) = host.notify_replicated(world, entity, component.name(), field) {
                ackee_core::log::warn!(%error, field, "replicated notify failed");
            }
        }
    });
}

/// Instantiates a spawned entity's prefab under the server's id.
fn spawn_dynamic(
    world: &mut World,
    registry: &ReplicationRegistry,
    spawn: &Spawn,
    changes: &[FieldChange],
    my_id: Option<PeerId>,
) -> bool {
    if world
        .resource::<NetEntityMap>()
        .is_some_and(|map| map.entity(world, spawn.id).is_some())
    {
        // Already here (a duplicate, or the same id as a level entity): just update it.
        apply_changes(world, registry, changes);
        return false;
    }
    let Some(root) = world.resource::<GameAssets>().map(|a| a.root.clone()) else {
        ackee_core::log::warn!("no game assets: cannot spawn a prefab from the server");
        return false;
    };
    let desc = EntityDesc {
        prefab: Some(spawn.prefab.clone()),
        ..Default::default()
    };
    let scene = SceneFile {
        entities: vec![desc],
        ..Default::default()
    };
    let resolved = match scene.resolve_prefabs(&root) {
        Ok(resolved) => resolved,
        Err(error) => {
            ackee_core::log::error!(%error, prefab = %spawn.prefab, "cannot spawn the server's prefab");
            return false;
        }
    };
    let entity = world.spawn();
    attach_entity_tree(world, entity, &resolved.entities[0], &root);
    finish_entity_refs(world);
    if world.resource::<NetEntityMap>().is_none() {
        world.insert_resource(NetEntityMap::default());
    }
    world
        .resource_mut::<NetEntityMap>()
        .expect("inserted above")
        .insert(spawn.id, entity);
    let _ = world.insert(entity, spawn.id);
    // The prefab's other parts have ids on the server this client cannot know: they get ids of
    // the client's own, so the ids the server allocates next stay free here for its spawns.
    for part in descendants(world, entity) {
        if world.has::<NetId>(part) {
            continue;
        }
        let map = world
            .resource_mut::<NetEntityMap>()
            .expect("inserted above");
        let id = map.allocate_local();
        map.insert(id, part);
        let _ = world.insert(part, id);
    }
    let mut replicated = world.get::<Replicated>(entity).cloned().unwrap_or_default();
    replicated.owner = spawn.owner;
    let _ = world.insert(entity, replicated);
    let _ = world.insert(entity, PrefabSource(spawn.prefab.clone()));
    let _ = world.insert(entity, Transform::default());
    update_prediction_role(world, entity, my_id);
    apply_changes(world, registry, changes);
    true
}

/// Every entity under `root`, children before grandchildren.
fn descendants(world: &World, root: Entity) -> Vec<Entity> {
    let mut found = vec![root];
    let mut next = 0;
    while next < found.len() {
        let parent = found[next];
        let mut children: Vec<Entity> = world
            .query_ref::<(Entity, &Parent)>()
            .filter(|(_, p)| p.0 == parent)
            .map(|(e, _)| e)
            .collect();
        children.sort_by_key(|e| e.to_bits());
        found.extend(children);
        next += 1;
    }
    found.remove(0);
    found
}

/// Removes an entity the server despawned.
fn despawn_dynamic(world: &mut World, id: NetId) -> bool {
    let Some(entity) = world
        .resource::<NetEntityMap>()
        .and_then(|map| map.entity(world, id))
    else {
        return false;
    };
    despawn_entity(world, entity);
    if let Some(map) = world.resource_mut::<NetEntityMap>() {
        map.remove(id);
    }
    true
}

fn client_send(world: &mut World) {
    if world.resource::<ClientSession>().is_none() {
        return;
    }
    ragdoll::discard_commands(world);
    let Some(mut session) = world.remove_resource::<ClientSession>() else {
        return;
    };
    // Voices and mutes (Phase 61c).
    crate::voice_chat::client_send(world, &mut session.session);
    // The anti-cheat service's messages (Phase 88e).
    anti_cheat::client_send(world, &mut session.session);
    world.insert_resource(session);
    let Some(session) = world.resource_mut::<ClientSession>() else {
        return;
    };
    if session.session.is_joined() && !session.travelling() {
        if let Some(tick) = session.snapshots.latest() {
            let ack = encode_ack(tick);
            if let Err(error) =
                session
                    .session
                    .transport_mut()
                    .send(PeerId::SERVER, Channel::Unreliable, &ack)
            {
                ackee_core::log::debug!(%error, "could not acknowledge a snapshot");
            }
        }
        if let Some(bytes) = session.sender.encode(&session.schema) {
            if let Err(error) =
                session
                    .session
                    .transport_mut()
                    .send(PeerId::SERVER, Channel::Unreliable, &bytes)
            {
                ackee_core::log::debug!(%error, "could not send input");
            } else {
                session.stats.inputs += 1;
            }
        }
    }
    session.session.flush();
}
