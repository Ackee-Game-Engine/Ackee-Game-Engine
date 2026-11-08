//! ABI 1.51 engine function (Phase 91): a prefab spawned with fields of its gameplay components
//! set before their first tick.
//!
//! A spawned prefab's components do not exist until the engine instantiates it at the end of the
//! frame, so `component_set_field` straight after `spawn_prefab` finds nothing to set. The call
//! checks every field against the host's types at once (so a mistake answers null, nothing
//! spawned), queues the prefab as `spawn_prefab` does, and keeps the values in
//! [`PrefabOverrides`] under the new entity; the engine sets them right after it adds the
//! prefab's components, before any of them begins to play or ticks.

use std::collections::BTreeMap;

use ackee_abi_core::{Texts, Value, Values};
use ackee_ecs::{Entity, World};
use ackee_reflect::{PropertyValue, TypeDesc};
use ackee_scene::PrefabRequest;
use ackee_script_api::*;

use crate::api::{HostState, from_abi_transform};
use crate::values::property_of;
use crate::{ScriptHost, to_abi_entity};

/// One field to set on a prefab's gameplay component as it is added: the component's type as
/// the host names it, the field, and the value (already of the field's type).
#[derive(Debug, Clone, PartialEq)]
pub struct FieldOverride {
    pub component: String,
    pub field: String,
    pub value: PropertyValue,
}

/// The fields waiting for the prefabs spawned this frame, by entity (bits). A world resource the
/// engine empties as it instantiates each prefab ([`PrefabOverrides::take`]).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PrefabOverrides(pub BTreeMap<u64, Vec<FieldOverride>>);

impl PrefabOverrides {
    /// The fields waiting for `entity`, taken away; none for an entity spawned without any.
    pub fn take(world: &mut World, entity: Entity) -> Vec<FieldOverride> {
        world
            .resource_mut::<PrefabOverrides>()
            .and_then(|waiting| waiting.0.remove(&entity.to_bits()))
            .unwrap_or_default()
    }
}

/// A gameplay component's field as the host knows it: the type's own name and the field's type.
/// `None` for a type or a field the host has not got.
pub(crate) fn field_type(
    host: &ScriptHost,
    component: &str,
    field: &str,
) -> Option<(String, TypeDesc)> {
    let name = host.resolve_type(component).ok()?;
    let ty = host
        .property_types(&name)
        .into_iter()
        .find(|(n, _)| n == field)?
        .1;
    Some((name, ty))
}

/// Queues the prefab with the fields already checked: the row's and the graph node's common end.
pub(crate) fn spawn_with(
    world: &mut World,
    path: &str,
    transform: Option<AckeeTransform>,
    overrides: Vec<FieldOverride>,
) -> AckeeEntity {
    if path.is_empty() {
        return AckeeEntity::default();
    }
    let transform = transform
        .as_ref()
        .map(from_abi_transform)
        .unwrap_or_default();
    let entity = world.spawn_bundle(transform);
    crate::api_gameplay::requests(world)
        .prefabs
        .push(PrefabRequest {
            entity,
            path: path.to_owned(),
            transform,
        });
    if !overrides.is_empty() {
        if world.resource::<PrefabOverrides>().is_none() {
            world.insert_resource(PrefabOverrides::default());
        }
        if let Some(waiting) = world.resource_mut::<PrefabOverrides>() {
            waiting.0.insert(entity.to_bits(), overrides);
        }
    }
    to_abi_entity(entity)
}

/// The module's pairs and values as overrides; `None` when any is wrong.
fn overrides_of(
    host: &ScriptHost,
    fields: &Texts<'_>,
    values: &Values<'_>,
) -> Option<Vec<FieldOverride>> {
    if fields.len() != values.len().saturating_mul(2) {
        return None;
    }
    (0..values.len())
        .map(|i| {
            let (component, field) = (fields.get(2 * i)?, fields.get(2 * i + 1)?);
            let value: Value<'_> = values.get(i)?;
            let (component, ty) = field_type(host, component, field)?;
            Some(FieldOverride {
                component,
                field: field.to_owned(),
                value: property_of(value, &ty)?,
            })
        })
        .collect()
}

/// A value written as text, read as the field's type `ty`: `true`/`false`, a number, numbers
/// separated by commas for a vector or colour, an enum's value by name, and anything else as the
/// text itself (as a scene file's property literals are read). What the graph node takes.
pub(crate) fn value_from_text(text: &str, ty: &TypeDesc) -> Option<PropertyValue> {
    use ackee_scene::format::PropertyLiteral;
    let trimmed = text.trim();
    let guess = match trimmed {
        "true" => Some(PropertyLiteral::Bool(true)),
        "false" => Some(PropertyLiteral::Bool(false)),
        _ => match trimmed.parse::<f64>() {
            Ok(number) => Some(PropertyLiteral::Number(number)),
            Err(_) => trimmed
                .split(',')
                .map(|part| part.trim().parse::<f64>().ok())
                .collect::<Option<Vec<f64>>>()
                .filter(|numbers| numbers.len() > 1)
                .map(PropertyLiteral::Vector),
        },
    };
    guess
        .and_then(|literal| literal.to_value(ty))
        .or_else(|| PropertyLiteral::Text(text.to_owned()).to_value(ty))
}

/// Overrides written as three lists (components, fields, values as text): the graph node's.
/// `None` when the lists differ in length or any is wrong.
pub(crate) fn overrides_from_text(
    host: &ScriptHost,
    components: &[String],
    fields: &[String],
    values: &[String],
) -> Option<Vec<FieldOverride>> {
    if components.len() != fields.len() || fields.len() != values.len() {
        return None;
    }
    components
        .iter()
        .zip(fields)
        .zip(values)
        .map(|((component, field), value)| {
            let (component, ty) = field_type(host, component, field)?;
            Some(FieldOverride {
                component,
                field: field.clone(),
                value: value_from_text(value, &ty)?,
            })
        })
        .collect()
}

pub(crate) fn prefab_spawn_with(
    state: &mut HostState,
    world: &mut World,
    path: &str,
    transform: Option<AckeeTransform>,
    fields: Texts<'_>,
    values: Values<'_>,
) -> AckeeEntity {
    let Some(host) = state.script_host() else {
        return AckeeEntity::default();
    };
    let Some(overrides) = overrides_of(host, &fields, &values) else {
        return AckeeEntity::default();
    };
    spawn_with(world, path, transform, overrides)
}
