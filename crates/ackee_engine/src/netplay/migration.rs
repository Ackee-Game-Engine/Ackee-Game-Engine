//! Host migration for listen servers (Phase 61b).
//!
//! A listen server tells its clients who is playing: each client's id, the hash of its rejoin
//! token and where the transport reaches it (a relay id), as [`wire::MIGRATION`] whenever the
//! list changes. Each client already holds the server's last acknowledged full state: the
//! values of the newest snapshot it applied and acknowledged. When the host goes (its transport
//! says it left, as a host that quits does), the client with the lowest id, a rule every client
//! knows, becomes the host from that state: every replicated entity is put back to it (what the
//! client predicted ahead, or showed interpolated behind, is let go), the old host's entities
//! are given to a stand-in client ([`OLD_HOST`]) whose departure gameplay hears like any
//! other's, what this machine owned becomes the server's, and every other client's seat is
//! kept for it as if it had dropped (61a's seats, adopted by token hash). The others reconnect
//! to the new host, through the relay where they need one (at the address the plan gave), with
//! the tickets the old host gave them, and take their seats and their characters back.
//!
//! Voice mutes follow the players (Phase 61c): the old host's player is forgotten, the new
//! host's speaks as the host, the others are held under their stand-ins' ids until they are
//! back, and every machine tells the new host its whole mute set again.
//!
//! A host whose link only went quiet is not migrated from: a client cannot tell a host that
//! crashed from its own cut line, and two hosts would split the game, so a timeout rejoins
//! the old host as 61a does. What only the old server knew (values that are not replicated)
//! starts again from what the new host's machine had.

use super::*;

/// The old host, as a client that left: gameplay's `on_client_disconnected` hears this id
/// (the one under `ACKEE_NET_NO_OWNER`).
pub const OLD_HOST: PeerId = PeerId(u32::MAX as u64 - 1);
/// Seats adopted for the other clients are held by these stand-in peers, the client's old id
/// under this bit, so they cannot be mistaken for a connection's id.
const ADOPTED: u64 = 1 << 31;

/// Opens a server transport the other players can reach, for the client that becomes the
/// host: a relay server whose id the lobby is told, typically.
pub type HostAgain = Box<dyn FnMut() -> Result<Box<dyn Transport>, String> + Send + Sync>;
/// Connects to the client that became the host.
pub type JoinSuccessor =
    Box<dyn FnMut(Successor) -> Result<Box<dyn Transport>, String> + Send + Sync>;

/// The client taking over from a host that left, as the old host's plan named it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Successor {
    /// Its id under the old host.
    pub id: u64,
    /// Where the old host's transport reached it: its relay id, over a relay. `None` where
    /// the transport has no such address (the loopback, UDP).
    pub address: Option<u64>,
}

/// How a client carries on when its listen server's host leaves.
pub struct HostMigration {
    pub host: HostAgain,
    pub join: JoinSuccessor,
    /// The client that is taking over, once the host is gone; this machine, if it is.
    pub successor: Option<u64>,
    /// Where the successor is reached, as the plan said.
    successor_address: Option<u64>,
    /// Hosts this machine has seen leave and carried on from.
    pub migrations: u32,
}

impl std::fmt::Debug for HostMigration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostMigration")
            .field("successor", &self.successor)
            .field("successor_address", &self.successor_address)
            .field("migrations", &self.migrations)
            .finish_non_exhaustive()
    }
}

impl HostMigration {
    pub fn new(host: HostAgain, join: JoinSuccessor) -> Self {
        Self {
            host,
            join,
            successor: None,
            successor_address: None,
            migrations: 0,
        }
    }
}

/// One client in a listen server's plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PlannedSeat {
    pub id: u64,
    /// Its rejoin token's hash.
    pub hash: u64,
    /// Where the host's transport reaches it (its relay id); 0 for nowhere in particular.
    pub address: u64,
}

/// Bytes a seat takes in the plan.
pub(super) const SEAT_BYTES: usize = 24;

pub(super) fn encode_plan(plan: &[PlannedSeat]) -> Vec<u8> {
    let mut out = Vec::with_capacity(3 + SEAT_BYTES * plan.len());
    out.push(wire::MIGRATION);
    out.extend_from_slice(&(plan.len() as u16).to_le_bytes());
    for seat in plan {
        out.extend_from_slice(&seat.id.to_le_bytes());
        out.extend_from_slice(&seat.hash.to_le_bytes());
        out.extend_from_slice(&seat.address.to_le_bytes());
    }
    out
}

pub(super) fn decode_plan(bytes: &[u8]) -> Option<Vec<PlannedSeat>> {
    let (&kind, rest) = bytes.split_first()?;
    let (count, rest) = rest.split_first_chunk::<2>()?;
    if kind != wire::MIGRATION || rest.len() != SEAT_BYTES * usize::from(u16::from_le_bytes(*count))
    {
        return None;
    }
    let word = |bytes: &[u8]| u64::from_le_bytes(bytes.try_into().expect("eight bytes"));
    Some(
        rest.as_chunks::<SEAT_BYTES>()
            .0
            .iter()
            .map(|seat| PlannedSeat {
                id: word(&seat[..8]),
                hash: word(&seat[8..16]),
                address: word(&seat[16..]),
            })
            .collect(),
    )
}

/// On a listen server, as it sends: the clients' seats, whenever they change.
pub(super) fn send_plan(world: &World, session: &mut ServerSession) {
    if world.resource::<NetRole>().copied() != Some(NetRole::ListenServer) {
        return;
    }
    let plan: Vec<PlannedSeat> = session
        .session
        .seat_hashes()
        .into_iter()
        .map(|(peer, hash)| PlannedSeat {
            id: peer.0,
            hash,
            address: session.session.transport().peer_address(peer).unwrap_or(0),
        })
        .collect();
    if plan == session.migration_sent {
        return;
    }
    let bytes = encode_plan(&plan);
    for peer in session.session.clients() {
        send(&mut session.session, peer, Channel::ReliableOrdered, &bytes);
    }
    session.migration_sent = plan;
}

/// The client that takes over from a host that left: the lowest id.
pub(super) fn successor(plan: &[PlannedSeat]) -> Option<PlannedSeat> {
    plan.iter().min_by_key(|seat| seat.id).copied()
}

/// The stand-in peer that holds the seat of the client with `id` under the old host, until it
/// is back.
pub(super) fn adopted(id: u64) -> PeerId {
    PeerId(ADOPTED | (id & (ADOPTED - 1)))
}

/// On a client, as a plan arrives: a player whose seat the plan names under another id than
/// before (by the same token hash) is known by the new id here too, so this machine's mutes
/// and volumes stay theirs.
pub(super) fn follow_renames(world: &mut World, session: &mut ClientSession, plan: &[PlannedSeat]) {
    for seat in plan {
        let Some(old) = session.seat_ids.insert(seat.hash, seat.id) else {
            continue;
        };
        if old == seat.id {
            continue;
        }
        if let Some(voice) = world.resource_mut::<crate::voice_chat::VoiceChat>() {
            // Under the old id, or under its stand-in's after a migration.
            voice.renumber(old as u32, seat.id as u32);
            voice.renumber(adopted(old).0 as u32, seat.id as u32);
        }
    }
}

/// On a client whose host left: whether this machine takes over. If another does, the
/// client reconnects to it with its ticket.
pub(super) fn host_left(world: &mut World, session: &mut ClientSession) -> bool {
    let Some(ticket) = session.session.rejoin_ticket() else {
        return false;
    };
    let Some(next) = successor(&session.migration_plan) else {
        return false;
    };
    let Some(migration) = session.migration.as_mut() else {
        return false;
    };
    migration.successor = Some(next.id);
    migration.successor_address = (next.address != 0).then_some(next.address);
    let me = ticket.client_id;
    if let Some(voice) = world.resource_mut::<crate::voice_chat::VoiceChat>() {
        // The old host's player is gone, the successor's speaks as the host from now on, and
        // the others are known by their stand-ins' ids until they are back.
        voice.remap(|id| match u64::from(id) {
            0 => None,
            id if id == next.id => Some(crate::voice_chat::HOST_SPEAKER),
            id if id == me => None,
            id => Some(adopted(id).0 as u32),
        });
    }
    if next.id == me {
        return true;
    }
    if let Some(reconnect) = session.reconnect.as_mut() {
        reconnect.ticket = Some(ticket);
        reconnect.lost_for = Some(Duration::ZERO);
        reconnect.since_attempt = reconnect.every;
    }
    false
}

/// The connection to try next while reconnecting: to the successor, once there is one.
pub(super) fn connect(session: &mut ClientSession) -> Option<Result<Box<dyn Transport>, String>> {
    let migration = session.migration.as_mut()?;
    let id = migration.successor?;
    let address = migration.successor_address;
    Some((migration.join)(Successor { id, address }))
}

/// This client becomes the host, from the server's last acknowledged full state.
pub(super) fn promote(world: &mut World, mut session: ClientSession) {
    let Some(me) = session.session.rejoin_ticket().map(|t| t.client_id) else {
        return;
    };
    let plan = std::mem::take(&mut session.migration_plan);
    let Some(mut migration) = session.migration.take() else {
        return;
    };
    let transport = match (migration.host)() {
        Ok(transport) => transport,
        Err(error) => {
            ackee_core::log::error!(%error, "cannot take over as the host");
            world.insert_resource(session);
            return;
        }
    };
    ackee_core::log::info!(client = me, "the host left; taking over");
    restore_acknowledged_state(world, &session);
    let spawned: Vec<NetId> = session.dynamic.iter().copied().collect();
    // The client side ends as `stop` ends it, without saying goodbye to a host that is gone.
    restore_bodies(world);
    if let Some(fixed) = world.resource_mut::<FixedTime>() {
        fixed.set_rate(1.0);
    }
    for (entity, (_, ours)) in session.smoothing.drain() {
        if ours {
            world.remove::<GlobalTransform>(entity);
        }
    }
    world.remove_resource::<ackee_net::LocalClient>();
    // A client that needed a credential to join takes tokens as the host it succeeds did
    // (Phase 69c); the others' adopted seats are taken back with their rejoin tokens either way.
    let admission = match session.credential {
        ackee_net::Credential::None => ackee_net::Admission::Open,
        _ => super::security::network_admission(world, "the successor's"),
    };
    let scene_count = session.scene_count();
    drop(session);
    if let Err(error) = super::start_server_with(world, transport, NetRole::ListenServer, admission)
    {
        ackee_core::log::error!(%error, "cannot take over as the host");
        return;
    }
    migration.migrations += 1;

    // The old host's entities are a departed client's: gameplay decides what goes with it.
    set_owners(world, Owner::Server, Owner::Client(OLD_HOST));
    if world.resource::<ScriptHost>().is_some() {
        world.resource_scope::<ScriptHost, _>(|world, host| {
            host.client_disconnected(world, OLD_HOST.0 as u32);
        });
    }
    // What it leaves is the server's, and so is what this machine played.
    set_owners(world, Owner::Client(OLD_HOST), Owner::Server);
    set_owners(world, Owner::Client(PeerId(me)), Owner::Server);
    // Every other client's seat waits for it.
    let mut session = world
        .remove_resource::<ServerSession>()
        .expect("started above");
    // The others are in the scene the old host took them to, and need not load it again.
    session.travel.count = scene_count;
    for seat in plan.iter().filter(|seat| seat.id != me) {
        let placeholder = adopted(seat.id);
        session.session.adopt_seat(seat.id, seat.hash, placeholder);
        session.adopted.insert(placeholder, PeerId(seat.id));
        // Gameplay here knows them, as the old host's did.
        session.travel.introduce(placeholder);
        set_owners(
            world,
            Owner::Client(PeerId(seat.id)),
            Owner::Client(placeholder),
        );
    }
    // The entities the old host spawned are this one's to send to whoever joins.
    let map = world
        .resource::<NetEntityMap>()
        .cloned()
        .unwrap_or_default();
    for id in spawned {
        let Some(entity) = map.entity(world, id) else {
            continue;
        };
        let (Some(prefab), Some(replicated)) = (
            world.get::<PrefabSource>(entity),
            world.get::<Replicated>(entity),
        ) else {
            continue;
        };
        session.level.remove(&id);
        session.dynamic.insert(
            id,
            DynamicEntity {
                entity,
                prefab: prefab.0.clone(),
                owner: replicated.owner,
            },
        );
    }
    for (_, id, replicated) in world.query_ref::<(Entity, &NetId, &Replicated)>() {
        if replicated.owner != Owner::Server {
            session.owners.insert(*id, replicated.owner);
        }
    }
    session.migration = Some(migration);
    world.insert_resource(session);
    if let Some(events) = world.resource_mut::<ConnectionEvents>() {
        events.became_host = true;
    }
    // This machine's mutes, now the host's, go into the new server's routing.
    if let Some(voice) = world.resource_mut::<crate::voice_chat::VoiceChat>() {
        voice.clear_renames();
        voice.resend_mutes();
    }
}

/// Puts every replicated entity this client holds back to the server's last acknowledged full
/// state: the values of the newest snapshot it applied, which is the one it acknowledged.
/// What the client predicted ahead of that, or showed interpolated behind it, is let go, so
/// the new host starts from a state the old one had.
fn restore_acknowledged_state(world: &mut World, session: &ClientSession) {
    let Some(registry) = world.remove_resource::<ReplicationRegistry>() else {
        return;
    };
    let map = world
        .resource::<NetEntityMap>()
        .cloned()
        .unwrap_or_default();
    let mut states: Vec<(NetId, Entity, EntityValues)> = map
        .iter()
        .filter_map(|(id, entity)| Some((id, entity, session.snapshots.values(id)?.clone())))
        .collect();
    states.sort_by_key(|(id, _, _)| *id);
    for (_, entity, state) in &states {
        if !world.is_alive(*entity) {
            continue;
        }
        for (component, fields) in state {
            for (field, value) in fields.iter().enumerate() {
                let _ = registry.write(world, *entity, *component, field, value);
            }
        }
    }
    ackee_core::log::debug!(
        entities = states.len(),
        tick = ?session.server_tick,
        "promoting from the last acknowledged state"
    );
    world.insert_resource(registry);
}

fn set_owners(world: &mut World, from: Owner, to: Owner) {
    for (_, replicated) in world.query::<(Entity, &mut Replicated)>() {
        if replicated.owner == from {
            replicated.owner = to;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_round_trips_and_names_the_lowest_id() {
        let seat = |id, address| PlannedSeat {
            id,
            hash: id * 10,
            address,
        };
        let plan = vec![seat(7, 0), seat(3, 76_561_197_960_265_731), seat(9, 2)];
        let bytes = encode_plan(&plan);
        assert_eq!(decode_plan(&bytes), Some(plan.clone()));
        assert_eq!(successor(&plan), Some(plan[1]));
        assert_eq!(successor(&[]), None);
        assert_eq!(decode_plan(&bytes[..bytes.len() - 1]), None);
        assert!(wire::acceptable_from_server(&bytes));
        assert_eq!(adopted(3), PeerId((1 << 31) | 3));
    }
}
