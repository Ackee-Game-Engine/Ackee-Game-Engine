//! ABI 1.57 engine functions (ADR 0157): the engine components a query can name, and each one's
//! schema (its size, version, flags and fields).

use crate::api::HostState;

use ackee_abi_core::{OptOut, TextOut};
use ackee_ecs::World;
use ackee_script_api::*;

use crate::ScriptHost;
use crate::host_data::EngineTerm;

/// The host: the one running the callback, or the world's when called from outside one.
fn host<'a>(state: &'a HostState, world: &'a World) -> Option<&'a ScriptHost> {
    state
        .script_host()
        .or_else(|| world.resource::<ScriptHost>())
}

fn term(state: &HostState, world: &World, name: &str) -> Option<EngineTerm> {
    host(state, world)?.engine_term_named(name)
}

pub(crate) fn engine_component_count(state: &mut HostState, world: &mut World) -> u32 {
    host(state, world).map_or(0, |h| h.engine_term_names().len() as u32)
}

pub(crate) fn engine_component_name(
    state: &mut HostState,
    world: &mut World,
    index: u32,
    out: TextOut<'_>,
) -> usize {
    match host(state, world).and_then(|h| h.engine_term_at(index as usize)) {
        Some(term) => out.put(term.name),
        None => 0,
    }
}

/// The schema of an engine term, as the ABI gives it.
pub(crate) fn schema_of(term: &EngineTerm) -> AckeeComponentSchema {
    let mut flags = 0;
    if term.writable {
        flags |= ACKEE_COMPONENT_WRITABLE;
    }
    if term.insertable {
        flags |= ACKEE_COMPONENT_INSERTABLE;
    }
    AckeeComponentSchema {
        size: term.size as u32,
        version: 1,
        field_count: term.fields.len() as u32,
        flags,
    }
}

pub(crate) fn component_schema(
    state: &mut HostState,
    world: &mut World,
    name: &str,
    out: OptOut<'_, AckeeComponentSchema>,
) -> bool {
    let Some(term) = term(state, world, name) else {
        return false;
    };
    out.set(schema_of(&term));
    true
}

pub(crate) fn component_field(
    state: &mut HostState,
    world: &mut World,
    name: &str,
    index: u32,
    out: OptOut<'_, AckeeComponentField>,
    field_name: TextOut<'_>,
) -> usize {
    let Some(field) = term(state, world, name).and_then(|t| t.fields.get(index as usize).copied())
    else {
        return 0;
    };
    out.set(AckeeComponentField {
        type_: field.ty,
        offset: field.offset,
    });
    field_name.put(field.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_transform_has_a_schema() {
        let mut world = World::new();
        let host = ScriptHost::new();
        let mut state = HostState::new(&host);
        world.insert_resource(host);
        let count = engine_component_count(&mut state, &mut world);
        assert!(count >= 1, "{count}");
        let host = world.resource::<ScriptHost>().unwrap();
        let parent = host.engine_term_named("Parent").unwrap();
        let schema = schema_of(&parent);
        assert_eq!(schema.field_count, 1);
        assert_eq!(schema.flags, 0);
        assert!(host.engine_term_named("Nothing").is_none());
    }
}
