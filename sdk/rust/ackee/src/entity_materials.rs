//! Material parameters on one entity (ABI 1.51, Phase 74c): a graph material's scalar and
//! vector parameters set on one entity, over its instance's values, as a block of its own.
//!
//! [`Context::set_material_parameter`] sets a parameter on every material that names it; these
//! set it on one entity. The values are simulation state: they replicate with the entity, are
//! recorded into network replays and are kept with or without a renderer, and the entity is
//! drawn with them from the next frame. On an older host every call answers `false` or `None`.

use ackee_script_api::*;

use crate::{Context, Entity};

impl Context<'_> {
    /// Whether the host has the ABI 1.51 per-entity material calls.
    pub fn has_entity_materials(&self) -> bool {
        self.api().abi_minor >= ACKEE_ENTITY_MATERIALS_MINOR
    }

    /// Sets a scalar or vector parameter (a scalar reads `value[0]`) of the graph materials
    /// `entity` is drawn with, over its instance's values. A name its graphs lack is kept and
    /// has no effect. False for a dead entity, an empty name and a value that is not finite.
    pub fn set_material_parameter_on(
        &mut self,
        entity: Entity,
        name: &str,
        value: [f32; 4],
    ) -> bool {
        self.has_entity_materials()
            && host_call!(
                self,
                material_entity_parameter_set,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
                value.as_ptr(),
            ) == ACKEE_OK
    }

    /// A parameter as `entity` is drawn with it: its own value, else its first graph
    /// material's (the instance's, else the graph's default). `None` where it has neither, and
    /// without a renderer for a parameter it has not set.
    pub fn material_parameter_on(&self, entity: Entity, name: &str) -> Option<[f32; 4]> {
        if !self.has_entity_materials() {
            return None;
        }
        let mut value = [0.0f32; 4];
        let status = host_call!(
            self,
            material_entity_parameter_get,
            entity.0,
            name.as_ptr().cast(),
            name.len(),
            value.as_mut_ptr(),
        );
        (status == ACKEE_OK).then_some(value)
    }

    /// Drops `entity`'s own parameters: it is drawn with its instance's again. False for a dead
    /// entity.
    pub fn clear_material_parameters_on(&mut self, entity: Entity) -> bool {
        self.has_entity_materials()
            && host_call!(self, material_entity_parameters_clear, entity.0) == ACKEE_OK
    }
}
