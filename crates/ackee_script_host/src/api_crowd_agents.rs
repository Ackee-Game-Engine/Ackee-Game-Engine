//! ABI 1.48 (Phase 67): the agents of crowds that walk, answered by the engine through
//! [`CrowdAgentsApi`]. Places are relative to the crowd's entity and on its ground: the y a
//! module passes is ignored, and the y it reads is 0.

use std::ffi::c_void;

use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::with_host;
use crate::{CrowdAgentsApi, ScriptHost, from_abi_entity};

fn with_agents<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&dyn CrowdAgentsApi, &mut World) -> T,
) -> T {
    with_host(host, None, |state, world| {
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`).
        let api = unsafe { state.script_host.as_ref() }.and_then(ScriptHost::crowd_agents_api)?;
        Some(f(api, world))
    })
    .unwrap_or(default)
}

/// A place on the ground, `[x, z]`; `None` for a null pointer.
///
/// # Safety
/// `value` is null or readable.
unsafe fn ground(value: *const AckeeVec3) -> Option<[f32; 2]> {
    // SAFETY: the caller's contract.
    let value = unsafe { value.as_ref() }?;
    Some([value.x, value.z])
}

fn on_ground([x, z]: [f32; 2]) -> AckeeVec3 {
    AckeeVec3 { x, y: 0.0, z }
}

pub(crate) unsafe extern "C" fn crowd_agent_count(host: *mut c_void, entity: AckeeEntity) -> u32 {
    with_agents(host, 0, |api, world| {
        api.agent_count(world, from_abi_entity(entity))
    })
}

pub(crate) unsafe extern "C" fn crowd_arrived_count(host: *mut c_void, entity: AckeeEntity) -> u32 {
    with_agents(host, 0, |api, world| {
        api.arrived_count(world, from_abi_entity(entity))
    })
}

pub(crate) unsafe extern "C" fn crowd_agent_add(
    host: *mut c_void,
    entity: AckeeEntity,
    position: *const AckeeVec3,
    goal: *const AckeeVec3,
) -> u32 {
    // SAFETY: the module passes readable places.
    let (Some(position), Some(goal)) = (unsafe { ground(position) }, unsafe { ground(goal) })
    else {
        return ACKEE_NO_CROWD_AGENT;
    };
    with_agents(host, None, |api, world| {
        api.add_agent(world, from_abi_entity(entity), position, goal)
    })
    .unwrap_or(ACKEE_NO_CROWD_AGENT)
}

pub(crate) unsafe extern "C" fn crowd_agent_remove(
    host: *mut c_void,
    entity: AckeeEntity,
    agent: u32,
) -> bool {
    with_agents(host, false, |api, world| {
        api.remove_agent(world, from_abi_entity(entity), agent)
    })
}

pub(crate) unsafe extern "C" fn crowd_agent_set_goal(
    host: *mut c_void,
    entity: AckeeEntity,
    agent: u32,
    goal: *const AckeeVec3,
) -> bool {
    // SAFETY: the module passes a readable place.
    let Some(goal) = (unsafe { ground(goal) }) else {
        return false;
    };
    with_agents(host, false, |api, world| {
        api.set_goal(world, from_abi_entity(entity), agent, goal)
    })
}

pub(crate) unsafe extern "C" fn crowd_agent(
    host: *mut c_void,
    entity: AckeeEntity,
    agent: u32,
    out: *mut AckeeCrowdAgent,
) -> bool {
    let found = with_agents(host, None, |api, world| {
        api.agent(world, from_abi_entity(entity), agent)
    });
    match found {
        Some(a) => {
            if !out.is_null() {
                // SAFETY: the module passes a writable agent.
                unsafe {
                    out.write(AckeeCrowdAgent {
                        position: on_ground(a.position),
                        velocity: on_ground(a.velocity),
                        goal: on_ground(a.goal),
                        arrived: u32::from(a.arrived),
                        band: a.band,
                    });
                }
            }
            true
        }
        None => false,
    }
}
