//! Host migration for listen servers (Phase 61b).
//!
//! A listen server tells its clients who is playing: each client's id and the hash of its
//! rejoin token ([`wire::MIGRATION`], whenever the list changes). Each client already holds the
//! world as the server last sent it. When the host goes (its transport says it left, as a host
//! that quits does), the client with the lowest id, a rule every client knows, becomes the
//! host from the world it holds: the old host's entities are given to a stand-in client
//! ([`OLD_HOST`]) whose departure gameplay hears like any other's, what this machine owned
//! becomes the server's, and every other client's seat is kept for it as if it had dropped
//! (61a's seats, adopted by token hash). The others reconnect to the new host, through the
//! relay where they need one, with the tickets the old host gave them, and take their seats
//! and their characters back.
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
/// Connects to the client that became the host, named by its id under the old one.
pub type JoinSuccessor = Box<dyn FnMut(u64) -> Result<Box<dyn Transport>, String> + Send + Sync>;

/// How a client carries on when its listen server's host leaves.
pub struct HostMigration {
    pub host: HostAgain,
    pub join: JoinSuccessor,
    /// The client that is taking over, once the host is gone; this machine, if it is.
    pub successor: Option<u64>,
    /// Hosts this machine has seen leave and carried on from.
    pub migrations: u32,
}

impl std::fmt::Debug for HostMigration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostMigration")
            .field("successor", &self.successor)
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
            migrations: 0,
        }
    }
}

pub(super) fn encode_plan(plan: &[(u64, u64)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(3 + 16 * plan.len());
    out.push(wire::MIGRATION);
    out.extend_from_slice(&(plan.len() as u16).to_le_bytes());
    for (id, hash) in plan {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&hash.to_le_bytes());
    }
    out
}

pub(super) fn decode_plan(bytes: &[u8]) -> Option<Vec<(u64, u64)>> {
    let (&kind, rest) = bytes.split_first()?;
    let (count, mut rest) = rest.split_first_chunk::<2>()?;
    if kind != wire::MIGRATION || rest.len() != 16 * usize::from(u16::from_le_bytes(*count)) {
        return None;
    }
    let mut plan = Vec::new();
    while let Some((id, more)) = rest.split_first_chunk::<8>() {
        let (hash, more) = more.split_first_chunk::<8>()?;
        plan.push((u64::from_le_bytes(*id), u64::from_le_bytes(*hash)));
        rest = more;
    }
    Some(plan)
}

/// On a listen server, as it sends: the clients' seats, whenever they change.
pub(super) fn send_plan(world: &World, session: &mut ServerSession) {
    if world.resource::<NetRole>().copied() != Some(NetRole::ListenServer) {
        return;
    }
    let plan: Vec<(u64, u64)> = session
        .session
        .seat_hashes()
        .into_iter()
        .map(|(peer, hash)| (peer.0, hash))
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
pub(super) fn successor(plan: &[(u64, u64)]) -> Option<u64> {
    plan.iter().map(|(id, _)| *id).min()
}

/// On a client whose host left: whether this machine takes over. If another does, the
/// client reconnects to it with its ticket.
pub(super) fn host_left(session: &mut ClientSession) -> bool {
    let Some(ticket) = session.session.rejoin_ticket() else {
        return false;
    };
    let Some(next) = successor(&session.migration_plan) else {
        return false;
    };
    let Some(migration) = session.migration.as_mut() else {
        return false;
    };
    migration.successor = Some(next);
    if next == ticket.client_id {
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
    let next = migration.successor?;
    Some((migration.join)(next))
}

/// This client becomes the host, from the world it holds.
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
    drop(session);
    if let Err(error) = start_server(world, transport, NetRole::ListenServer) {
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
    for &(id, hash) in plan.iter().filter(|(id, _)| *id != me) {
        let placeholder = PeerId(ADOPTED | (id & (ADOPTED - 1)));
        session.session.adopt_seat(id, hash, placeholder);
        set_owners(world, Owner::Client(PeerId(id)), Owner::Client(placeholder));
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
        let plan = vec![(7, 70), (3, 30), (9, 90)];
        let bytes = encode_plan(&plan);
        assert_eq!(decode_plan(&bytes), Some(plan.clone()));
        assert_eq!(successor(&plan), Some(3));
        assert_eq!(successor(&[]), None);
        assert_eq!(decode_plan(&bytes[..bytes.len() - 1]), None);
        assert!(wire::acceptable_from_server(&bytes));
    }
}
