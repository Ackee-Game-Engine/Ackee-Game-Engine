//! Events with data, and what fired a triggered system (ABI 1.58, ADR 0158): `event_send` to
//! `system_event`.

use ackee_abi_core::OptOut;
use ackee_ecs::World;
use ackee_script_api::{ACKEE_EVENT_MAX_DATA, AckeeEntity, AckeeSystemEvent};

use crate::api::HostState;
use crate::from_abi_entity;
use crate::module_commands::ModuleCommand;

pub(crate) fn event_send(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    event: &str,
    data: &[u8],
) -> bool {
    if event.is_empty() || data.len() > ACKEE_EVENT_MAX_DATA as usize {
        return false;
    }
    // A system beside others, or a chunk of a parallel tick: queued with its commands.
    if state.parallel {
        if state.system_run().is_some_and(|run| !run.commands) {
            state.refuse();
            return false;
        }
        state.module_commands.push(ModuleCommand::Event(
            entity,
            event.to_owned(),
            data.to_vec(),
        ));
        return true;
    }
    if entity == AckeeEntity::default() {
        world.send_event(None, event, data);
        return true;
    }
    let entity = from_abi_entity(entity);
    if !world.is_alive(entity) {
        return false;
    }
    world.send_event(Some(entity), event, data);
    true
}

pub(crate) fn system_event_count(state: &mut HostState, _: &mut World) -> u32 {
    state.system_run().map_or(0, |run| run.events.len() as u32)
}

/// The step of the rule whose function is running, in the world while it does: a component's
/// function has no [`crate::systems::SystemRun`].
pub(crate) struct RuleDelta(pub(crate) f32);

pub(crate) fn system_delta(state: &mut HostState, world: &mut World) -> f32 {
    if let Some(run) = state.system_run() {
        return run.delta;
    }
    world.resource::<RuleDelta>().map_or_else(
        || crate::systems::stage_delta(world, ackee_script_api::ACKEE_STAGE_UPDATE),
        |d| d.0,
    )
}

pub(crate) fn system_event(
    state: &mut HostState,
    _: &mut World,
    index: u32,
    out: OptOut<'_, AckeeSystemEvent>,
) -> bool {
    let Some(event) = state
        .system_run()
        .and_then(|run| run.events.get(index as usize))
    else {
        return false;
    };
    out.set(AckeeSystemEvent {
        entity: event.entity,
        data: if event.data.is_empty() {
            std::ptr::null()
        } else {
            event.data.as_ptr().cast()
        },
        data_size: event.data.len() as u32,
        _reserved: 0,
    });
    true
}
