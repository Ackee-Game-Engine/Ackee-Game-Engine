//! Network identities: the 32-bit ids entities are known by on the wire.
//!
//! Level entities get their [`NetId`] from their authored [`SceneId`], so a server and its
//! clients agree on them without a spawn message. Everything else (prefab children and
//! entities spawned while playing) gets an id the server allocates, from
//! [`ALLOCATED_IDS_START`] up; clients learn those from spawn messages. The parts of a prefab a
//! client spawns for the server (its children) get ids of the client's own, from
//! [`LOCAL_IDS_START`] up, so they never take an id the server will send later. Entity
//! references travel as `NetId`s, and [`NetEntityMap`] turns them back into entities.

use std::collections::HashMap;

use ackee_ecs::{Component, Entity, With, Without, World};
use ackee_scene::SceneId;

/// The first id a server allocates. Derived ids (from authored scene ids) are below it.
pub const ALLOCATED_IDS_START: u32 = 1 << 31;

/// The first id a client gives an entity of its own that the server never names: the parts of
/// a prefab the server spawned (its children), whose ids on the server the client cannot know.
/// A server would have to allocate a billion ids to reach it, so a spawn that arrives later
/// never finds its id already taken by one of these.
pub const LOCAL_IDS_START: u32 = ALLOCATED_IDS_START + (1 << 30);

/// Bits of a derived id that hold the authored id within its scene; the scene's namespace is
/// above them (Phase 43).
pub const DERIVED_LOCAL_BITS: u32 = 24;

/// The last added-scene namespace whose authored ids derive: the namespace and the local id
/// together stay below [`ALLOCATED_IDS_START`].
pub const MAX_DERIVED_NAMESPACE: u64 = (1 << (31 - DERIVED_LOCAL_BITS)) - 1;

/// An entity's identity on the network. Never 0, which means "no entity" in messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NetId(pub u32);

impl Component for NetId {}

impl NetId {
    /// "No entity" in messages.
    pub const NONE: NetId = NetId(0);

    /// The id a level entity with an authored scene id gets on every machine, or `None` for
    /// runtime scene ids and authored ids too big for [`DERIVED_LOCAL_BITS`] bits (the editor
    /// numbers from 1 and never gets near).
    ///
    /// An entity of an added scene (Phase 43, `ackee_scene::ids`) has its scene's namespace in
    /// its id's high bits; here the namespace goes above the local id's 24 bits, so the server
    /// and its clients, having added the same scenes in the same namespaces, agree on these too
    /// without a spawn message. Namespaces up to [`MAX_DERIVED_NAMESPACE`] derive.
    pub fn derived(scene_id: SceneId) -> Option<NetId> {
        let namespace = ackee_scene::ids::namespace_of(scene_id.0);
        let local = scene_id.0 & ((1 << ackee_scene::ids::NAMESPACE_SHIFT) - 1);
        (local != 0 && local < 1 << DERIVED_LOCAL_BITS && namespace <= MAX_DERIVED_NAMESPACE)
            .then_some(NetId(((namespace << DERIVED_LOCAL_BITS) | local) as u32))
    }

    /// Whether a server allocated this id (as opposed to deriving it from a scene id).
    pub fn is_allocated(self) -> bool {
        self.0 >= ALLOCATED_IDS_START
    }
}

/// Finds entities by [`NetId`] and allocates new ids. A world resource.
#[derive(Debug, Clone, Default)]
pub struct NetEntityMap {
    entities: HashMap<NetId, Entity>,
    next_allocated: u32,
    next_local: u32,
}

impl NetEntityMap {
    /// The live entity with `id`, if it still carries it.
    pub fn entity(&self, world: &World, id: NetId) -> Option<Entity> {
        let entity = *self.entities.get(&id)?;
        (world.get::<NetId>(entity) == Some(&id)).then_some(entity)
    }

    /// A fresh allocated id.
    pub fn allocate(&mut self) -> NetId {
        let id = NetId(ALLOCATED_IDS_START + self.next_allocated);
        self.next_allocated += 1;
        id
    }

    /// A fresh id from [`LOCAL_IDS_START`] up, for an entity only this client knows.
    pub fn allocate_local(&mut self) -> NetId {
        let id = NetId(LOCAL_IDS_START + self.next_local);
        self.next_local += 1;
        id
    }

    /// Makes sure [`allocate`](Self::allocate) never returns `id` (for ids a server sent).
    pub fn reserve(&mut self, id: NetId) {
        if id.is_allocated() && id.0 < LOCAL_IDS_START {
            self.next_allocated = self.next_allocated.max(id.0 - ALLOCATED_IDS_START + 1);
        }
    }

    /// Records that `entity` has `id`.
    pub fn insert(&mut self, id: NetId, entity: Entity) {
        self.reserve(id);
        self.entities.insert(id, entity);
    }

    pub fn remove(&mut self, id: NetId) -> Option<Entity> {
        self.entities.remove(&id)
    }

    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    /// Every id and its entity, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (NetId, Entity)> + '_ {
        self.entities.iter().map(|(&id, &entity)| (id, entity))
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Starts over after a scene was replaced: entities that are gone are forgotten and their
    /// ids are free again, so the next ones are numbered as in a world that has just started.
    /// What is still there keeps its id.
    pub fn begin_again(&mut self, world: &World) {
        let before = std::mem::take(self);
        for (id, entity) in before.iter() {
            if before.entity(world, id).is_some() {
                self.insert(id, entity);
            }
        }
    }
}

/// Gives `entity` a [`NetId`] (derived from its authored scene id, or allocated) and returns
/// it; `None` for an entity without a [`SceneId`]. An entity that already has one keeps it.
pub fn assign_net_id(world: &mut World, entity: Entity) -> Option<NetId> {
    if let Some(id) = world.get::<NetId>(entity) {
        return Some(*id);
    }
    let scene_id = *world.get::<SceneId>(entity)?;
    if world.resource::<NetEntityMap>().is_none() {
        world.insert_resource(NetEntityMap::default());
    }
    let derived = NetId::derived(scene_id).filter(|&id| {
        let map = world.resource::<NetEntityMap>().expect("inserted above");
        let free = map.entity(world, id).is_none_or(|other| other == entity);
        if !free {
            ackee_core::log::warn!(
                id = id.0,
                "two entities derive the same net id; allocating one instead"
            );
        }
        free
    });
    let map = world
        .resource_mut::<NetEntityMap>()
        .expect("inserted above");
    let id = derived.unwrap_or_else(|| map.allocate());
    map.insert(id, entity);
    let _ = world.insert(entity, id);
    Some(id)
}

/// Gives every entity with a [`SceneId`] and no [`NetId`] one, in scene id order (so a
/// server and a client that loaded the same scene allocate the same ids). A game system;
/// returns how many ids were assigned.
pub fn assign_net_ids(world: &mut World) -> usize {
    let mut pending: Vec<(u64, Entity)> = world
        .query_ref_filtered::<(Entity, &SceneId), (With<SceneId>, Without<NetId>)>()
        .map(|(entity, id)| (id.0, entity))
        .collect();
    pending.sort_unstable_by_key(|(id, _)| *id);
    let mut assigned = 0;
    for (_, entity) in pending {
        if assign_net_id(world, entity).is_some() {
            assigned += 1;
        }
    }
    assigned
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_scene::ids::RUNTIME_IDS_START;

    #[test]
    fn authored_ids_derive_and_runtime_ids_do_not() {
        assert_eq!(NetId::derived(SceneId(7)), Some(NetId(7)));
        assert_eq!(NetId::derived(SceneId(0)), None);
        assert_eq!(NetId::derived(SceneId(RUNTIME_IDS_START)), None);
        assert_eq!(
            NetId::derived(SceneId(u64::from(ALLOCATED_IDS_START))),
            None
        );
        assert_eq!(NetId::derived(SceneId(1 << DERIVED_LOCAL_BITS)), None);
        // An added scene's entity 7, in namespace 2.
        let added = ackee_scene::ids::namespaced(7, 2);
        assert_eq!(NetId::derived(SceneId(added)), Some(NetId((2 << 24) | 7)));
        assert!(!NetId((2 << 24) | 7).is_allocated());
        let last = ackee_scene::ids::namespaced((1 << 24) - 1, MAX_DERIVED_NAMESPACE);
        assert!(NetId::derived(SceneId(last)).is_some_and(|id| !id.is_allocated()));
        let beyond = ackee_scene::ids::namespaced(7, MAX_DERIVED_NAMESPACE + 1);
        assert_eq!(NetId::derived(SceneId(beyond)), None);
        // An added scene's runtime ids do not derive.
        let runtime = (2 << ackee_scene::ids::NAMESPACE_SHIFT) | RUNTIME_IDS_START;
        assert_eq!(NetId::derived(SceneId(runtime)), None);
        assert!(!NetId(7).is_allocated());
        assert!(NetId(ALLOCATED_IDS_START).is_allocated());
    }

    #[test]
    fn the_map_allocates_past_reserved_ids() {
        let mut map = NetEntityMap::default();
        assert_eq!(map.allocate(), NetId(ALLOCATED_IDS_START));
        map.reserve(NetId(ALLOCATED_IDS_START + 5));
        assert_eq!(map.allocate(), NetId(ALLOCATED_IDS_START + 6));
        map.reserve(NetId(3));
        assert_eq!(
            map.allocate(),
            NetId(ALLOCATED_IDS_START + 7),
            "derived ids are separate"
        );
        // A client's own ids are another range again, and do not move the shared one.
        assert_eq!(map.allocate_local(), NetId(LOCAL_IDS_START));
        map.insert(NetId(LOCAL_IDS_START + 9), Entity::from_bits(1));
        assert_eq!(map.allocate(), NetId(ALLOCATED_IDS_START + 8));
        assert_eq!(map.allocate_local(), NetId(LOCAL_IDS_START + 1));
        assert!(NetId(LOCAL_IDS_START).is_allocated());
    }

    #[test]
    fn entities_get_ids_in_scene_id_order() {
        let mut world = World::new();
        let late = world.spawn();
        let _ = world.insert(late, SceneId(RUNTIME_IDS_START + 1));
        let early = world.spawn();
        let _ = world.insert(early, SceneId(RUNTIME_IDS_START));
        let authored = world.spawn();
        let _ = world.insert(authored, SceneId(42));
        let plain = world.spawn();

        assert_eq!(assign_net_ids(&mut world), 3);
        assert_eq!(world.get::<NetId>(authored), Some(&NetId(42)));
        assert_eq!(world.get::<NetId>(early), Some(&NetId(ALLOCATED_IDS_START)));
        assert_eq!(
            world.get::<NetId>(late),
            Some(&NetId(ALLOCATED_IDS_START + 1))
        );
        assert_eq!(world.get::<NetId>(plain), None);
        assert_eq!(assign_net_ids(&mut world), 0, "nothing left to assign");

        let map = world.resource::<NetEntityMap>().unwrap();
        assert_eq!(map.len(), 3);
        assert_eq!(map.entity(&world, NetId(42)), Some(authored));
        assert_eq!(map.entity(&world, NetId(1)), None);
        assert_eq!(assign_net_id(&mut world, plain), None);
        assert_eq!(assign_net_id(&mut world, authored), Some(NetId(42)));
    }

    #[test]
    fn a_duplicate_authored_id_falls_back_to_allocation() {
        let mut world = World::new();
        let a = world.spawn();
        let _ = world.insert(a, SceneId(9));
        let b = world.spawn();
        let _ = world.insert(b, SceneId(9));
        assign_net_ids(&mut world);
        assert_eq!(world.get::<NetId>(a), Some(&NetId(9)));
        assert_eq!(world.get::<NetId>(b), Some(&NetId(ALLOCATED_IDS_START)));

        // A despawned entity's id can be found no more.
        world.despawn(a);
        let map = world.resource::<NetEntityMap>().unwrap();
        assert_eq!(map.entity(&world, NetId(9)), None);

        // Over a scene change what is left keeps its id, and the rest begin again.
        let mut map = map.clone();
        map.begin_again(&world);
        assert_eq!(map.len(), 1);
        assert_eq!(map.allocate(), NetId(ALLOCATED_IDS_START + 1));
        world.despawn(b);
        map.begin_again(&world);
        assert!(map.is_empty());
        assert_eq!(map.allocate(), NetId(ALLOCATED_IDS_START));
    }
}
