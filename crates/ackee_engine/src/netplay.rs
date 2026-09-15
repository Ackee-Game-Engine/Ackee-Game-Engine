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
//!   [`ReplicationRegistry`], and acknowledges the newest snapshot tick.
//!
//! Level entities need no spawn message: both sides derive their network ids from the
//! scene. A dynamic entity must come from a prefab ([`PrefabSource`]), so a client can
//! instantiate the same thing.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use ackee_core::FixedTime;
use ackee_core::Time;
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_net::input::decode_input;
use ackee_net::session::ClientState;
use ackee_net::snapshot::{
    Despawn, FieldChange, ReplicatedEntity, SnapshotClient, Snapshotter, Spawn, decode_ack,
    encode_ack,
};
use ackee_net::{
    Channel, NetClient, NetConfig, NetEntityMap, NetId, NetRole, NetServer, Owner, PeerId,
    Replicated, ReplicationRegistry, SessionEvent, Transport, wire,
};
use ackee_net::{
    ClientClock, InputAck, InputBuffer, InputCommand, InputSchema, InputSender, LocalView,
};
use ackee_physics::{Physics, RigidBody};
use ackee_platform::{Input, InputMap};
use ackee_scene::format::{BodyKind, EntityDesc, SceneFile};
use ackee_scene::hierarchy::world_transform;
use ackee_scene::{PrefabSource, Transform};
use ackee_script_host::{EntityInputSource, ScriptHost};

use crate::game::{GameAssets, attach_entity_tree, despawn_entity, finish_entity_refs};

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
}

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
    pub stats: SessionStats,
}

impl ServerSession {
    /// Whether `id` is a level entity (present when the server started).
    pub fn is_level_entity(&self, id: NetId) -> bool {
        self.level.contains(&id)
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
    /// The fixed step from the settings; the clock scales it by up to 5%.
    base_step: Duration,
    pub stats: SessionStats,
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
            return if mine { None } else { Some(None) };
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
/// part of the level.
pub fn start_server(
    world: &mut World,
    transport: impl Transport + 'static,
    role: NetRole,
) -> Result<(), String> {
    if !role.is_server() {
        return Err(format!("{role} is not a server role"));
    }
    if world.resource::<ServerSession>().is_some() || world.resource::<ClientSession>().is_some() {
        return Err("a session is already running".into());
    }
    let config = world.resource::<NetConfig>().cloned().unwrap_or_default();
    let schema_hash = world
        .resource::<ReplicationRegistry>()
        .ok_or("no replication registry (start the game plugin first)")?
        .schema_hash();
    // The level's entities may not have ids yet (the game assigns them in its first frame).
    ackee_net::assign_net_ids(world);
    let level: HashSet<NetId> = world
        .resource::<NetEntityMap>()
        .map(|map| map.iter().map(|(id, _)| id).collect())
        .unwrap_or_default();
    let schema = input_schema(world);
    world.insert_resource(ServerSession {
        session: NetServer::new(transport, config, schema_hash ^ schema.hash()),
        snapshots: Snapshotter::new(),
        level,
        dynamic: HashMap::new(),
        last_snapshot_tick: None,
        unspawnable: HashSet::new(),
        inputs: HashMap::new(),
        schema,
        stats: SessionStats::default(),
    });
    world.insert_resource(role);
    set_input_source(world, true);
    Ok(())
}

/// Connects the current world to a server over `transport`. The level must be loaded (the
/// same one the server runs), so level entities line up by id.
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
    world.insert_resource(ClientSession {
        session: NetClient::new(transport, schema_hash ^ schema.hash()),
        snapshots: SnapshotClient::new(),
        server_tick: None,
        dynamic: HashSet::new(),
        sender: InputSender::new(),
        clock: None,
        schema,
        base_step,
        stats: SessionStats::default(),
    });
    world.insert_resource(NetRole::Client);
    set_input_source(world, true);
    Ok(())
}

/// Ends whichever session runs and goes back to standalone play. Entities the server
/// spawned on a client stay as they are.
pub fn stop(world: &mut World) {
    if let Some(mut session) = world.remove_resource::<ServerSession>() {
        for peer in session.session.clients() {
            session.session.disconnect(peer);
        }
        session.session.flush();
    }
    if let Some(mut session) = world.remove_resource::<ClientSession>() {
        session.session.disconnect();
        session.session.flush();
        restore_bodies(world);
        if let Some(fixed) = world.resource_mut::<FixedTime>() {
            fixed.set_step(session.base_step);
        }
    }
    set_input_source(world, false);
    world.insert_resource(NetRole::Standalone);
}

fn frame_delta(world: &World) -> Duration {
    world.resource::<Time>().map_or(Duration::ZERO, Time::delta)
}

/// Pre-update: reads the network. A server admits clients and takes their
/// acknowledgements; a client applies spawns, despawns and snapshots.
pub fn net_receive(world: &mut World) {
    server_receive(world);
    client_receive(world);
}

/// Fixed update, before scripts: a client builds this tick's command from the networked
/// actions, axes and its view; a server picks each client's command for the tick it is
/// about to simulate (repeating the last one when the client's is missing).
pub fn net_input(world: &mut World) {
    if let Some(session) = world.resource_mut::<ServerSession>() {
        let next = session.session.tick() + 1;
        for buffer in session.inputs.values_mut() {
            buffer.advance(next);
        }
        return;
    }
    let Some(mut session) = world.remove_resource::<ClientSession>() else {
        return;
    };
    if let Some(clock) = session.clock.as_mut()
        && session.session.is_joined()
    {
        let tick = clock.advance();
        let mut command = InputCommand::empty(tick, &session.schema);
        if let (Some(map), Some(input)) = (world.resource::<InputMap>(), world.resource::<Input>())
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
        session.sender.push(command);
    }
    world.insert_resource(session);
}

/// Fixed update, after physics: a server counts the tick.
pub fn net_tick(world: &mut World) {
    if let Some(session) = world.resource_mut::<ServerSession>() {
        session.session.advance_tick();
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
    session.session.update(delta);
    let mut joined = Vec::new();
    while let Some(event) = session.session.poll_event() {
        match event {
            SessionEvent::Joined(peer) => {
                session.snapshots.add_client(peer);
                session.inputs.insert(peer, InputBuffer::new());
                joined.push(peer);
            }
            SessionEvent::Left { peer, reason } => {
                ackee_core::log::info!(%peer, %reason, "client left");
                session.snapshots.remove_client(peer);
                session.inputs.remove(&peer);
            }
            SessionEvent::Refused { peer, refusal } => {
                ackee_core::log::warn!(%peer, %refusal, "client refused");
            }
        }
    }
    // A new client needs every dynamic entity that exists now.
    if !joined.is_empty()
        && let Some(registry) = world.resource::<ReplicationRegistry>()
    {
        let tick = session.session.tick();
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
            let bytes = spawn.encode(registry, world);
            for &peer in &joined {
                send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
                session.stats.spawns += 1;
            }
        }
    }
    for peer in session.session.clients() {
        while let Some(bytes) = session
            .session
            .transport_mut()
            .receive(peer, Channel::Unreliable)
        {
            match wire::kind(&bytes) {
                Some(wire::ACK) => {
                    if let Some(tick) = decode_ack(&bytes) {
                        session.snapshots.ack(peer, tick);
                    }
                }
                Some(wire::INPUT) => match decode_input(&bytes, &session.schema) {
                    Some(Ok(commands)) => {
                        session.stats.inputs += 1;
                        if let Some(buffer) = session.inputs.get_mut(&peer) {
                            buffer.receive(commands);
                        }
                    }
                    Some(Err(error)) => {
                        ackee_core::log::debug!(%peer, %error, "bad input message");
                    }
                    None => {}
                },
                _ => {}
            }
        }
    }
    world.insert_resource(session);
}

fn send(session: &mut NetServer, peer: PeerId, channel: Channel, bytes: &[u8]) {
    if let Err(error) = session.transport_mut().send(peer, channel, bytes) {
        ackee_core::log::warn!(%peer, %error, "could not send to client");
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

/// Every replicated entity with its position and values.
fn gather_entities(world: &World, registry: &ReplicationRegistry) -> Vec<ReplicatedEntity> {
    let mut entities: Vec<ReplicatedEntity> = world
        .query_ref::<(Entity, &NetId, &Replicated)>()
        .map(|(entity, id, replicated)| ReplicatedEntity {
            id: *id,
            position: world_transform(world, entity).map_or(Vec3::ZERO, |t| t.translation),
            replicated: replicated.clone(),
            values: gather_values(world, registry, entity),
        })
        .collect();
    entities.sort_by_key(|e| e.id);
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
        if session.level.contains(id) || session.dynamic.contains_key(id) {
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
    }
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
            send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
            session.stats.spawns += 1;
        }
    }

    // Snapshots on the interval.
    let interval = u64::from(session.session.config().ticks_per_snapshot());
    let due = session
        .last_snapshot_tick
        .is_none_or(|last| tick.saturating_sub(last) >= interval);
    if due && !clients.is_empty() {
        let entities = gather_entities(world, registry);
        session.snapshots.begin(&entities);
        for peer in clients {
            let view = view_of(peer, &entities);
            let built = session
                .snapshots
                .build(peer, tick, view, &entities, registry, world);
            session.stats.snapshots += 1;
            session.stats.snapshot_bytes += built.bytes.len() as u64;
            send(
                &mut session.session,
                peer,
                Channel::UnreliableSequenced,
                &built.bytes,
            );
        }
        session.last_snapshot_tick = Some(tick);
    }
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

fn client_receive(world: &mut World) {
    let Some(mut session) = world.remove_resource::<ClientSession>() else {
        return;
    };
    let delta = frame_delta(world);
    session.session.update(delta);
    while let Some(event) = session.session.poll_event() {
        match event {
            SessionEvent::Joined(_) => {
                ackee_core::log::info!("joined the server");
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
            }
            SessionEvent::Left { reason, .. } => {
                ackee_core::log::info!(%reason, "left the server");
            }
            SessionEvent::Refused { refusal, .. } => {
                ackee_core::log::warn!(%refusal, "the server refused us");
            }
        }
    }
    if !session.session.is_joined() {
        world.insert_resource(session);
        return;
    }
    let Some(registry) = world.remove_resource::<ReplicationRegistry>() else {
        world.insert_resource(session);
        return;
    };

    // Reliable: spawns and despawns, in order.
    enum Reliable {
        Spawn(Spawn, Vec<FieldChange>),
        Despawn(Despawn),
    }
    let mut reliable = Vec::new();
    while let Some(bytes) = session
        .session
        .transport_mut()
        .receive(PeerId::SERVER, Channel::ReliableOrdered)
    {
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
            _ => {}
        }
    }
    for message in reliable {
        match message {
            Reliable::Spawn(spawn, changes) => {
                if spawn_dynamic(world, &registry, &spawn, &changes) {
                    session.dynamic.insert(spawn.id);
                    session.stats.spawns += 1;
                }
            }
            Reliable::Despawn(despawn) => {
                if despawn_dynamic(world, despawn.id) {
                    session.dynamic.remove(&despawn.id);
                    session.stats.despawns += 1;
                }
            }
        }
    }

    // Unreliable: the server's word on our input timing.
    while let Some(bytes) = session
        .session
        .transport_mut()
        .receive(PeerId::SERVER, Channel::Unreliable)
    {
        if let Some(ack) = InputAck::decode(&bytes)
            && let Some(clock) = session.clock.as_mut()
        {
            clock.feedback(ack);
            session.stats.input_acks += 1;
            if let Some(fixed) = world.resource_mut::<FixedTime>() {
                fixed.set_step(session.base_step.div_f32(clock.rate()));
            }
        }
    }

    // Unreliable sequenced: snapshots, newest last.
    while let Some(bytes) = session
        .session
        .transport_mut()
        .receive(PeerId::SERVER, Channel::UnreliableSequenced)
    {
        if wire::kind(&bytes) != Some(wire::SNAPSHOT) {
            continue;
        }
        match session.snapshots.decode(&bytes, &registry, world) {
            Ok(update) => {
                apply_changes(world, &registry, &update.changes);
                session.server_tick = Some(update.tick);
                session.stats.snapshots += 1;
                session.stats.snapshot_bytes += bytes.len() as u64;
            }
            Err(error) => {
                session.stats.rejected += 1;
                ackee_core::log::debug!(%error, "snapshot not applied");
            }
        }
    }
    world.insert_resource(registry);
    world.insert_resource(session);
}

/// Writes snapshot changes into the entities they name; unknown ids are skipped (their
/// spawn has not arrived, or they were never relevant).
fn apply_changes(world: &mut World, registry: &ReplicationRegistry, changes: &[FieldChange]) {
    for change in changes {
        let Some(entity) = world
            .resource::<NetEntityMap>()
            .and_then(|map| map.entity(world, change.id))
        else {
            continue;
        };
        if let Err(error) =
            registry.write(world, entity, change.component, change.field, &change.value)
        {
            ackee_core::log::debug!(id = change.id.0, %error, "replicated value not applied");
        }
    }
}

/// Instantiates a spawned entity's prefab under the server's id.
fn spawn_dynamic(
    world: &mut World,
    registry: &ReplicationRegistry,
    spawn: &Spawn,
    changes: &[FieldChange],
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
    let mut replicated = world.get::<Replicated>(entity).cloned().unwrap_or_default();
    replicated.owner = spawn.owner;
    let _ = world.insert(entity, replicated);
    let _ = world.insert(entity, PrefabSource(spawn.prefab.clone()));
    let _ = world.insert(entity, Transform::default());
    drive_remotely(world, entity);
    apply_changes(world, registry, changes);
    true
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
    let Some(session) = world.resource_mut::<ClientSession>() else {
        return;
    };
    if session.session.is_joined() {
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
