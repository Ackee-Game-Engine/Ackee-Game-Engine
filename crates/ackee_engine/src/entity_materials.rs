//! Material parameters gameplay sets on one entity (Phase 74c, ADR 0117): the per-entity
//! parameter block, over the entity's material instance, as an Unreal dynamic material
//! instance works.
//!
//! The values are the [`EntityParameters`] component: simulation state, set by ABI 1.51's
//! `material_entity_parameter_*` calls with or without a renderer, replicated (the
//! `MaterialParameters` source in [`crate::replication`]) and so recorded into network replays.
//! Drawing them is the renderer's side: each frame before the world is drawn,
//! [`update_entity_materials`] gives an entity whose values changed a material of its own for
//! each graph material it wears (its mesh renderer's, its skinned mesh renderer's and its
//! further primitives'), a copy of the shared one, and sets its block
//! ([`Renderer::set_material_graph_parameters`]): the instance's values with the entity's over
//! them, by the graph's parameter names. An entity whose values are cleared (an empty
//! component, which still replicates) or which loses the component wears its shared
//! materials again, and its copies are freed; [`release`] does the same as it is despawned.
//!
//! Not yet: levels of detail with a material file of their own, virtual geometry, and a hot
//! reload of the shared material, which does not reach the copies until their values change.

use ackee_core::Handle;
use ackee_ecs::{Component, Entity, World};
use ackee_material::EntityParameters;
use ackee_render::{Material, MeshParts, MeshRenderer, Renderer, SkinnedMeshRenderer};

/// The graph materials an entity with its own parameters wears in place of its shared ones:
/// (shared, its own) per slot, and the values its own were last given.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OwnMaterials {
    pub swaps: Vec<(Handle<Material>, Handle<Material>)>,
    pub applied: EntityParameters,
}

impl Component for OwnMaterials {}

/// Sets one of an entity's parameters (a scalar parameter reads `value[0]`): false for a dead
/// entity, an empty name and a value that is not finite. Names its graphs lack are kept and
/// ignored when drawn.
pub fn set_parameter(world: &mut World, entity: Entity, name: &str, value: [f32; 4]) -> bool {
    if !world.is_alive(entity) || name.is_empty() || !value.iter().all(|v| v.is_finite()) {
        return false;
    }
    match world.get_mut::<EntityParameters>(entity) {
        Some(parameters) => parameters.set(name, value),
        None => {
            let mut parameters = EntityParameters::default();
            parameters.set(name, value);
            let _ = world.insert(entity, parameters);
        }
    }
    true
}

/// Drops an entity's own values: it draws with its instance's again. The component stays,
/// empty, so a client hears of the change. False for a dead entity.
pub fn clear_parameters(world: &mut World, entity: Entity) -> bool {
    if !world.is_alive(entity) {
        return false;
    }
    if let Some(parameters) = world.get_mut::<EntityParameters>(entity) {
        parameters.values.clear();
    }
    true
}

/// The shared materials an entity wears, in slot order: its mesh renderer's or skinned mesh
/// renderer's, then its further primitives'.
pub(crate) fn slots(world: &World, entity: Entity) -> Vec<Handle<Material>> {
    let mut out = Vec::new();
    if let Some(r) = world.get::<MeshRenderer>(entity) {
        out.push(r.material);
    } else if let Some(r) = world.get::<SkinnedMeshRenderer>(entity) {
        out.push(r.material);
    }
    if let Some(parts) = world.get::<MeshParts>(entity) {
        out.extend(parts.parts.iter().map(|p| p.material));
    }
    // A slot wearing its own copy answers with the shared material it copies.
    if let Some(own) = world.get::<OwnMaterials>(entity) {
        for handle in &mut out {
            if let Some((shared, _)) = own.swaps.iter().find(|(_, mine)| mine == handle) {
                *handle = *shared;
            }
        }
    }
    out
}

/// Puts `to` in every slot of the entity that wears `from`.
pub(crate) fn swap_slot(
    world: &mut World,
    entity: Entity,
    from: Handle<Material>,
    to: Handle<Material>,
) {
    if let Some(r) = world.get_mut::<MeshRenderer>(entity)
        && r.material == from
    {
        r.material = to;
    }
    if let Some(r) = world.get_mut::<SkinnedMeshRenderer>(entity)
        && r.material == from
    {
        r.material = to;
    }
    if let Some(parts) = world.get_mut::<MeshParts>(entity) {
        for part in &mut parts.parts {
            if part.material == from {
                part.material = to;
            }
        }
    }
}

/// A shared graph material's parameter by name: the instance's value, else the graph's
/// default (a scalar as `[x, 0, 0, 0]`). `None` where the material is not a graph's or its
/// graph has no such parameter.
fn shared_parameter(
    world: &World,
    renderer: &Renderer,
    material: Handle<Material>,
    name: &str,
) -> Option<[f32; 4]> {
    let graph = renderer.material_desc(material)?.graph?;
    let layout = crate::game::graph_layout(world, graph.id)?;
    let index = layout.iter().position(|p| p.name == name)?;
    let value = *graph.parameters.get(index)?;
    Some(if layout[index].vector {
        value
    } else {
        [value[0], 0.0, 0.0, 0.0]
    })
}

/// One of an entity's parameters as it draws: its own value, else its first graph material's
/// (the instance's, else the graph's default). `None` where it has neither: no own value and
/// no graph material with that parameter (and so always without a renderer, unless set).
pub fn parameter(world: &World, entity: Entity, name: &str) -> Option<[f32; 4]> {
    if let Some(value) = world
        .get::<EntityParameters>(entity)
        .and_then(|p| p.values.get(name))
    {
        return Some(*value);
    }
    let renderer = world.resource::<Renderer>()?;
    slots(world, entity)
        .into_iter()
        .find_map(|material| shared_parameter(world, renderer, material, name))
}

/// Gives the entity its shared materials back and frees its copies.
fn restore(world: &mut World, entity: Entity) {
    let Some(own) = world.get::<OwnMaterials>(entity).cloned() else {
        return;
    };
    let _ = world.remove::<OwnMaterials>(entity);
    for (shared, mine) in own.swaps {
        swap_slot(world, entity, mine, shared);
        if let Some(renderer) = world.resource_mut::<Renderer>() {
            renderer.remove_material(mine);
        }
    }
}

/// What the engine runs for an entity about to be despawned, before its materials are given
/// back: its shared materials go back on, so their counts are right, and its copies are freed.
pub fn release(world: &mut World, entity: Entity) {
    restore(world, entity);
}

/// Brings every entity's own materials up to date with its values: the renderer's side of
/// [`EntityParameters`]. Run each frame before the world is drawn; nothing without a renderer.
pub fn update_entity_materials(world: &mut World) {
    if world.resource::<Renderer>().is_none() {
        return;
    }
    // Entities that lost their values, or whose values are empty: their shared ones again.
    let stale: Vec<Entity> = world
        .query_ref::<(Entity, &OwnMaterials)>()
        .map(|(e, _)| e)
        .filter(|&e| {
            world
                .get::<EntityParameters>(e)
                .is_none_or(|p| p.values.is_empty())
        })
        .collect();
    for entity in stale {
        restore(world, entity);
    }
    let mut changed: Vec<(Entity, EntityParameters)> = world
        .query_ref::<(Entity, &EntityParameters)>()
        .filter(|(_, p)| !p.values.is_empty())
        .filter(|(e, p)| {
            world
                .get::<OwnMaterials>(*e)
                .is_none_or(|own| own.applied != **p)
        })
        .map(|(e, p)| (e, p.clone()))
        .collect();
    changed.sort_by_key(|(e, _)| e.to_bits());
    for (entity, values) in changed {
        apply(world, entity, values);
    }
}

/// Gives one entity a copy of each graph material it wears, with its values over them.
fn apply(world: &mut World, entity: Entity, values: EntityParameters) {
    let mut own = world
        .get::<OwnMaterials>(entity)
        .cloned()
        .unwrap_or_default();
    for shared in slots(world, entity) {
        let Some(renderer) = world.resource::<Renderer>() else {
            return;
        };
        let Some(desc) = renderer.material_desc(shared).copied() else {
            continue;
        };
        let Some(graph) = desc.graph else {
            continue;
        };
        let Some(layout) = crate::game::graph_layout(world, graph.id) else {
            continue;
        };
        let mut block = graph.parameters;
        for (name, value) in &values.values {
            if let Some(index) = layout.iter().position(|p| p.name == *name)
                && let Some(slot) = block.get_mut(index)
            {
                *slot = if layout[index].vector {
                    *value
                } else {
                    [value[0], 0.0, 0.0, 0.0]
                };
            }
        }
        let renderer = world.resource_mut::<Renderer>().expect("checked above");
        let mine = match own.swaps.iter().find(|(s, _)| *s == shared) {
            Some(&(_, mine)) => mine,
            None => {
                let mine = renderer.create_material(desc);
                own.swaps.push((shared, mine));
                mine
            }
        };
        renderer.set_material_graph_parameters(mine, &block);
        swap_slot(world, entity, shared, mine);
    }
    own.applied = values;
    let _ = world.insert(entity, own);
}
