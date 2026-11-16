//! Data components and module resources in scenes and saves (Phase 26).
//!
//! A data component is a component like any other in a scene file: `(type: "module.Type",
//! properties: {...})` on an entity, spawned through the script host as behaviours are. What this
//! module adds is what scenes cannot express through entities: a save records the data
//! components an entity has *now* (systems and commands add and remove them as the game runs),
//! and the module resources' values, which a scene may also set to start from.

use std::collections::BTreeMap;

use ackee_ecs::{Entity, World};
use ackee_reflect::FieldFlags;
use ackee_scene::SceneId;
use ackee_scene::format::{ComponentDesc, EntityDesc, PropertyLiteral};
use ackee_script_host::ScriptHost;

/// A value's entity references as the scene's ids, for writing it to a file.
fn literal(
    world: &World,
    value: &ackee_reflect::PropertyValue,
    ty: &ackee_reflect::TypeDesc,
) -> Option<PropertyLiteral> {
    PropertyLiteral::from_value_resolving(value, ty, &|bits| {
        let target = Entity::from_bits(bits);
        world
            .is_alive(target)
            .then(|| world.get::<SceneId>(target).map(|id| id.0))
            .flatten()
    })
}

/// Brings an entity's description up to date with the data components it has now: the ones it
/// lost go from the list, the ones it gained join it, and every one's fields are its current
/// values (transient ones left out).
pub fn capture_data_components(
    world: &World,
    host: &ScriptHost,
    entity: Entity,
    desc: &mut EntityDesc,
) {
    desc.components.retain(|component| {
        let Ok(name) = host.resolve_type(&component.type_name) else {
            return true;
        };
        !host.is_data_type(&name) || host.has_script(world, entity, &name)
    });
    for name in host.data_type_names() {
        if !host.has_script(world, entity, &name) {
            continue;
        }
        let fields = host.fields(&name);
        let mut properties = BTreeMap::new();
        for (property, value) in host.properties(world, entity, &name) {
            let Some(field) = fields.iter().find(|f| f.name == property) else {
                continue;
            };
            if field.meta.flags.contains(FieldFlags::TRANSIENT) {
                continue;
            }
            if let Some(literal) = literal(world, &value, &field.ty) {
                properties.insert(property, literal);
            }
        }
        match desc
            .components
            .iter_mut()
            .find(|c| host.resolve_type(&c.type_name).is_ok_and(|n| n == name))
        {
            Some(component) => component.properties = properties,
            None => desc.components.push(ComponentDesc {
                type_name: name,
                properties,
            }),
        }
    }
}

/// Every module resource's value, by field, for a save.
pub fn capture_resources(world: &World) -> BTreeMap<String, BTreeMap<String, PropertyLiteral>> {
    let Some(host) = world.resource::<ScriptHost>() else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for name in host.resource_names() {
        let fields = host.resource_fields(&name);
        let mut properties = BTreeMap::new();
        for (property, value) in host.resource_properties(world, &name) {
            let Some(field) = fields.iter().find(|f| f.name == property) else {
                continue;
            };
            if field.meta.flags.contains(FieldFlags::TRANSIENT) {
                continue;
            }
            if let Some(literal) = literal(world, &value, &field.ty) {
                properties.insert(property, literal);
            }
        }
        out.insert(name, properties);
    }
    out
}

/// Sets module resources to a scene's or a save's values, after its entities spawned (so an
/// entity field can name one of them). A resource no module declares is kept in the file's
/// data and warned about; a field it lacks is skipped.
pub fn apply_resources(
    world: &mut World,
    resources: &BTreeMap<String, BTreeMap<String, PropertyLiteral>>,
) {
    if resources.is_empty() || world.resource::<ScriptHost>().is_none() {
        return;
    }
    world.resource_scope::<ScriptHost, _>(|world, host| {
        for (name, properties) in resources {
            let fields = host.resource_fields(name);
            if fields.is_empty() && !host.resource_names().contains(name) {
                ackee_core::log::warn!(resource = %name, "the scene sets a resource no module declares");
                continue;
            }
            for (property, literal) in properties {
                let Some(field) = fields.iter().find(|f| &f.name == property) else {
                    ackee_core::log::warn!(resource = %name, property, "unknown resource field in scene");
                    continue;
                };
                let value = literal.to_value_resolving(&field.ty, &|id| {
                    ackee_scene::ids::entity_for_id(world, id).map(Entity::to_bits)
                });
                match value {
                    Some(value) => {
                        if let Err(error) = host.set_resource_property(world, name, property, value) {
                            ackee_core::log::warn!(resource = %name, %error, "a resource field was not set");
                        }
                    }
                    None => ackee_core::log::warn!(resource = %name, property, "resource field has the wrong type"),
                }
            }
        }
    });
}

/// Set once a scene has set the module resources (Phase 87d): from then on a scene change keeps
/// the persistent ones, and only the first scene of a run (or a save) sets them.
#[derive(Debug, Default, Clone, Copy)]
pub struct PersistentResourcesSet;

/// What of a scene's `resources` map applies: all of it for the first scene of a run or a save,
/// and after that all but the persistent resources, which keep the values they had.
pub fn scene_resources(
    world: &World,
    resources: &BTreeMap<String, BTreeMap<String, PropertyLiteral>>,
) -> BTreeMap<String, BTreeMap<String, PropertyLiteral>> {
    let (Some(host), Some(_)) = (
        world.resource::<ScriptHost>(),
        world.resource::<PersistentResourcesSet>(),
    ) else {
        return resources.clone();
    };
    resources
        .iter()
        .filter(|(name, _)| !host.resource_persistent(name))
        .map(|(name, fields)| (name.clone(), fields.clone()))
        .collect()
}

/// Puts the module resources back to their defaults, as a scene change clears the globals:
/// all but the persistent ones, or every one with `persistent_too` (a save is about to set
/// them all).
pub fn reset_resources(world: &mut World, persistent_too: bool) {
    if world.resource::<ScriptHost>().is_none() {
        return;
    }
    world.resource_scope::<ScriptHost, _>(|world, host| {
        host.reset_resources(world, persistent_too);
    });
}
