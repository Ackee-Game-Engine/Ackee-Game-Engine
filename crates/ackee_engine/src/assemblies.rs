//! Things built from parts, in the engine (ABI 1.67, ADR 0168): the parts are entities below the one
//! they are built on, each from its part's prefab, where the assembly has them.

use std::collections::BTreeMap;

use ackee_ecs::{Component, Entity, World};
use ackee_scene::hierarchy::set_parent;
use ackee_scene::{EngineRequests, PrefabRequest, Transform};
use ackee_script_host::{Assembly, PartModel, models_of};

/// The version of an assembly whose parts are there.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shown(u64);

impl Component for Shown {}

/// Before the frame's prefabs are spawned: parts that were put on since get their entities, and those
/// that were taken off lose them.
pub(crate) fn update_models(world: &mut World) {
    let mut stale: Vec<(Entity, u64)> = (world.query_ref::<(Entity, &Assembly)>())
        .filter(|(entity, own)| world.get::<Shown>(*entity) != Some(&Shown(own.version)))
        .map(|(entity, own)| (entity, own.version))
        .collect();
    // What lost its last part has no assembly.
    stale.extend(
        (world.query_ref::<(Entity, &Shown)>())
            .filter(|(entity, _)| !world.has::<Assembly>(*entity))
            .map(|(entity, _)| (entity, 0)),
    );
    stale.sort_unstable_by_key(|(entity, _)| entity.to_bits());
    for (entity, version) in stale {
        let mut there: BTreeMap<String, (String, Entity)> = BTreeMap::new();
        for (model, part) in world.query_ref::<(Entity, &PartModel)>() {
            if part.assembly == entity {
                there.insert(part.place.clone(), (part.prefab.clone(), model));
            }
        }
        let wanted = world.get::<Assembly>(entity).map(models_of);
        let mut new = Vec::new();
        for (place, prefab, at, rotation) in wanted.unwrap_or_default() {
            let transform = Transform {
                translation: at,
                rotation,
                ..Transform::default()
            };
            match there.get(&place) {
                Some((same, model)) if *same == prefab => {
                    if let Some(own) = world.get_mut::<Transform>(*model) {
                        (own.translation, own.rotation) = (at, rotation);
                    }
                    there.remove(&place);
                }
                _ => new.push((place, prefab, transform)),
            }
        }
        for (_, model) in there.into_values() {
            crate::game::despawn_entity(world, model);
        }
        for (place, prefab, transform) in new {
            let model = world.spawn_bundle(transform);
            let part = PartModel {
                assembly: entity,
                place,
                prefab: prefab.clone(),
            };
            let _ = world.insert(model, part);
            let _ = set_parent(world, model, Some(entity), false);
            if world.resource::<EngineRequests>().is_none() {
                world.insert_resource(EngineRequests::default());
            }
            let requests = (world.resource_mut::<EngineRequests>()).expect("inserted above");
            requests.prefabs.push(PrefabRequest {
                entity: model,
                path: prefab,
                transform,
            });
        }
        if world.has::<Assembly>(entity) {
            let _ = world.insert(entity, Shown(version));
        } else {
            world.remove::<Shown>(entity);
        }
    }
}
