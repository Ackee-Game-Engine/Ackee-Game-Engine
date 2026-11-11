//! ABI 1.48 (Phase 67): the agents of crowds that walk, answered by the engine through
//! [`CrowdAgentsApi`]. Places are relative to the crowd's entity and on its ground: the y a
//! module passes is ignored, and the y it reads is 0.

use crate::api::HostState;
use ackee_abi_core::OptOut;

use ackee_ecs::World;
use ackee_script_api::*;

use crate::{CrowdAgentsApi, ScriptHost, from_abi_entity};

fn with_agents<T>(
    state: &mut HostState,
    world: &mut World,
    default: T,
    f: impl FnOnce(&dyn CrowdAgentsApi, &mut World) -> T,
) -> T {
    match state.script_host().and_then(ScriptHost::crowd_agents_api) {
        Some(api) => f(api, world),
        None => default,
    }
}

/// A place on the ground, `[x, z]`; `None` for a null pointer.
///
/// # Safety
/// `value` is null or readable.
fn ground(value: AckeeVec3) -> [f32; 2] {
    [value.x, value.z]
}

fn on_ground([x, z]: [f32; 2]) -> AckeeVec3 {
    AckeeVec3 { x, y: 0.0, z }
}

pub(crate) fn crowd_agent_count(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> u32 {
    with_agents(state, world, 0, |api, world| {
        api.agent_count(world, from_abi_entity(entity))
    })
}

pub(crate) fn crowd_arrived_count(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> u32 {
    with_agents(state, world, 0, |api, world| {
        api.arrived_count(world, from_abi_entity(entity))
    })
}

pub(crate) fn crowd_agent_add(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    position: AckeeVec3,
    goal: AckeeVec3,
) -> u32 {
    with_agents(state, world, None, |api, world| {
        api.add_agent(
            world,
            from_abi_entity(entity),
            ground(position),
            ground(goal),
        )
    })
    .unwrap_or(ACKEE_NO_CROWD_AGENT)
}

pub(crate) fn crowd_agent_remove(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    agent: u32,
) -> bool {
    with_agents(state, world, false, |api, world| {
        api.remove_agent(world, from_abi_entity(entity), agent)
    })
}

pub(crate) fn crowd_agent_set_goal(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    agent: u32,
    goal: AckeeVec3,
) -> bool {
    with_agents(state, world, false, |api, world| {
        api.set_goal(world, from_abi_entity(entity), agent, ground(goal))
    })
}

pub(crate) fn crowd_agent(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    agent: u32,
    out: OptOut<'_, AckeeCrowdAgent>,
) -> bool {
    let found = with_agents(state, world, None, |api, world| {
        api.agent(world, from_abi_entity(entity), agent)
    });
    match found {
        Some(a) => {
            out.set(AckeeCrowdAgent {
                position: on_ground(a.position),
                velocity: on_ground(a.velocity),
                goal: on_ground(a.goal),
                arrived: u32::from(a.arrived),
                band: a.band,
            });
            true
        }
        None => false,
    }
}
