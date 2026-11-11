//! Spawning a prefab with fields of its gameplay components set from the start (ABI 1.51,
//! Phase 91): a spawned prefab's components are added at the end of the frame, so
//! [`Context::set_field`] straight after [`Context::spawn_prefab`] finds nothing to set.

use ackee_script_api::*;

use crate::{Context, Entity, Transform, Value};

impl Context<'_> {
    /// Whether the host has [`Context::spawn_prefab_with`].
    pub fn has_spawn_with(&self) -> bool {
        self.api().abi_minor >= ACKEE_SPAWN_WITH_MINOR
    }

    /// Spawns a prefab as [`Context::spawn_prefab`] does, with each `(component, field, value)`
    /// set on its gameplay components as they are added, before any of them ticks: a component
    /// by its type's name (`Type` or `module.Type`), the value of the field's own type. Returns
    /// the entity, or the null entity (nothing spawned) for a type or field the host does not
    /// know, a value of the wrong type, in a parallel tick, and on an older host.
    pub fn spawn_prefab_with(
        &mut self,
        path: &str,
        transform: &Transform,
        fields: &[(&str, &str, Value<'_>)],
    ) -> Entity {
        if !self.has_spawn_with() {
            return Entity(AckeeEntity::default());
        }
        let raw = transform.to_raw();
        let str_of = |text: &str| AckeeStr {
            data: text.as_ptr().cast(),
            length: text.len(),
        };
        let names: Vec<AckeeStr> = fields
            .iter()
            .flat_map(|(component, field, _)| [str_of(component), str_of(field)])
            .collect();
        let values: Vec<AckeeValue> = fields.iter().map(|(_, _, value)| value.to_raw()).collect();
        Entity(host_call!(
            self,
            prefab_spawn_with,
            path.as_ptr().cast(),
            path.len(),
            &raw,
            names.as_ptr(),
            fields.len() as u32,
            values.as_ptr(),
            values.len() as u32
        ))
    }
}
