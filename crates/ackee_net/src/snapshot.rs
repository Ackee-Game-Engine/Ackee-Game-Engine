//! Snapshots: the server's replicated state, sent to each client as deltas against the last
//! snapshot that client acknowledged.
//!
//! Every snapshot interval the server gathers each replicated entity's values (through the
//! [`ReplicationRegistry`]) and, for every client:
//! 1. decides which entities are *relevant* (a [`SpatialGrid`] of 32 m cells narrows the
//!    `Distance` ones, with hysteresis so entities do not flicker at the edge);
//! 2. compares them with the baseline (the last snapshot the client acknowledged), so an
//!    unchanged entity costs two bits and a changed one only its dirty fields;
//! 3. shares a per-packet byte budget out by a priority accumulator: every relevant entity
//!    with changes gains its priority each snapshot, the highest go first, and those that
//!    fit are reset. Entities left out are marked unchanged, so the delta stays consistent
//!    and they gain priority for the next packet.
//!
//! Both sides keep a ring of the last [`RING`] snapshot records (the state the client knows
//! after applying each one) so deltas can refer to them by tick. A client acknowledges the
//! newest tick it applied ([`encode_ack`]); a server without an acknowledged baseline in its
//! ring sends everything in full.
//!
//! Spawns and despawns of entities that were not in the level travel on the reliable
//! ordered channel ([`Spawn`], [`Despawn`]), stamped with their tick.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_reflect::binary::{BitReader, BitWriter, DecodeError};

use crate::ids::NetId;
use crate::registry::{FieldCondition, ReplicationRegistry};
use crate::replicated::{Owner, Relevancy, Replicated};
use crate::transport::PeerId;
use crate::wire;

/// Snapshot records each side keeps to serve as delta baselines.
pub const RING: usize = 32;
/// The oldest acknowledged baseline (in snapshots) a server still deltas against; older
/// ones get a full snapshot, so a client whose ring moved on never meets an unknown tick.
pub const MAX_BASELINE_AGE: u64 = 16;
/// Message bytes a snapshot fills before entities wait for the next one.
pub const SNAPSHOT_BUDGET_BYTES: usize = 1100;
/// The relevancy grid's cell size in metres.
pub const CELL_SIZE: f32 = 32.0;
/// How far beyond its distance an entity stays relevant once it was, in metres.
pub const HYSTERESIS: f32 = 8.0;

/// One entity's replicated values: registry component index and its field values, sorted
/// by component index.
pub type EntityValues = Vec<(usize, Vec<PropertyValue>)>;

/// The world origin a far session's positions are relative to (Phase 55c): how many times
/// the server's world has moved, where its origin is in absolute metres, and the first tick
/// simulated there. A snapshot of a session whose origin has moved carries it
/// ([`wire::SNAPSHOT_FAR`]); one whose origin never moved carries none and is written as it
/// always was.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OriginStamp {
    pub epoch: u64,
    pub offset: [f64; 3],
    pub since: u64,
}

impl OriginStamp {
    /// The session's origin before it ever moved.
    pub const START: Self = Self {
        epoch: 0,
        offset: [0.0; 3],
        since: 0,
    };

    fn write(&self, writer: &mut BitWriter) {
        writer.write_varint(self.epoch);
        for axis in self.offset {
            writer.write_f64(axis);
        }
        writer.write_varint(self.since);
    }

    fn read(reader: &mut BitReader<'_>) -> Result<Self, DecodeError> {
        let epoch = reader.read_varint()?;
        let mut offset = [0.0; 3];
        for axis in &mut offset {
            *axis = reader.read_f64()?;
            if !axis.is_finite() {
                return Err(DecodeError::Invalid("an origin is not a number"));
            }
        }
        let since = reader.read_varint()?;
        Ok(Self {
            epoch,
            offset,
            since,
        })
    }

    /// The move from `from` to here, as the world sees it: what `shift_world` takes.
    pub fn delta_from(&self, from: &OriginStamp) -> [f32; 3] {
        std::array::from_fn(|i| (self.offset[i] - from.offset[i]) as f32)
    }
}

/// Per component: its index and one flag per field that differs from the baseline.
type DirtyFields = Vec<(usize, Vec<bool>)>;

/// What the server knows about a replicated entity when it builds snapshots.
#[derive(Debug, Clone)]
pub struct ReplicatedEntity {
    pub id: NetId,
    /// World position, for distance relevancy.
    pub position: Vec3,
    pub replicated: Replicated,
    pub values: EntityValues,
    /// The replication groups it is in, as a mask (Phase 88c, [`crate::NetGroups`]): 0 is
    /// none, and it goes to every client its relevancy picks; otherwise only to clients that
    /// see one of its groups, and to its owner.
    pub groups: u64,
    /// While it is dormant (Phase 88c, [`crate::Dormant`]), the epoch of the values it froze
    /// at: once a client holds those, its snapshots skip it without comparing.
    pub dormant: Option<u32>,
}

impl ReplicatedEntity {
    /// An entity in no group and awake.
    pub fn new(id: NetId, position: Vec3, replicated: Replicated, values: EntityValues) -> Self {
        Self {
            id,
            position,
            replicated,
            values,
            groups: 0,
            dormant: None,
        }
    }
}

/// Buckets entities by 32 m cells so distance relevancy looks at a few cells, not at
/// every entity.
#[derive(Debug, Default)]
pub struct SpatialGrid {
    cells: HashMap<[i32; 3], Vec<usize>>,
}

impl SpatialGrid {
    fn cell(position: Vec3) -> [i32; 3] {
        let c = (position / CELL_SIZE).floor();
        [c.x as i32, c.y as i32, c.z as i32]
    }

    /// Rebuilds the grid from `entities` (indices into it are what queries return).
    pub fn rebuild(&mut self, entities: &[ReplicatedEntity]) {
        self.cells.clear();
        for (index, entity) in entities.iter().enumerate() {
            self.cells
                .entry(Self::cell(entity.position))
                .or_default()
                .push(index);
        }
    }

    /// Indices of entities in cells within `radius` of `center` (a superset of those within
    /// the distance; callers check exact distances).
    pub fn near(&self, center: Vec3, radius: f32) -> Vec<usize> {
        let reach = (radius / CELL_SIZE).ceil() as i32;
        let [cx, cy, cz] = Self::cell(center);
        let mut found = Vec::new();
        for x in cx - reach..=cx + reach {
            for y in cy - reach..=cy + reach {
                for z in cz - reach..=cz + reach {
                    if let Some(indices) = self.cells.get(&[x, y, z]) {
                        found.extend_from_slice(indices);
                    }
                }
            }
        }
        found
    }
}

/// The state a client knows after applying one snapshot: every entity it holds and the
/// values it has for them. Values are shared between records (and, on a server, between
/// clients) where they are the same (Phase 88c).
#[derive(Debug, Clone, Default)]
pub struct SnapshotRecord {
    pub tick: u64,
    /// In the order the entities were listed, which the next delta relies on.
    entities: Vec<(NetId, Arc<EntityValues>)>,
    /// Each id with its first place in `entities`, sorted by id.
    index: Vec<(NetId, u32)>,
}

impl SnapshotRecord {
    fn new(tick: u64) -> Self {
        Self {
            tick,
            ..Self::default()
        }
    }

    fn push(&mut self, id: NetId, values: Arc<EntityValues>) {
        self.entities.push((id, values));
    }

    /// Indexes the entities once the record is complete.
    fn seal(&mut self) {
        self.index = self
            .entities
            .iter()
            .enumerate()
            .map(|(i, (id, _))| (*id, i as u32))
            .collect();
        // Stable: of an id listed twice (only a malformed message does that), the first.
        self.index.sort_by_key(|(id, _)| *id);
    }

    /// Every entity and its values, in the order they were listed.
    pub fn entities(&self) -> impl Iterator<Item = (NetId, &EntityValues)> + '_ {
        self.entities.iter().map(|(id, values)| (*id, &**values))
    }

    fn index_of(&self, id: NetId) -> Option<usize> {
        let at = self.index.partition_point(|(e, _)| *e < id);
        self.index
            .get(at)
            .filter(|(e, _)| *e == id)
            .map(|(_, i)| *i as usize)
    }

    fn values_of(&self, id: NetId) -> Option<&Arc<EntityValues>> {
        self.index_of(id).map(|i| &self.entities[i].1)
    }

    fn shift_positions(&mut self, registry: &ReplicationRegistry, delta: [f32; 3]) {
        for (_, values) in &mut self.entities {
            registry.shift_positions(Arc::make_mut(values).as_mut_slice(), delta);
        }
    }
}

/// Hashes network ids by multiplication: the snapshot pass looks ids up a few times per
/// entity per client, and nothing it sends depends on a map's order.
#[derive(Debug, Default, Clone, Copy)]
struct IdHasher(u64);

const ID_HASH_MULTIPLIER: u64 = 0x517c_c1b7_2722_0a95;

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(ID_HASH_MULTIPLIER);
        }
    }
    fn write_u32(&mut self, n: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(n)).wrapping_mul(ID_HASH_MULTIPLIER);
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(ID_HASH_MULTIPLIER);
    }
}

type IdMap<V> = HashMap<NetId, V, BuildHasherDefault<IdHasher>>;

/// Per-client sending state.
#[derive(Debug)]
struct ClientSnapshots {
    ring: VecDeque<Arc<SnapshotRecord>>,
    acked: Option<u64>,
    accumulators: IdMap<f32>,
    /// Entities that were relevant last time (for hysteresis), sorted.
    relevant: Vec<NetId>,
    /// The replication groups this client sees (Phase 88c): an entity in groups is relevant
    /// only to clients sharing one of them, and to its owner.
    groups: u64,
    /// A spectator or a recorder (Phase 88d): every entity is relevant, whatever its
    /// relevancy, groups or the connection filter say.
    sees_everything: bool,
    /// This connection's byte budget for a snapshot, when budgets adapt (Phase 88c).
    budget: usize,
    /// The share of packets this connection loses, as its transport measures it.
    loss: f32,
    /// Dormant entities whose frozen values every record since the tick named holds: their
    /// diff is skipped (Phase 88c). Keyed by entity, with the dormancy epoch and owner it held
    /// for.
    settled: IdMap<Settled>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Settled {
    epoch: u32,
    owner: Owner,
    since: u64,
}

impl Default for ClientSnapshots {
    fn default() -> Self {
        Self {
            ring: VecDeque::new(),
            acked: None,
            accumulators: IdMap::default(),
            relevant: Vec::new(),
            groups: 0,
            sees_everything: false,
            budget: SNAPSHOT_BUDGET_BYTES,
            loss: 0.0,
            settled: IdMap::default(),
        }
    }
}

impl ClientSnapshots {
    fn baseline(&self, tick: u64) -> Option<Arc<SnapshotRecord>> {
        let acked = self.acked?;
        if tick.saturating_sub(acked) > MAX_BASELINE_AGE * 4 {
            return None;
        }
        self.ring.iter().find(|r| r.tick == acked).cloned()
    }

    fn is_relevant(&self, id: NetId) -> bool {
        self.relevant.binary_search(&id).is_ok()
    }

    /// Snapshots sent since the one last acknowledged; none before the first acknowledgement.
    fn unacked(&self) -> usize {
        match self.acked {
            Some(acked) => self.ring.iter().filter(|r| r.tick > acked).count(),
            None => 0,
        }
    }

    /// Adapts the budget after a snapshot (Phase 88c): additive increase while entities wait
    /// for room and the link keeps up, multiplicative decrease when acknowledgements fall
    /// behind or packets are lost.
    fn adapt_budget(&mut self, deferred: usize) {
        if self.unacked() > LAGGING_SNAPSHOTS || self.loss > LOSSY_LINK {
            self.budget = (self.budget * 3 / 4).max(MIN_BUDGET_BYTES);
        } else if deferred > 0 {
            self.budget = (self.budget + BUDGET_STEP_BYTES).min(MAX_BUDGET_BYTES);
        }
    }
}

/// The least an adaptive budget falls to (Phase 88c).
pub const MIN_BUDGET_BYTES: usize = 300;
/// The most an adaptive budget grows to: about four of the transport's packets.
pub const MAX_BUDGET_BYTES: usize = 4 * crate::PACKET_PAYLOAD_BYTES;
/// What an adaptive budget grows by after a snapshot that left entities waiting.
pub const BUDGET_STEP_BYTES: usize = 128;
/// Unacknowledged snapshots past which a connection is taken to be falling behind.
pub const LAGGING_SNAPSHOTS: usize = 6;
/// Packet loss past which a connection's budget shrinks.
pub const LOSSY_LINK: f32 = 0.05;

/// Decides, for each client, whether an entity may be sent to it at all (Phase 88c), after
/// its relevancy and groups; an entity's owner and a client that sees everything are never
/// asked.
pub type ConnectionFilter = std::sync::Arc<dyn Fn(PeerId, &ReplicatedEntity) -> bool + Send + Sync>;

/// How the snapshot pass scales (Phase 88c).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScaleSettings {
    /// Each connection's budget adapts to how it keeps up (`net.adaptive_budget`); off, every
    /// snapshot has [`SNAPSHOT_BUDGET_BYTES`].
    pub adaptive_budget: bool,
    /// From this many clients the per-client pass runs on the worker pool
    /// (`net.parallel_snapshots_from`); 0 never does. Each client's snapshot is the same
    /// either way.
    pub parallel_from: usize,
}

impl Default for ScaleSettings {
    fn default() -> Self {
        Self {
            adaptive_budget: false,
            parallel_from: 8,
        }
    }
}

/// Builds each client's snapshots on the server.
#[derive(Default)]
pub struct Snapshotter {
    clients: HashMap<PeerId, ClientSnapshots>,
    grid: SpatialGrid,
    filter: Option<ConnectionFilter>,
    settings: ScaleSettings,
    /// Each entity's values as [`build_all`](Self::build_all) last shared them: an entity
    /// whose values have not changed keeps the same shared values, so a client that holds
    /// them is seen to without comparing.
    last_values: IdMap<Arc<EntityValues>>,
}

impl std::fmt::Debug for Snapshotter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Snapshotter")
            .field("clients", &self.clients.len())
            .field("filter", &self.filter.is_some())
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

/// A snapshot the server built: the message, and what it holds.
#[derive(Debug)]
pub struct BuiltSnapshot {
    pub bytes: Vec<u8>,
    /// Entities sent with changes.
    pub changed: usize,
    /// Entities sent for the first time (in full).
    pub new: usize,
    /// Relevant entities whose changes did not fit the budget.
    pub deferred: usize,
    /// The budget it was built to.
    pub budget: usize,
}

/// What every client's snapshot of one tick is built from.
struct Shared<'a> {
    tick: u64,
    entities: &'a [ReplicatedEntity],
    registry: &'a ReplicationRegistry,
    world: &'a World,
    origin: Option<OriginStamp>,
    grid: &'a SpatialGrid,
    filter: Option<&'a ConnectionFilter>,
    settings: ScaleSettings,
    /// The farthest any distance-relevant entity reaches, hysteresis included.
    far_reach: f32,
    /// Each entity's values, shared by every record that holds them as they are.
    values: Vec<Arc<EntityValues>>,
    /// Whether any replicated field has a condition (most games have none).
    conditions: bool,
}

impl Snapshotter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_client(&mut self, peer: PeerId) {
        self.clients.entry(peer).or_default();
    }

    pub fn remove_client(&mut self, peer: PeerId) {
        self.clients.remove(&peer);
    }

    pub fn has_client(&self, peer: PeerId) -> bool {
        self.clients.contains_key(&peer)
    }

    /// Records that `peer` applied the snapshot of `tick` (ignored if older than the last).
    pub fn ack(&mut self, peer: PeerId, tick: u64) {
        if let Some(client) = self.clients.get_mut(&peer)
            && client.acked.is_none_or(|acked| tick > acked)
            && client.ring.iter().any(|r| r.tick == tick)
        {
            client.acked = Some(tick);
        }
    }

    /// Forgets what `peer` acknowledged, so its next snapshot is whole (Phase 88d: a
    /// recording's keyframe).
    pub fn forget_ack(&mut self, peer: PeerId) {
        if let Some(client) = self.clients.get_mut(&peer) {
            client.acked = None;
            client.settled.clear();
        }
    }

    /// The last tick `peer` acknowledged.
    pub fn acked(&self, peer: PeerId) -> Option<u64> {
        self.clients.get(&peer)?.acked
    }

    /// Whether `id` was relevant to `peer` when its last snapshot was built.
    pub fn is_relevant(&self, peer: PeerId, id: NetId) -> bool {
        self.clients
            .get(&peer)
            .is_some_and(|client| client.is_relevant(id))
    }

    /// The replication groups `peer` sees (Phase 88c), as a mask: an entity whose
    /// [`ReplicatedEntity::groups`] share none of them is not sent to it unless it owns it.
    pub fn set_groups(&mut self, peer: PeerId, groups: u64) {
        self.clients.entry(peer).or_default().groups = groups;
    }

    /// The groups `peer` sees.
    pub fn groups(&self, peer: PeerId) -> u64 {
        self.clients.get(&peer).map_or(0, |client| client.groups)
    }

    /// Makes `peer` a spectator (Phase 88d): every entity is relevant to it.
    pub fn set_sees_everything(&mut self, peer: PeerId, on: bool) {
        self.clients.entry(peer).or_default().sees_everything = on;
    }

    /// The connection filter (Phase 88c), or none.
    pub fn set_filter(&mut self, filter: Option<ConnectionFilter>) {
        self.filter = filter;
    }

    pub fn settings(&self) -> ScaleSettings {
        self.settings
    }

    pub fn set_settings(&mut self, settings: ScaleSettings) {
        self.settings = settings;
    }

    /// `peer`'s current byte budget for a snapshot.
    pub fn budget(&self, peer: PeerId) -> usize {
        match self.settings.adaptive_budget {
            true => self
                .clients
                .get(&peer)
                .map_or(SNAPSHOT_BUDGET_BYTES, |client| client.budget),
            false => SNAPSHOT_BUDGET_BYTES,
        }
    }

    /// Tells the budget how lossy `peer`'s link is (0 to 1), as its transport measures it.
    pub fn set_link_loss(&mut self, peer: PeerId, loss: f32) {
        if let Some(client) = self.clients.get_mut(&peer) {
            client.loss = if loss.is_finite() { loss } else { 0.0 };
        }
    }

    /// Call once per snapshot before [`build`](Self::build) for each client.
    pub fn begin(&mut self, entities: &[ReplicatedEntity]) {
        self.grid.rebuild(entities);
    }

    #[allow(clippy::too_many_arguments)]
    fn shared<'a>(
        &'a self,
        tick: u64,
        entities: &'a [ReplicatedEntity],
        registry: &'a ReplicationRegistry,
        world: &'a World,
        origin: Option<OriginStamp>,
        values: Vec<Arc<EntityValues>>,
    ) -> Shared<'a> {
        let far_reach = entities
            .iter()
            .filter_map(|e| match e.replicated.relevancy {
                Relevancy::Distance(r) => Some(r + HYSTERESIS),
                _ => None,
            })
            .fold(0.0f32, f32::max);
        Shared {
            tick,
            entities,
            registry,
            world,
            origin,
            grid: &self.grid,
            filter: self.filter.as_ref(),
            settings: self.settings,
            far_reach,
            values,
            conditions: registry.any_conditions(),
        }
    }

    /// Builds the snapshot of `tick` for `peer`: `entities` are every replicated entity with
    /// its current values, `view` the position the client sees from (its player).
    pub fn build(
        &mut self,
        peer: PeerId,
        tick: u64,
        view: Option<Vec3>,
        entities: &[ReplicatedEntity],
        registry: &ReplicationRegistry,
        world: &World,
    ) -> BuiltSnapshot {
        self.build_with_origin(peer, tick, view, entities, registry, world, None)
    }

    /// Moves the world positions of every record a delta may be taken against by `-delta`:
    /// the server's world moved by `delta` (Phase 55c), and its clients' records move with
    /// it, as theirs do when they follow.
    pub fn shift_positions(&mut self, registry: &ReplicationRegistry, delta: [f32; 3]) {
        for client in self.clients.values_mut() {
            for record in &mut client.ring {
                Arc::make_mut(record).shift_positions(registry, delta);
            }
        }
    }

    /// [`build`](Self::build), saying where the session's origin is when it has moved (Phase
    /// 55c): the snapshot is then a [`wire::SNAPSHOT_FAR`] carrying `origin`.
    #[allow(clippy::too_many_arguments)]
    pub fn build_with_origin(
        &mut self,
        peer: PeerId,
        tick: u64,
        view: Option<Vec3>,
        entities: &[ReplicatedEntity],
        registry: &ReplicationRegistry,
        world: &World,
        origin: Option<OriginStamp>,
    ) -> BuiltSnapshot {
        let mut client = self.clients.remove(&peer).unwrap_or_default();
        let values = entities
            .iter()
            .map(|e| Arc::new(e.values.clone()))
            .collect();
        let built = {
            let shared = self.shared(tick, entities, registry, world, origin, values);
            build_for(&mut client, peer, view, &shared)
        };
        self.clients.insert(peer, client);
        built
    }

    /// Every client's snapshot of `tick` at once (Phase 88c), in the order of `requests` (a
    /// client and the place it sees from). From [`ScaleSettings::parallel_from`] clients the
    /// pass runs on the worker pool; each snapshot is the one [`build_with_origin`] makes for
    /// that client, byte for byte, whichever thread made it.
    ///
    /// [`build_with_origin`]: Self::build_with_origin
    pub fn build_all(
        &mut self,
        requests: &[(PeerId, Option<Vec3>)],
        tick: u64,
        entities: &[ReplicatedEntity],
        registry: &ReplicationRegistry,
        world: &World,
        origin: Option<OriginStamp>,
    ) -> Vec<BuiltSnapshot> {
        let work: Vec<(PeerId, Option<Vec3>, ClientSnapshots)> = requests
            .iter()
            .map(|&(peer, view)| (peer, view, self.clients.remove(&peer).unwrap_or_default()))
            .collect();
        let parallel =
            self.settings.parallel_from > 0 && requests.len() >= self.settings.parallel_from;
        // Values that have not changed since the last pass keep their shared copy.
        let mut last_values = std::mem::take(&mut self.last_values);
        let values: Vec<Arc<EntityValues>> = entities
            .iter()
            .map(|e| match last_values.get(&e.id) {
                Some(old) if **old == e.values => old.clone(),
                _ => Arc::new(e.values.clone()),
            })
            .collect();
        last_values.clear();
        last_values.extend(entities.iter().zip(&values).map(|(e, v)| (e.id, v.clone())));
        self.last_values = last_values;
        let done: Vec<(PeerId, ClientSnapshots, BuiltSnapshot)> = {
            let shared = self.shared(tick, entities, registry, world, origin, values);
            let one = |(peer, view, mut client): (PeerId, Option<Vec3>, ClientSnapshots)| {
                let built = build_for(&mut client, peer, view, &shared);
                (peer, client, built)
            };
            match parallel {
                true => ackee_core::tasks::par_map(work, one),
                false => work.into_iter().map(one).collect(),
            }
        };
        done.into_iter()
            .map(|(peer, client, built)| {
                self.clients.insert(peer, client);
                built
            })
            .collect()
    }
}

/// Which of the entities `peer` should get: everything `Always`, its own `OwnerOnly`
/// entities, and `Distance` ones within reach of `view` (with hysteresis); then only those in
/// a group it sees and that the connection filter lets through (Phase 88c). A client that
/// sees everything gets every entity.
fn relevant(
    client: &mut ClientSnapshots,
    peer: PeerId,
    view: Option<Vec3>,
    shared: &Shared<'_>,
) -> Vec<usize> {
    let entities = shared.entities;
    let mut result = Vec::new();
    let mut now_relevant = Vec::new();
    if client.sees_everything {
        result.extend(0..entities.len());
        now_relevant.extend(entities.iter().map(|e| e.id));
        now_relevant.sort_unstable();
        client.relevant = now_relevant;
        return result;
    }
    let mut near = Vec::new();
    if let Some(view) = view
        && shared.far_reach > 0.0
    {
        near = shared.grid.near(view, shared.far_reach);
        near.sort_unstable();
    }
    for (index, entity) in entities.iter().enumerate() {
        let owned = entity.replicated.owner == Owner::Client(peer);
        let mut include = match entity.replicated.relevancy {
            Relevancy::Always => true,
            Relevancy::OwnerOnly => owned,
            Relevancy::Distance(radius) => {
                owned
                    || match view {
                        Some(view) if near.binary_search(&index).is_ok() => {
                            let limit = if client.is_relevant(entity.id) {
                                radius + HYSTERESIS
                            } else {
                                radius
                            };
                            view.distance(entity.position) <= limit
                        }
                        _ => false,
                    }
            }
        };
        if include && !owned {
            include = (entity.groups == 0 || entity.groups & client.groups != 0)
                && shared.filter.is_none_or(|filter| filter(peer, entity));
        }
        if include {
            result.push(index);
            now_relevant.push(entity.id);
        }
    }
    now_relevant.sort_unstable();
    client.relevant = now_relevant;
    result
}

/// The values `peer` is shown of `entity` (Phase 88c): its own, but for fields with a
/// condition, which keep for this client the type's zero (owner-only fields of another's
/// entity) or what the client already holds (skip-owner fields of its own entity, and
/// initial-only fields, once it has the entity).
fn view_values<'e>(
    registry: &ReplicationRegistry,
    entity: &'e ReplicatedEntity,
    peer: PeerId,
    held: Option<&EntityValues>,
) -> Cow<'e, EntityValues> {
    if !entity
        .values
        .iter()
        .any(|(component, _)| registry.has_conditions(*component))
    {
        return Cow::Borrowed(&entity.values);
    }
    let owned = entity.replicated.owner == Owner::Client(peer);
    let mut values = entity.values.clone();
    for (component, fields) in &mut values {
        if !registry.has_conditions(*component) {
            continue;
        }
        let held_fields = held.and_then(|held| {
            held.iter()
                .find(|(c, f)| c == component && f.len() == fields.len())
                .map(|(_, f)| f)
        });
        for (field, value) in fields.iter_mut().enumerate() {
            match registry.condition(*component, field) {
                FieldCondition::Always => {}
                FieldCondition::OwnerOnly => {
                    if !owned
                        && let Some(desc) = registry
                            .component(*component)
                            .and_then(|c| c.fields().get(field))
                    {
                        *value = PropertyValue::default_for(&desc.ty);
                    }
                }
                FieldCondition::SkipOwner => {
                    if owned && let Some(held) = held_fields {
                        value.clone_from(&held[field]);
                    }
                }
                FieldCondition::InitialOnly => {
                    if let Some(held) = held_fields {
                        value.clone_from(&held[field]);
                    }
                }
            }
        }
    }
    Cow::Owned(values)
}

/// Builds one client's snapshot (see [`Snapshotter::build_with_origin`]).
fn build_for(
    client: &mut ClientSnapshots,
    peer: PeerId,
    view: Option<Vec3>,
    shared: &Shared<'_>,
) -> BuiltSnapshot {
    let (tick, entities, registry, world) =
        (shared.tick, shared.entities, shared.registry, shared.world);
    let relevant = relevant(client, peer, view, shared);
    let baseline = client.baseline(tick);
    let budget = match shared.settings.adaptive_budget {
        true => client.budget,
        false => SNAPSHOT_BUDGET_BYTES,
    };

    // Sort relevant entities into: in the baseline (unchanged, changed or gone) and new,
    // each with the values this client is shown.
    // By the baseline's order: the entity each of its entries is now, if still relevant.
    let empty = SnapshotRecord::default();
    let held_record = baseline.as_deref().unwrap_or(&empty);
    let mut slots: Vec<u32> = vec![GONE_SLOT; held_record.entities.len()];
    let mut changed: Vec<(usize, usize, DirtyFields, f32)> = Vec::new();
    let mut new: Vec<usize> = Vec::new();
    let mut shown: IdMap<Arc<EntityValues>> = IdMap::default();
    for &index in &relevant {
        let entity = &entities[index];
        match held_record.index_of(entity.id) {
            Some(position) => {
                slots[position] = index as u32;
                let held = &held_record.entities[position].1;
                // A dormant entity this client already holds as it is costs nothing more.
                if let (Some(epoch), Some(settled)) =
                    (entity.dormant, client.settled.get(&entity.id))
                    && settled.epoch == epoch
                    && settled.owner == entity.replicated.owner
                    && baseline.as_ref().is_some_and(|b| b.tick >= settled.since)
                {
                    continue;
                }
                // Values shared since the client was sent them are the same without looking.
                let values = match shared.conditions {
                    true => view_values(registry, entity, peer, Some(&**held)),
                    false => Cow::Borrowed(&**shared.values.get(index).expect("one per entity")),
                };
                let same =
                    !matches!(values, Cow::Owned(_)) && Arc::ptr_eq(held, &shared.values[index]);
                if same || **held == *values {
                    if let Some(epoch) = entity.dormant {
                        client.settled.entry(entity.id).or_insert(Settled {
                            epoch,
                            owner: entity.replicated.owner,
                            since: tick,
                        });
                    }
                } else {
                    client.settled.remove(&entity.id);
                    changed.push((index, position, dirty_fields(held, &values), 0.0));
                }
                if let Cow::Owned(values) = values {
                    shown.insert(entity.id, Arc::new(values));
                }
            }
            None => {
                if shared.conditions
                    && let Cow::Owned(values) = view_values(registry, entity, peer, None)
                {
                    shown.insert(entity.id, Arc::new(values));
                }
                new.push(index);
            }
        }
    }
    let values_of = |index: usize| -> &Arc<EntityValues> {
        shown
            .get(&entities[index].id)
            .unwrap_or(&shared.values[index])
    };

    // Priority: everything with changes gains its priority; the highest go first.
    for (index, _, _, priority) in &mut changed {
        let entity = &entities[*index];
        let accumulated = client.accumulators.entry(entity.id).or_insert(0.0);
        *accumulated += entity.replicated.priority.max(0.0);
        *priority = *accumulated;
    }
    for &index in &new {
        client.accumulators.remove(&entities[index].id);
    }
    changed.sort_by(|a, b| {
        b.3.partial_cmp(&a.3)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| entities[a.0].id.cmp(&entities[b.0].id))
    });

    // Encode. New entities always go (a client must learn they exist); changed ones fill
    // what is left of the budget.
    let mut writer = BitWriter::new();
    match &shared.origin {
        None => writer.write_bits(u64::from(wire::SNAPSHOT), 8),
        Some(origin) => {
            writer.write_bits(u64::from(wire::SNAPSHOT_FAR), 8);
            origin.write(&mut writer);
        }
    }
    writer.write_varint(tick);
    writer.write_varint(baseline.as_ref().map_or(0, |b| b.tick));
    let mut record = SnapshotRecord::new(tick);
    let mut sent_changed = 0;
    let mut deferred = 0;

    // New entities first: a client must learn they exist, whatever the budget.
    writer.write_varint(new.len() as u64);
    for &index in &new {
        let entity = &entities[index];
        let values = values_of(index);
        writer.write_varint(u64::from(entity.id.0));
        encode_values(&mut writer, registry, world, values);
        record.push(entity.id, values.clone());
    }

    // Then the baseline's entities in order, as unchanged, changed or gone.
    // Two bits per baseline entity come after the changes; reserve them first.
    let baseline_bits = 2 * baseline.as_ref().map_or(0, |b| b.entities.len());
    let budget_bits = (budget * 8).saturating_sub(writer.bit_len() + baseline_bits);
    // Each change that fits, encoded once, by the baseline's order.
    let mut fits: Vec<Option<BitWriter>> = vec![None; held_record.entities.len()];
    let mut used_bits = 0;
    for (index, position, dirty, _) in &changed {
        let entity = &entities[*index];
        // No change is shorter than this; once less is left, the rest wait without trying.
        if budget_bits.saturating_sub(used_bits) < MIN_CHANGE_BITS {
            deferred += 1;
            client.settled.remove(&entity.id);
            continue;
        }
        let held = Some(&*held_record.entities[*position].1);
        let mut probe = BitWriter::new();
        encode_changes(&mut probe, registry, world, values_of(*index), held, dirty);
        let cost = probe.bit_len();
        if used_bits + cost <= budget_bits {
            used_bits += cost;
            fits[*position] = Some(probe);
            client.accumulators.insert(entity.id, 0.0);
            sent_changed += 1;
        } else {
            deferred += 1;
            // What the client holds is no longer what a dormant entity froze at.
            client.settled.remove(&entity.id);
        }
    }
    for (position, (id, old_values)) in held_record.entities.iter().enumerate() {
        match slots[position] {
            GONE_SLOT => writer.write_bits(GONE, 2),
            index => match &fits[position] {
                Some(change) => {
                    writer.write_bits(CHANGED, 2);
                    writer.append(change);
                    record.push(*id, values_of(index as usize).clone());
                }
                None => {
                    writer.write_bits(UNCHANGED, 2);
                    record.push(*id, old_values.clone());
                }
            },
        }
    }
    record.seal();

    client.ring.push_back(Arc::new(record));
    while client.ring.len() > RING {
        client.ring.pop_front();
    }
    // Settled entries that no longer apply go: a dormant entity woke or left.
    client.settled.retain(|id, _| {
        held_record
            .index_of(*id)
            .is_some_and(|position| slots[position] != GONE_SLOT)
    });
    if shared.settings.adaptive_budget {
        client.adapt_budget(deferred);
    }
    BuiltSnapshot {
        bytes: writer.finish(),
        changed: sent_changed,
        new: new.len(),
        deferred,
        budget,
    }
}

/// The fewest bits a changed entity takes: its component count, a component index, a field's
/// changed bit and a value of at least a bit.
const MIN_CHANGE_BITS: usize = 8 + 8 + 1 + 1;

const UNCHANGED: u64 = 0;
const CHANGED: u64 = 1;
const GONE: u64 = 2;
/// A baseline entry no relevant entity is now.
const GONE_SLOT: u32 = u32::MAX;

/// Per component the entity has now: the component index and one flag per field that
/// differs from the baseline (a component the baseline lacks is all dirty). Empty when
/// nothing changed.
fn dirty_fields(old: &EntityValues, new: &EntityValues) -> DirtyFields {
    let mut dirty = Vec::new();
    for (component, values) in new {
        let flags: Vec<bool> = match old.iter().find(|(c, _)| c == component) {
            Some((_, old_values)) if old_values.len() == values.len() => {
                values.iter().zip(old_values).map(|(a, b)| a != b).collect()
            }
            _ => vec![true; values.len()],
        };
        if flags.iter().any(|&f| f) {
            dirty.push((*component, flags));
        }
    }
    dirty
}

/// Every component and field, for an entity the client has not seen.
fn encode_values(
    writer: &mut BitWriter,
    registry: &ReplicationRegistry,
    world: &World,
    values: &EntityValues,
) {
    writer.write_varint(values.len() as u64);
    for (component, fields) in values {
        writer.write_varint(*component as u64);
        for (field, value) in fields.iter().enumerate() {
            if let Err(error) = registry.encode_field(world, writer, *component, field, value) {
                tracing::error!(%error, "replicated value not encodable");
            }
        }
    }
}

/// The dirty fields of the dirty components. A changed array field (Phase 88c) starts with
/// one bit: 0 and the whole value, or 1 and its elements one by one against the value the
/// client holds (`held`), whichever is shorter.
fn encode_changes(
    writer: &mut BitWriter,
    registry: &ReplicationRegistry,
    world: &World,
    values: &EntityValues,
    held: Option<&EntityValues>,
    dirty: &[(usize, Vec<bool>)],
) {
    writer.write_varint(dirty.len() as u64);
    for (component, flags) in dirty {
        writer.write_varint(*component as u64);
        let Some((_, fields)) = values.iter().find(|(c, _)| c == component) else {
            continue;
        };
        let held_fields = held
            .and_then(|held| held.iter().find(|(c, _)| c == component))
            .map(|(_, f)| f)
            .filter(|f| f.len() == fields.len());
        for (field, (value, &is_dirty)) in fields.iter().zip(flags).enumerate() {
            writer.write_bool(is_dirty);
            if !is_dirty {
                continue;
            }
            let result = match registry.is_array(*component, field) {
                true => encode_array_change(
                    writer,
                    registry,
                    world,
                    *component,
                    field,
                    value,
                    held_fields.map(|f| &f[field]),
                ),
                false => registry.encode_field(world, writer, *component, field, value),
            };
            if let Err(error) = result {
                tracing::error!(%error, "replicated value not encodable");
            }
        }
    }
}

/// A changed array field: whole, or element by element against `held` when both are
/// arrays and that is shorter (Phase 88c).
fn encode_array_change(
    writer: &mut BitWriter,
    registry: &ReplicationRegistry,
    world: &World,
    component: usize,
    field: usize,
    value: &PropertyValue,
    held: Option<&PropertyValue>,
) -> Result<(), String> {
    let mut whole = BitWriter::new();
    registry.encode_field(world, &mut whole, component, field, value)?;
    let by_element = match (value, held) {
        (PropertyValue::Array(items), Some(PropertyValue::Array(old))) => {
            let mut out = BitWriter::new();
            registry.encode_array_elements(world, &mut out, component, field, items, old)?;
            Some(out)
        }
        _ => None,
    };
    match by_element {
        Some(elements) if elements.bit_len() < whole.bit_len() => {
            writer.write_bool(true);
            writer.append(&elements);
        }
        _ => {
            writer.write_bool(false);
            writer.append(&whole);
        }
    }
    Ok(())
}

/// One field value a snapshot changed.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldChange {
    pub id: NetId,
    pub component: usize,
    pub field: usize,
    pub value: PropertyValue,
}

/// What a decoded snapshot means for the client's world.
#[derive(Debug, Default)]
pub struct SnapshotUpdate {
    pub tick: u64,
    /// The server's origin, for a far session's snapshot (Phase 55c).
    pub origin: Option<OriginStamp>,
    /// Entities listed for the first time, with every field.
    pub new: Vec<NetId>,
    pub changes: Vec<FieldChange>,
}

/// Receives snapshots on a client and keeps the records deltas refer to.
#[derive(Debug, Default)]
pub struct SnapshotClient {
    ring: VecDeque<SnapshotRecord>,
    latest: Option<u64>,
    /// Snapshots up to this tick are of a scene the server has left.
    after: Option<u64>,
}

/// Why a client could not use a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotError {
    /// Malformed.
    Decode(DecodeError),
    /// Not a snapshot message.
    NotASnapshot,
    /// Older than one already applied.
    Stale { tick: u64, latest: u64 },
    /// Its baseline is not in the ring (too old, or never received).
    UnknownBaseline(u64),
}

impl From<DecodeError> for SnapshotError {
    fn from(e: DecodeError) -> Self {
        SnapshotError::Decode(e)
    }
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SnapshotError::Decode(e) => write!(f, "malformed snapshot: {e}"),
            SnapshotError::NotASnapshot => f.write_str("not a snapshot message"),
            SnapshotError::Stale { tick, latest } => {
                write!(f, "snapshot {tick} is older than {latest}")
            }
            SnapshotError::UnknownBaseline(tick) => write!(f, "no record of baseline {tick}"),
        }
    }
}

impl SnapshotClient {
    pub fn new() -> Self {
        Self::default()
    }

    /// A client that takes only snapshots newer than `tick`: the server moved to another scene
    /// then, and what it sent of the one before may still arrive.
    pub fn after(tick: u64) -> Self {
        Self {
            after: Some(tick),
            ..Self::default()
        }
    }

    /// The newest tick applied, to acknowledge.
    pub fn latest(&self) -> Option<u64> {
        self.latest
    }

    /// The values the client holds for `id`, from the newest record.
    pub fn values(&self, id: NetId) -> Option<&EntityValues> {
        self.ring.back()?.values_of(id).map(|v| &**v)
    }

    /// Moves the world positions of every record by `-delta`, as the world moved (Phase 55c):
    /// what a client does when it follows its server's origin, before it decodes the snapshot
    /// that said so.
    pub fn shift_positions(&mut self, registry: &ReplicationRegistry, delta: [f32; 3]) {
        for record in &mut self.ring {
            record.shift_positions(registry, delta);
        }
    }

    /// The origin a snapshot message says its positions are relative to (Phase 55c): `None`
    /// for an ordinary one.
    pub fn peek_origin(bytes: &[u8]) -> Result<Option<OriginStamp>, SnapshotError> {
        let mut reader = BitReader::new(bytes);
        match reader.read_bits(8)? {
            kind if kind == u64::from(wire::SNAPSHOT) => Ok(None),
            kind if kind == u64::from(wire::SNAPSHOT_FAR) => {
                Ok(Some(OriginStamp::read(&mut reader)?))
            }
            _ => Err(SnapshotError::NotASnapshot),
        }
    }

    /// Decodes a snapshot message and records the state it leaves the client in.
    pub fn decode(
        &mut self,
        bytes: &[u8],
        registry: &ReplicationRegistry,
        world: &World,
    ) -> Result<SnapshotUpdate, SnapshotError> {
        let mut reader = BitReader::new(bytes);
        let origin = match reader.read_bits(8)? {
            kind if kind == u64::from(wire::SNAPSHOT) => None,
            kind if kind == u64::from(wire::SNAPSHOT_FAR) => Some(OriginStamp::read(&mut reader)?),
            _ => return Err(SnapshotError::NotASnapshot),
        };
        let tick = reader.read_varint()?;
        if let Some(latest) = self.latest.max(self.after)
            && tick <= latest
        {
            return Err(SnapshotError::Stale { tick, latest });
        }
        let baseline_tick = reader.read_varint()?;
        let empty = SnapshotRecord::default();
        let baseline = if baseline_tick == 0 {
            &empty
        } else {
            self.ring
                .iter()
                .find(|r| r.tick == baseline_tick)
                .ok_or(SnapshotError::UnknownBaseline(baseline_tick))?
        };

        let mut update = SnapshotUpdate {
            tick,
            origin,
            ..Default::default()
        };
        let mut record = SnapshotRecord::new(tick);
        let count = reader.read_varint()?;
        if count > MAX_ENTITIES_PER_SNAPSHOT {
            return Err(DecodeError::Invalid("too many new entities").into());
        }
        for _ in 0..count {
            let id = NetId(
                u32::try_from(reader.read_varint()?).map_err(|_| DecodeError::Invalid("net id"))?,
            );
            let values = decode_values(&mut reader, registry, world, id, &mut update.changes)?;
            update.new.push(id);
            record.push(id, Arc::new(values));
        }
        for (id, old_values) in &baseline.entities {
            match reader.read_bits(2)? {
                UNCHANGED => record.push(*id, old_values.clone()),
                GONE => {}
                CHANGED => {
                    let mut values = (**old_values).clone();
                    decode_changes(
                        &mut reader,
                        registry,
                        world,
                        *id,
                        &mut values,
                        &mut update.changes,
                    )?;
                    record.push(*id, Arc::new(values));
                }
                _ => return Err(DecodeError::Invalid("entity state").into()),
            }
        }
        record.seal();

        self.latest = Some(tick);
        self.ring.push_back(record);
        while self.ring.len() > RING {
            self.ring.pop_front();
        }
        Ok(update)
    }
}

/// More entities than a packet can carry: a malformed message, not a real snapshot.
const MAX_ENTITIES_PER_SNAPSHOT: u64 = 4096;

fn decode_values(
    reader: &mut BitReader<'_>,
    registry: &ReplicationRegistry,
    world: &World,
    id: NetId,
    changes: &mut Vec<FieldChange>,
) -> Result<EntityValues, DecodeError> {
    let count = reader.read_varint()?;
    if count as usize > registry.len() {
        return Err(DecodeError::Invalid("too many components"));
    }
    let mut values = EntityValues::new();
    for _ in 0..count {
        let component = reader.read_varint()? as usize;
        let desc = registry
            .component(component)
            .ok_or(DecodeError::Invalid("unknown component"))?;
        let mut fields = Vec::with_capacity(desc.fields().len());
        for field in 0..desc.fields().len() {
            let value = registry.decode_field(world, reader, component, field)?;
            changes.push(FieldChange {
                id,
                component,
                field,
                value: value.clone(),
            });
            fields.push(value);
        }
        values.push((component, fields));
    }
    Ok(values)
}

fn decode_changes(
    reader: &mut BitReader<'_>,
    registry: &ReplicationRegistry,
    world: &World,
    id: NetId,
    values: &mut EntityValues,
    changes: &mut Vec<FieldChange>,
) -> Result<(), DecodeError> {
    let count = reader.read_varint()?;
    if count as usize > registry.len() {
        return Err(DecodeError::Invalid("too many components"));
    }
    for _ in 0..count {
        let component = reader.read_varint()? as usize;
        let desc = registry
            .component(component)
            .ok_or(DecodeError::Invalid("unknown component"))?;
        let field_count = desc.fields().len();
        let slot = match values.iter().position(|(c, _)| *c == component) {
            Some(position) => position,
            None => {
                values.push((component, vec![PropertyValue::Bool(false); field_count]));
                values.len() - 1
            }
        };
        // `field` is the field's number, which the registry is asked by; the values kept from
        // the last snapshot are indexed by it too.
        #[allow(
            clippy::needless_range_loop,
            reason = "the loop is over field numbers, not over the kept values"
        )]
        for field in 0..field_count {
            if reader.read_bool()? {
                // A changed array may come element by element (Phase 88c).
                let value = match registry.is_array(component, field) && reader.read_bool()? {
                    true => registry.decode_array_elements(
                        world,
                        reader,
                        component,
                        field,
                        &values[slot].1[field],
                    )?,
                    false => registry.decode_field(world, reader, component, field)?,
                };
                changes.push(FieldChange {
                    id,
                    component,
                    field,
                    value: value.clone(),
                });
                values[slot].1[field] = value;
            }
        }
    }
    values.sort_by_key(|(c, _)| *c);
    Ok(())
}

/// A client's acknowledgement of the newest snapshot tick it applied.
pub fn encode_ack(tick: u64) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_bits(u64::from(wire::ACK), 8);
    writer.write_varint(tick);
    writer.finish()
}

/// The tick an acknowledgement names, or `None` for another message.
pub fn decode_ack(bytes: &[u8]) -> Option<u64> {
    let mut reader = BitReader::new(bytes);
    if reader.read_bits(8).ok()? != u64::from(wire::ACK) {
        return None;
    }
    reader.read_varint().ok()
}

/// An entity that was not in the level, sent to clients when it appears.
#[derive(Debug, Clone, PartialEq)]
pub struct Spawn {
    pub tick: u64,
    pub id: NetId,
    pub owner: Owner,
    /// The prefab the client instantiates, relative to the asset directory.
    pub prefab: String,
    /// Every replicated component and field, for the client to apply once spawned.
    pub values: EntityValues,
}

/// An entity the server removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Despawn {
    pub tick: u64,
    pub id: NetId,
}

impl Spawn {
    pub fn encode(&self, registry: &ReplicationRegistry, world: &World) -> Vec<u8> {
        let mut writer = BitWriter::new();
        writer.write_bits(u64::from(wire::SPAWN), 8);
        writer.write_varint(self.tick);
        writer.write_varint(u64::from(self.id.0));
        writer.write_varint(match self.owner {
            Owner::Server => 0,
            Owner::Client(peer) => peer.0,
        });
        writer.write_bytes(self.prefab.as_bytes());
        encode_values(&mut writer, registry, world, &self.values);
        writer.finish()
    }

    /// Decodes a spawn message; `None` for another kind of message. The values come back
    /// as changes to apply once the entity exists.
    pub fn decode(
        bytes: &[u8],
        registry: &ReplicationRegistry,
        world: &World,
    ) -> Option<Result<(Spawn, Vec<FieldChange>), DecodeError>> {
        let mut reader = BitReader::new(bytes);
        if reader.read_bits(8).ok()? != u64::from(wire::SPAWN) {
            return None;
        }
        Some((|| {
            let tick = reader.read_varint()?;
            let id = NetId(
                u32::try_from(reader.read_varint()?).map_err(|_| DecodeError::Invalid("net id"))?,
            );
            let owner = match reader.read_varint()? {
                0 => Owner::Server,
                peer => Owner::Client(PeerId(peer)),
            };
            let prefab = String::from_utf8(reader.read_bytes()?)
                .map_err(|_| DecodeError::Invalid("prefab path"))?;
            let mut changes = Vec::new();
            let values = decode_values(&mut reader, registry, world, id, &mut changes)?;
            Ok((
                Spawn {
                    tick,
                    id,
                    owner,
                    prefab,
                    values,
                },
                changes,
            ))
        })())
    }
}

impl Despawn {
    pub fn encode(&self) -> Vec<u8> {
        let mut writer = BitWriter::new();
        writer.write_bits(u64::from(wire::DESPAWN), 8);
        writer.write_varint(self.tick);
        writer.write_varint(u64::from(self.id.0));
        writer.finish()
    }

    /// Decodes a despawn message; `None` for another kind of message.
    pub fn decode(bytes: &[u8]) -> Option<Result<Despawn, DecodeError>> {
        let mut reader = BitReader::new(bytes);
        if reader.read_bits(8).ok()? != u64::from(wire::DESPAWN) {
            return None;
        }
        Some((|| {
            let tick = reader.read_varint()?;
            let id = NetId(
                u32::try_from(reader.read_varint()?).map_err(|_| DecodeError::Invalid("net id"))?,
            );
            Ok(Despawn { tick, id })
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_ecs::{Component, Entity};
    use ackee_reflect::{FieldDesc, FieldFlags, FieldMeta, Quantization, TypeDesc};

    /// A replicated component with an integer and a quantized float.
    #[derive(Debug, Clone, PartialEq)]
    struct Blob {
        a: i32,
        b: f32,
    }
    impl Component for Blob {}

    #[derive(Debug)]
    struct BlobSource;

    impl ReplicationSource for BlobSource {
        fn has(&self, world: &World, entity: Entity) -> bool {
            world.has::<Blob>(entity)
        }
        fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
            let blob = world.get::<Blob>(entity)?;
            Some(vec![PropertyValue::I32(blob.a), PropertyValue::F32(blob.b)])
        }
        fn write(
            &self,
            world: &mut World,
            entity: Entity,
            field: usize,
            value: &PropertyValue,
        ) -> Result<(), String> {
            let blob = world.get_mut::<Blob>(entity).ok_or("no blob")?;
            match (field, value) {
                (0, PropertyValue::I32(v)) => blob.a = *v,
                (1, PropertyValue::F32(v)) => blob.b = *v,
                _ => return Err("bad field".into()),
            }
            Ok(())
        }
    }

    use crate::registry::ReplicationSource;

    fn registry() -> ReplicationRegistry {
        let field = |name: &str, ty, quantization| FieldDesc {
            name: name.into(),
            ty,
            offset: 0,
            meta: FieldMeta {
                flags: FieldFlags::REPLICATED,
                quantization,
                ..FieldMeta::default()
            },
        };
        let mut registry = ReplicationRegistry::new();
        registry.register(
            "Blob",
            vec![
                field("a", TypeDesc::I32, None),
                field(
                    "b",
                    TypeDesc::F32,
                    Some(Quantization {
                        min: 0.0,
                        max: 10.0,
                        bits: 8,
                    }),
                ),
            ],
            BlobSource,
        );
        registry
    }

    fn entity(id: u32, position: Vec3, a: i32, b: f32) -> ReplicatedEntity {
        ReplicatedEntity::new(
            NetId(id),
            position,
            Replicated::default(),
            vec![(0, vec![PropertyValue::I32(a), PropertyValue::F32(b)])],
        )
    }

    fn values_of(update: &SnapshotUpdate, id: NetId) -> Vec<(usize, PropertyValue)> {
        update
            .changes
            .iter()
            .filter(|c| c.id == id)
            .map(|c| (c.field, c.value.clone()))
            .collect()
    }

    #[test]
    fn the_grid_finds_nearby_cells() {
        let entities = vec![
            entity(1, Vec3::new(1.0, 0.0, 1.0), 0, 0.0),
            entity(2, Vec3::new(40.0, 0.0, 0.0), 0, 0.0),
            entity(3, Vec3::new(-100.0, 0.0, 0.0), 0, 0.0),
        ];
        let mut grid = SpatialGrid::default();
        grid.rebuild(&entities);
        let mut near = grid.near(Vec3::ZERO, 10.0);
        near.sort_unstable();
        assert_eq!(
            near,
            [0, 1],
            "the next cell over is included, 100 m away is not"
        );
        let mut far = grid.near(Vec3::ZERO, 100.0);
        far.sort_unstable();
        assert_eq!(far, [0, 1, 2]);
        assert!(grid.near(Vec3::new(500.0, 0.0, 0.0), 10.0).is_empty());
    }

    #[test]
    fn a_full_snapshot_then_a_delta() {
        let registry = registry();
        let world = World::new();
        let peer = PeerId(1);
        let mut server = Snapshotter::new();
        server.add_client(peer);
        let mut client = SnapshotClient::new();

        let mut entities = vec![entity(1, Vec3::ZERO, 5, 1.0), entity(2, Vec3::ZERO, 7, 2.0)];
        server.begin(&entities);
        let full = server.build(peer, 10, None, &entities, &registry, &world);
        assert_eq!((full.new, full.changed, full.deferred), (2, 0, 0));
        let update = client.decode(&full.bytes, &registry, &world).unwrap();
        assert_eq!(update.tick, 10);
        assert_eq!(update.new, [NetId(1), NetId(2)]);
        assert_eq!(update.changes.len(), 4, "every field of both");
        assert_eq!(
            values_of(&update, NetId(2)),
            [(0, PropertyValue::I32(7)), (1, PropertyValue::F32(2.0))]
        );
        assert_eq!(client.latest(), Some(10));
        assert_eq!(
            client.values(NetId(1)).unwrap()[0].1[0],
            PropertyValue::I32(5)
        );

        // Not acknowledged yet: the next one is full again.
        let again = server.build(peer, 12, None, &entities, &registry, &world);
        assert_eq!(again.new, 2);
        client.decode(&again.bytes, &registry, &world).unwrap();

        // Acknowledged: only the change goes, the rest costs two bits each.
        server.ack(peer, 12);
        assert_eq!(server.acked(peer), Some(12));
        entities[1].values[0].1[0] = PropertyValue::I32(8);
        let delta = server.build(peer, 14, None, &entities, &registry, &world);
        assert_eq!((delta.new, delta.changed, delta.deferred), (0, 1, 0));
        assert!(
            delta.bytes.len() < full.bytes.len(),
            "{} < {}",
            delta.bytes.len(),
            full.bytes.len()
        );
        let update = client.decode(&delta.bytes, &registry, &world).unwrap();
        assert!(update.new.is_empty());
        assert_eq!(values_of(&update, NetId(2)), [(0, PropertyValue::I32(8))]);
        assert!(values_of(&update, NetId(1)).is_empty());
        assert_eq!(
            client.values(NetId(2)).unwrap()[0].1[0],
            PropertyValue::I32(8)
        );
        let PropertyValue::F32(carried) = client.values(NetId(1)).unwrap()[0].1[1] else {
            panic!("an f32");
        };
        assert!(
            (carried - 1.0).abs() < 0.05,
            "carried over (quantized): {carried}"
        );

        // Nothing changed: an empty delta still records the state.
        server.ack(peer, 14);
        let quiet = server.build(peer, 16, None, &entities, &registry, &world);
        assert_eq!((quiet.new, quiet.changed), (0, 0));
        let update = client.decode(&quiet.bytes, &registry, &world).unwrap();
        assert!(update.changes.is_empty());
        assert_eq!(
            client.values(NetId(2)).unwrap()[0].1[0],
            PropertyValue::I32(8)
        );
    }

    /// Phase 55c: a rebase on the server moves its records and the client's with it, so a
    /// delta taken across the rebase sends only what really moved; the snapshot carries the
    /// origin, and a session whose origin never moved sends the bytes it always did.
    #[test]
    fn a_rebase_keeps_deltas_small_and_the_snapshot_says_where_the_origin_is() {
        let mut registry = registry();
        let place = |name: &str| FieldDesc {
            name: name.into(),
            ty: TypeDesc::Vec3,
            offset: 0,
            meta: FieldMeta {
                flags: FieldFlags::REPLICATED,
                quantization: Some(Quantization {
                    min: -4096.0,
                    max: 4096.0,
                    bits: 23,
                }),
                ..FieldMeta::default()
            },
        };
        registry.register("Place", vec![place("at")], BlobSource);
        registry.mark_position("Place", "at");
        let place_index = registry.index_of("Place").unwrap();
        let world = World::new();
        let peer = PeerId(1);
        let mut server = Snapshotter::new();
        server.add_client(peer);
        let mut client = SnapshotClient::new();
        let thing = |id: u32, at: [f32; 3]| {
            ReplicatedEntity::new(
                NetId(id),
                Vec3::from_array(at),
                Replicated::default(),
                vec![(place_index, vec![PropertyValue::Vec3(at)])],
            )
        };
        let mut entities = vec![thing(1, [3000.0, 1.0, 5.0]), thing(2, [3100.0, 0.0, -7.25])];
        server.begin(&entities);
        let full = server.build(peer, 10, None, &entities, &registry, &world);
        assert_eq!(full.bytes[0], wire::SNAPSHOT);
        assert_eq!(
            server
                .build_with_origin(peer, 10, None, &entities, &registry, &world, None)
                .bytes,
            full.bytes,
            "no origin, the same message"
        );
        assert_eq!(SnapshotClient::peek_origin(&full.bytes), Ok(None));
        client.decode(&full.bytes, &registry, &world).unwrap();
        server.ack(peer, 10);

        // The server's world moves 2048 m back; one entity walks on a metre.
        let delta = [2048.0, 0.0, 0.0];
        server.shift_positions(&registry, delta);
        for e in &mut entities {
            registry.shift_positions(&mut e.values, delta);
        }
        entities[0].values[0].1[0] = PropertyValue::Vec3([953.0, 1.0, 5.0]);
        let origin = OriginStamp {
            epoch: 1,
            offset: [2048.0, 0.0, 0.0],
            since: 11,
        };
        let far =
            server.build_with_origin(peer, 12, None, &entities, &registry, &world, Some(origin));
        assert_eq!(far.bytes[0], wire::SNAPSHOT_FAR);
        assert_eq!((far.new, far.changed), (0, 1), "only the walker changed");
        // The client follows before it decodes.
        let stamp = SnapshotClient::peek_origin(&far.bytes).unwrap().unwrap();
        assert_eq!(stamp, origin);
        assert_eq!(stamp.delta_from(&OriginStamp::START), delta);
        client.shift_positions(&registry, stamp.delta_from(&OriginStamp::START));
        let update = client.decode(&far.bytes, &registry, &world).unwrap();
        assert_eq!(update.origin, Some(origin));
        let at = |id: u32| {
            let PropertyValue::Vec3(v) = client.values(NetId(id)).unwrap()[0].1[0] else {
                panic!("a vec3");
            };
            v
        };
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3);
        assert!(near(at(1), [953.0, 1.0, 5.0]), "{:?}", at(1));
        assert!(near(at(2), [1052.0, 0.0, -7.25]), "{:?}", at(2));
    }

    #[test]
    fn stale_and_unknown_baselines_are_refused() {
        let registry = registry();
        let world = World::new();
        let peer = PeerId(1);
        let mut server = Snapshotter::new();
        server.add_client(peer);
        let entities = vec![entity(1, Vec3::ZERO, 1, 1.0)];
        server.begin(&entities);
        let first = server.build(peer, 5, None, &entities, &registry, &world);
        let second = server.build(peer, 6, None, &entities, &registry, &world);
        server.ack(peer, 6);
        let delta = server.build(peer, 7, None, &entities, &registry, &world);

        let mut client = SnapshotClient::new();
        client.decode(&second.bytes, &registry, &world).unwrap();
        assert_eq!(
            client.decode(&first.bytes, &registry, &world).unwrap_err(),
            SnapshotError::Stale { tick: 5, latest: 6 }
        );
        let mut fresh = SnapshotClient::new();
        assert_eq!(
            fresh.decode(&delta.bytes, &registry, &world).unwrap_err(),
            SnapshotError::UnknownBaseline(6)
        );
        assert_eq!(
            fresh.decode(&encode_ack(3), &registry, &world).unwrap_err(),
            SnapshotError::NotASnapshot
        );
        assert!(matches!(
            client
                .decode(&delta.bytes[..3], &registry, &world)
                .unwrap_err(),
            SnapshotError::Decode(_)
        ));

        // Acks of ticks never sent, or older than the last, change nothing.
        server.ack(peer, 99);
        assert_eq!(server.acked(peer), Some(6));
        server.ack(peer, 5);
        assert_eq!(server.acked(peer), Some(6));
        assert_eq!(server.acked(PeerId(9)), None);
    }

    #[test]
    fn relevancy_follows_distance_owner_and_hysteresis() {
        let registry = registry();
        let world = World::new();
        let peer = PeerId(1);
        let mut server = Snapshotter::new();
        server.add_client(peer);
        let mut near = entity(1, Vec3::new(5.0, 0.0, 0.0), 1, 1.0);
        near.replicated.relevancy = Relevancy::Distance(10.0);
        let mut far = entity(2, Vec3::new(50.0, 0.0, 0.0), 2, 2.0);
        far.replicated.relevancy = Relevancy::Distance(10.0);
        let mut mine = entity(3, Vec3::new(500.0, 0.0, 0.0), 3, 3.0);
        mine.replicated.relevancy = Relevancy::OwnerOnly;
        mine.replicated.owner = Owner::Client(peer);
        let mut theirs = entity(4, Vec3::ZERO, 4, 4.0);
        theirs.replicated.relevancy = Relevancy::OwnerOnly;
        theirs.replicated.owner = Owner::Client(PeerId(2));
        let always = entity(5, Vec3::new(900.0, 0.0, 0.0), 5, 5.0);
        let mut entities = vec![near, far, mine, theirs, always];

        server.begin(&entities);
        let view = Some(Vec3::ZERO);
        let built = server.build(peer, 1, view, &entities, &registry, &world);
        let mut client = SnapshotClient::new();
        let update = client.decode(&built.bytes, &registry, &world).unwrap();
        assert_eq!(update.new, [NetId(1), NetId(3), NetId(5)]);

        // Without a view only the owned and always-relevant ones go.
        let mut other = Snapshotter::new();
        other.add_client(peer);
        other.begin(&entities);
        let built = other.build(peer, 1, None, &entities, &registry, &world);
        let update = SnapshotClient::new()
            .decode(&built.bytes, &registry, &world)
            .unwrap();
        assert_eq!(update.new, [NetId(3), NetId(5)]);

        // The near one drifts to 15 m: still relevant (hysteresis), then gone at 20 m.
        server.ack(peer, 1);
        entities[0].position = Vec3::new(15.0, 0.0, 0.0);
        server.begin(&entities);
        let built = server.build(peer, 2, view, &entities, &registry, &world);
        let update = client.decode(&built.bytes, &registry, &world).unwrap();
        assert!(update.new.is_empty());
        assert!(client.values(NetId(1)).is_some());
        server.ack(peer, 2);
        entities[0].position = Vec3::new(20.0, 0.0, 0.0);
        server.begin(&entities);
        let built = server.build(peer, 3, view, &entities, &registry, &world);
        client.decode(&built.bytes, &registry, &world).unwrap();
        assert!(client.values(NetId(1)).is_none(), "gone from the record");
        // A new entity at 15 m is not relevant: hysteresis only keeps what was.
        server.ack(peer, 3);
        entities.push({
            let mut e = entity(6, Vec3::new(15.0, 0.0, 0.0), 6, 6.0);
            e.replicated.relevancy = Relevancy::Distance(10.0);
            e
        });
        server.begin(&entities);
        let built = server.build(peer, 4, view, &entities, &registry, &world);
        let update = client.decode(&built.bytes, &registry, &world).unwrap();
        assert!(update.new.is_empty());
    }

    #[test]
    fn the_budget_defers_changes_by_priority() {
        let registry = registry();
        let world = World::new();
        let peer = PeerId(1);
        let mut server = Snapshotter::new();
        server.add_client(peer);
        let mut entities: Vec<ReplicatedEntity> = (1..=600)
            .map(|i| entity(i, Vec3::ZERO, i as i32, 1.0))
            .collect();
        entities[599].replicated.priority = 50.0;
        server.begin(&entities);
        let full = server.build(peer, 1, None, &entities, &registry, &world);
        assert_eq!(full.new, 600, "new entities always go");
        let mut client = SnapshotClient::new();
        client.decode(&full.bytes, &registry, &world).unwrap();
        server.ack(peer, 1);

        for e in &mut entities {
            e.values[0].1[0] = PropertyValue::I32(-1);
        }
        let delta = server.build(peer, 2, None, &entities, &registry, &world);
        assert!(
            delta.bytes.len() <= SNAPSHOT_BUDGET_BYTES + 8,
            "{} bytes",
            delta.bytes.len()
        );
        assert!(delta.changed > 50 && delta.deferred > 0, "{delta:?}");
        let update = client.decode(&delta.bytes, &registry, &world).unwrap();
        assert!(
            update.changes.iter().any(|c| c.id == NetId(600)),
            "the high-priority entity went first"
        );
        let sent_first = update.changes.len();

        // Deferred entities gained priority and go next; nothing is lost over time.
        server.ack(peer, 2);
        let mut got: std::collections::HashSet<NetId> =
            update.changes.iter().map(|c| c.id).collect();
        for tick in 3..40 {
            let delta = server.build(peer, tick, None, &entities, &registry, &world);
            let update = client.decode(&delta.bytes, &registry, &world).unwrap();
            got.extend(update.changes.iter().map(|c| c.id));
            server.ack(peer, tick);
            if delta.deferred == 0 {
                break;
            }
        }
        assert_eq!(got.len(), 600, "every change arrived");
        assert!(sent_first < 600);
        for id in 1..=600 {
            assert_eq!(
                client.values(NetId(id)).unwrap()[0].1[0],
                PropertyValue::I32(-1)
            );
        }
    }

    #[test]
    fn spawns_despawns_and_acks_round_trip() {
        let registry = registry();
        let world = World::new();
        let spawn = Spawn {
            tick: 42,
            id: NetId(ALLOCATED),
            owner: Owner::Client(PeerId(7)),
            prefab: "prefabs/box.ron".into(),
            values: vec![(0, vec![PropertyValue::I32(3), PropertyValue::F32(2.5)])],
        };
        let bytes = spawn.encode(&registry, &world);
        assert_eq!(wire::kind(&bytes), Some(wire::SPAWN));
        let (back, changes) = Spawn::decode(&bytes, &registry, &world).unwrap().unwrap();
        assert_eq!(back.tick, 42);
        assert_eq!(back.id, spawn.id);
        assert_eq!(back.owner, spawn.owner);
        assert_eq!(back.prefab, spawn.prefab);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].value, PropertyValue::I32(3));
        assert!(
            Spawn::decode(&bytes[..4], &registry, &world)
                .unwrap()
                .is_err()
        );

        let despawn = Despawn {
            tick: 43,
            id: NetId(9),
        };
        let bytes = despawn.encode();
        assert_eq!(Despawn::decode(&bytes).unwrap().unwrap(), despawn);
        assert!(Spawn::decode(&bytes, &registry, &world).is_none());
        assert!(Despawn::decode(&spawn.encode(&registry, &world)).is_none());

        assert_eq!(decode_ack(&encode_ack(1234)), Some(1234));
        assert_eq!(decode_ack(&bytes), None);
    }

    const ALLOCATED: u32 = crate::ids::ALLOCATED_IDS_START + 3;
}
