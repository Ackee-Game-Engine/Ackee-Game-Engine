//! Data layers (Phase 77d): content switched on and off as a whole, in the editor and while
//! playing, and the same on every machine of a networked game.
//!
//! A scene's `world_partition` section declares its data layers and whether each starts on; an
//! entity's `data_layer` names the one it belongs to. While a layer is off its entities are not
//! in the world -- not hidden: not there, so nothing collides with them, finds them or ticks
//! them. They are held back as descriptions ([`withhold`]) when a scene, a sub-level or a grid
//! cell spawns, and come back with their ids when the layer is switched on ([`set_active`]);
//! switching it off takes them away again and keeps where they had got to (their transforms)
//! for next time. A layer that is switched is written into the scene's own section as well, so
//! a save keeps the switch, and a save keeps the held-back entities too.
//!
//! **Networked.** Only the server switches layers. It sends the whole set ([`DataLayers`]'s
//! state) with the tick it switched on, and a client switches its own on the frame its world
//! reaches that tick (`netplay::data_layers`): its night props arrive on the same tick as the
//! server's, from its own copy of the scene, with the ids the server's have. A switch a client
//! makes itself is refused. Entities that replicate are matched by their ids as level entities
//! always are, so a layer may hold either kind.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_ecs::{Component, Entity, World};
use ackee_scene::far_field::WorldPartitionDesc;
use ackee_scene::format::{EntityDesc, SceneFile, TransformDesc};
use ackee_scene::ids::namespace_of;
use ackee_scene::{SceneEntity, SceneId, Transform};

use crate::game::GameAssets;

/// The data layer an entity belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataLayerMember(pub String);

impl Component for DataLayerMember {}

/// The scene's data layers, which are on, and the entities held back. A world resource.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DataLayers {
    /// Every declared layer and whether it is on, by name.
    pub layers: BTreeMap<String, bool>,
    /// Entities held back, by the namespace their scene is in.
    withheld: BTreeMap<u64, Vec<EntityDesc>>,
    /// Counts the switches: a change a networked server sends.
    pub generation: u64,
}

impl DataLayers {
    /// Whether a layer is on: `None` for a layer the scene does not declare.
    pub fn active(&self, name: &str) -> Option<bool> {
        self.layers.get(name).copied()
    }

    /// How many entities (top-level) are held back, in every namespace.
    pub fn withheld_count(&self) -> usize {
        self.withheld.values().map(Vec::len).sum()
    }

    /// The layers that are on, in name order.
    pub fn active_names(&self) -> Vec<String> {
        self.layers
            .iter()
            .filter(|(_, on)| **on)
            .map(|(name, _)| name.clone())
            .collect()
    }
}

/// Sets the scene's layers up as it spawns, from its section; a scene without one has none.
pub fn install(world: &mut World, settings: Option<&WorldPartitionDesc>) {
    let Some(settings) = settings.filter(|s| !s.data_layers.is_empty()) else {
        world.remove_resource::<DataLayers>();
        return;
    };
    world.insert_resource(DataLayers {
        layers: settings
            .data_layers
            .iter()
            .map(|l| (l.name.clone(), l.active))
            .collect(),
        withheld: BTreeMap::new(),
        generation: 0,
    });
}

/// Takes the top-level entities of layers that are off out of a scene about to spawn in
/// `namespace`, and keeps them. A layer the scene does not declare is taken as on.
pub fn withhold(world: &mut World, scene: &mut SceneFile, namespace: u64) {
    let Some(layers) = world.resource_mut::<DataLayers>() else {
        return;
    };
    let (kept, held): (Vec<EntityDesc>, Vec<EntityDesc>) = std::mem::take(&mut scene.entities)
        .into_iter()
        .partition(|e| {
            e.data_layer
                .as_deref()
                .is_none_or(|l| layers.layers.get(l).copied().unwrap_or(true))
        });
    scene.entities = kept;
    for desc in held {
        // A save's held-back entities carry their own namespace.
        let ns = desc.id.map_or(namespace, |id| match namespace_of(id) {
            0 => namespace,
            n => n,
        });
        layers.withheld.entry(ns).or_default().push(desc);
    }
}

/// Forgets what a namespace's scene held back: the scene has gone.
pub fn forget_namespace(world: &mut World, namespace: u64) {
    if let Some(layers) = world.resource_mut::<DataLayers>() {
        layers.withheld.remove(&namespace);
    }
}

/// The entities held back, for a save: with their ids, in namespace order.
pub fn withheld_descs(world: &World) -> Vec<EntityDesc> {
    world
        .resource::<DataLayers>()
        .map(|l| l.withheld.values().flatten().cloned().collect())
        .unwrap_or_default()
}

/// Whether a layer is on: `None` for one the scene does not declare.
pub fn is_active(world: &World, name: &str) -> Option<bool> {
    world.resource::<DataLayers>()?.active(name)
}

/// Switches a layer on or off: its entities come into the world or leave it at the end of this
/// call. False for a layer the scene does not declare, and on a networked client, whose layers
/// are the server's.
pub fn set_active(world: &mut World, name: &str, on: bool) -> bool {
    if world
        .resource::<ackee_net::NetRole>()
        .is_some_and(|r| !r.has_authority())
    {
        return false;
    }
    apply(world, name, on)
}

/// The switches gameplay asked for this frame (ABI 1.51's `data_layer_set`), applied in order
/// at the end of it by [`apply_switches`]: a script's callback cannot take entities out of the
/// world under the scripts running it. A world resource.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DataLayerSwitches(pub Vec<(String, bool)>);

/// Asks for a layer to be switched at the end of the frame. False for a layer the scene does
/// not declare, and on a networked client, as [`set_active`].
pub fn request_switch(world: &mut World, name: &str, on: bool) -> bool {
    if world
        .resource::<ackee_net::NetRole>()
        .is_some_and(|r| !r.has_authority())
        || is_active(world, name).is_none()
    {
        return false;
    }
    if world.resource::<DataLayerSwitches>().is_none() {
        world.insert_resource(DataLayerSwitches::default());
    }
    if let Some(switches) = world.resource_mut::<DataLayerSwitches>() {
        switches.0.push((name.to_owned(), on));
    }
    true
}

/// Whether a layer is on once this frame's switches are made: the last one asked for, else
/// [`is_active`].
pub fn requested_or_active(world: &World, name: &str) -> Option<bool> {
    let active = is_active(world, name)?;
    let asked = world
        .resource::<DataLayerSwitches>()
        .and_then(|s| s.0.iter().rev().find(|(n, _)| n == name).map(|(_, on)| *on));
    Some(asked.unwrap_or(active))
}

/// Makes the switches gameplay asked for this frame, in order ([`set_active`] each). The
/// engine runs it with the frame's other requests, after the scripts.
pub fn apply_switches(world: &mut World) {
    let Some(switches) = world.remove_resource::<DataLayerSwitches>() else {
        return;
    };
    for (name, on) in switches.0 {
        set_active(world, &name, on);
    }
}

/// Makes the layers that are on exactly `on`, switching each that differs: what a client does
/// with the server's set.
pub(crate) fn apply_set(world: &mut World, on: &[String]) {
    let Some(layers) = world.resource::<DataLayers>() else {
        return;
    };
    let changes: Vec<(String, bool)> = layers
        .layers
        .iter()
        .filter(|(name, active)| on.contains(name) != **active)
        .map(|(name, active)| (name.clone(), !*active))
        .collect();
    for (name, active) in changes {
        apply(world, &name, active);
    }
}

fn apply(world: &mut World, name: &str, on: bool) -> bool {
    let Some(layers) = world.resource::<DataLayers>() else {
        return false;
    };
    match layers.active(name) {
        None => return false,
        Some(now) if now == on => return true,
        Some(_) => {}
    }
    // The state first: what comes back spawns through the same hold-back as a scene does.
    let layers = world.resource_mut::<DataLayers>().expect("checked above");
    layers.layers.insert(name.to_owned(), on);
    layers.generation += 1;
    if on {
        bring_back(world, name);
    } else {
        take_away(world, name);
    }
    remember_in_scene(world, name, on);
    ackee_core::log::info!(layer = %name, on, "data layer switched");
    true
}

/// The entity's description as it stands: what it was spawned from, at its transform now (in
/// absolute metres, as a scene file is), with its children.
fn describe(world: &World, entity: Entity) -> Option<EntityDesc> {
    let mut desc = world.get::<SceneEntity>(entity)?.source.clone();
    desc.id = world.get::<SceneId>(entity).map(|id| id.0);
    if let Some(transform) = world.get::<Transform>(entity) {
        let mut transform = *transform;
        if ackee_scene::hierarchy::parent(world, entity).is_none()
            && let Some(origin) = world
                .resource::<ackee_scene::world_origin::WorldOrigin>()
                .filter(|o| o.moved())
        {
            let [x, y, z] = origin.absolute(transform.translation);
            transform.translation = ackee_core::math::Vec3::new(x as f32, y as f32, z as f32);
        }
        desc.transform = TransformDesc::from_transform(&transform);
    }
    for &child in ackee_scene::hierarchy::children(world, entity) {
        if let Some(child) = describe(world, child) {
            desc.children.push(child);
        }
    }
    Some(desc)
}

fn take_away(world: &mut World, name: &str) {
    let mut members: Vec<Entity> = world
        .query_ref::<(Entity, &DataLayerMember)>()
        .filter(|(_, m)| m.0 == name)
        .map(|(e, _)| e)
        .filter(|&e| {
            ackee_scene::hierarchy::parent(world, e)
                .is_none_or(|p| world.get::<DataLayerMember>(p).is_none_or(|m| m.0 != name))
        })
        .collect();
    members.sort_by_key(|e| world.get::<SceneId>(*e).map_or(u64::MAX, |id| id.0));
    for entity in members {
        let Some(desc) = describe(world, entity) else {
            continue;
        };
        let namespace = desc.id.map_or(0, namespace_of);
        if world.resource::<ackee_script_host::ScriptHost>().is_some() {
            world.resource_scope::<ackee_script_host::ScriptHost, _>(|world, host| {
                host.despawn(world, entity);
            });
        } else {
            crate::game::despawn_entity(world, entity);
        }
        if let Some(layers) = world.resource_mut::<DataLayers>() {
            layers.withheld.entry(namespace).or_default().push(desc);
        }
    }
}

fn bring_back(world: &mut World, name: &str) {
    let root = world
        .resource::<GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    let Some(layers) = world.resource_mut::<DataLayers>() else {
        return;
    };
    let mut back: Vec<(u64, Vec<EntityDesc>)> = Vec::new();
    for (namespace, held) in layers.withheld.iter_mut() {
        let (theirs, rest): (Vec<_>, Vec<_>) = std::mem::take(held)
            .into_iter()
            .partition(|d| d.data_layer.as_deref() == Some(name));
        *held = rest;
        if !theirs.is_empty() {
            back.push((*namespace, theirs));
        }
    }
    layers.withheld.retain(|_, held| !held.is_empty());
    for (namespace, entities) in back {
        spawn_back(world, namespace, entities, &root);
    }
}

fn spawn_back(world: &mut World, namespace: u64, entities: Vec<EntityDesc>, root: &Path) {
    let scene = SceneFile {
        entities,
        ..Default::default()
    };
    if let Some(map) = world.resource_mut::<ackee_scene::EntityMap>() {
        for desc in &scene.entities {
            desc.visit(&mut |e| {
                if let Some(id) = e.id {
                    map.reserve(id);
                }
            });
        }
    }
    // Their ids are written whole (a namespace's included), so the main namespace spawns them
    // as they are.
    let unqualified = SceneFile {
        entities: scene
            .entities
            .iter()
            .map(|d| {
                let mut d = d.clone();
                d.visit_mut(&mut |e| {
                    if let Some(id) = e.id.as_mut() {
                        *id &= (1u64 << ackee_scene::ids::NAMESPACE_SHIFT) - 1;
                    }
                });
                d
            })
            .collect(),
        ..Default::default()
    };
    if let Err(error) = crate::added_scenes::spawn_added(world, &unqualified, root, namespace) {
        ackee_core::log::error!(%error, "a data layer's entities could not come back");
    }
}

/// Writes a layer's switch into the scene's section, where a save finds it.
fn remember_in_scene(world: &mut World, name: &str, on: bool) {
    let holders: Vec<Entity> = world
        .query_ref::<(Entity, &SceneEntity)>()
        .filter(|(_, s)| s.source.world_partition.is_some())
        .map(|(e, _)| e)
        .collect();
    for entity in holders {
        if let Some(scene) = world.get_mut::<SceneEntity>(entity)
            && let Some(partition) = scene.source.world_partition.as_mut()
            && let Some(layer) = partition.data_layers.iter_mut().find(|l| l.name == name)
        {
            layer.active = on;
        }
    }
}
