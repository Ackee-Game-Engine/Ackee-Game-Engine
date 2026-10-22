//! ABI 1.31 engine functions (Phase 45): blackboards, behaviour trees, perception and
//! environment queries.
//!
//! Each goes through the [`AgentApi`] the engine installs, because the systems behind them
//! live in `ackee_engine`. Without one, every call answers as for an entity with none of them:
//! no key, no tree, nothing perceived, no query.

use std::ffi::{c_char, c_void};

use ackee_ecs::{Entity, World};
use ackee_scene::ai::BlackboardValue;
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::{abi_vec3, text, vec3};
use crate::{AgentApi, ScriptHost, from_abi_entity, to_abi_entity};

/// Runs `f` with the agent API the engine installed, or answers `default` without one.
fn with_agents<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&dyn AgentApi, &mut World) -> T,
) -> T {
    with_host(host, None, |state, world| {
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`).
        let api = unsafe { state.script_host.as_ref() }.and_then(ScriptHost::agent_api)?;
        Some(f(api, world))
    })
    .unwrap_or(default)
}

/// The null entity is none.
fn optional(entity: AckeeEntity) -> Option<Entity> {
    let entity = from_abi_entity(entity);
    (entity.to_bits() != 0).then_some(entity)
}

/// Reads a key and hands it to `write` when it has the type `write` takes.
unsafe fn get(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    write: impl FnOnce(BlackboardValue) -> bool,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(key) = (unsafe { text(key, length) }) else {
        return false;
    };
    let value = with_agents(host, None, |api, world| {
        api.blackboard_get(world, from_abi_entity(entity), key)
    });
    value.is_some_and(write)
}

/// Writes a key.
unsafe fn set(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    value: BlackboardValue,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(key) = (unsafe { text(key, length) }) else {
        return false;
    };
    with_agents(host, false, |api, world| {
        api.blackboard_set(world, from_abi_entity(entity), key, value)
    })
}

/// Writes `value` through `out` when the module gave one.
fn put<T>(out: *mut T, value: T) -> bool {
    if !out.is_null() {
        // SAFETY: the module guarantees a non-null `out` is writable.
        unsafe { out.write(value) };
    }
    true
}

/// Copies text into a module's buffer, returning its full length.
fn copy_text(text: &str, out: *mut c_char, capacity: usize) -> usize {
    if !out.is_null() {
        let count = text.len().min(capacity);
        // SAFETY: the module guarantees `out` is writable for `capacity` bytes.
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), out.cast::<u8>(), count) };
    }
    text.len()
}

pub(crate) unsafe extern "C" fn blackboard_get_bool(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    out: *mut bool,
) -> bool {
    // SAFETY: as `get` requires.
    unsafe {
        get(host, entity, key, length, |v| match v {
            BlackboardValue::Bool(v) => put(out, v),
            _ => false,
        })
    }
}

pub(crate) unsafe extern "C" fn blackboard_get_int(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    out: *mut i32,
) -> bool {
    // SAFETY: as `get` requires.
    unsafe {
        get(host, entity, key, length, |v| match v {
            BlackboardValue::Int(v) => put(out, v),
            _ => false,
        })
    }
}

pub(crate) unsafe extern "C" fn blackboard_get_float(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    out: *mut f32,
) -> bool {
    // SAFETY: as `get` requires.
    unsafe {
        get(host, entity, key, length, |v| match v {
            BlackboardValue::Float(v) => put(out, v),
            _ => false,
        })
    }
}

pub(crate) unsafe extern "C" fn blackboard_get_vector(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    out: *mut AckeeVec3,
) -> bool {
    // SAFETY: as `get` requires.
    unsafe {
        get(host, entity, key, length, |v| match v {
            BlackboardValue::Vector([x, y, z]) => put(out, AckeeVec3 { x, y, z }),
            _ => false,
        })
    }
}

pub(crate) unsafe extern "C" fn blackboard_get_entity(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    out: *mut AckeeEntity,
) -> bool {
    // SAFETY: as `get` requires.
    unsafe {
        get(host, entity, key, length, |v| match v {
            BlackboardValue::Entity(bits) => put(out, to_abi_entity(Entity::from_bits(bits))),
            _ => false,
        })
    }
}

pub(crate) unsafe extern "C" fn blackboard_get_name(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    out: *mut c_char,
    capacity: usize,
    written: *mut usize,
) -> bool {
    // SAFETY: as `get` requires.
    unsafe {
        get(host, entity, key, length, |v| match v {
            BlackboardValue::Name(name) => put(written, copy_text(&name, out, capacity)),
            _ => false,
        })
    }
}

pub(crate) unsafe extern "C" fn blackboard_set_bool(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    value: bool,
) -> bool {
    // SAFETY: as `set` requires.
    unsafe { set(host, entity, key, length, BlackboardValue::Bool(value)) }
}

pub(crate) unsafe extern "C" fn blackboard_set_int(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    value: i32,
) -> bool {
    // SAFETY: as `set` requires.
    unsafe { set(host, entity, key, length, BlackboardValue::Int(value)) }
}

pub(crate) unsafe extern "C" fn blackboard_set_float(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    value: f32,
) -> bool {
    if !value.is_finite() {
        return false;
    }
    // SAFETY: as `set` requires.
    unsafe { set(host, entity, key, length, BlackboardValue::Float(value)) }
}

pub(crate) unsafe extern "C" fn blackboard_set_vector(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    value: *const AckeeVec3,
) -> bool {
    // SAFETY: the module passes null or a readable vector.
    let Some(value) = (unsafe { vec3(value) }).filter(|v| v.is_finite()) else {
        return false;
    };
    // SAFETY: as `set` requires.
    unsafe {
        set(
            host,
            entity,
            key,
            length,
            BlackboardValue::Vector(value.to_array()),
        )
    }
}

pub(crate) unsafe extern "C" fn blackboard_set_entity(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    value: AckeeEntity,
) -> bool {
    let bits = optional(value).map_or(0, Entity::to_bits);
    // SAFETY: as `set` requires.
    unsafe { set(host, entity, key, length, BlackboardValue::Entity(bits)) }
}

pub(crate) unsafe extern "C" fn blackboard_set_name(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
    value: *const c_char,
    value_length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(value) = (unsafe { text(value, value_length) }) else {
        return false;
    };
    // SAFETY: as `set` requires.
    unsafe {
        set(
            host,
            entity,
            key,
            length,
            BlackboardValue::Name(value.to_owned()),
        )
    }
}

pub(crate) unsafe extern "C" fn blackboard_clear(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(key) = (unsafe { text(key, length) }) else {
        return false;
    };
    with_agents(host, false, |api, world| {
        api.blackboard_clear(world, from_abi_entity(entity), key)
    })
}

pub(crate) unsafe extern "C" fn blackboard_is_set(
    host: *mut c_void,
    entity: AckeeEntity,
    key: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(key) = (unsafe { text(key, length) }) else {
        return false;
    };
    with_agents(host, false, |api, world| {
        api.blackboard_get(world, from_abi_entity(entity), key)
            .is_some_and(|v| v != BlackboardValue::zero(v.type_()))
    })
}

pub(crate) unsafe extern "C" fn behaviour_start(
    host: *mut c_void,
    entity: AckeeEntity,
    path: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }).filter(|p| !p.is_empty()) else {
        return false;
    };
    with_agents(host, false, |api, world| {
        api.behaviour_start(world, from_abi_entity(entity), path)
    })
}

pub(crate) unsafe extern "C" fn behaviour_set_running(
    host: *mut c_void,
    entity: AckeeEntity,
    running: bool,
) -> bool {
    with_agents(host, false, |api, world| {
        api.behaviour_set_running(world, from_abi_entity(entity), running)
    })
}

pub(crate) unsafe extern "C" fn behaviour_running(host: *mut c_void, entity: AckeeEntity) -> bool {
    with_agents(host, false, |api, world| {
        api.behaviour_running(world, from_abi_entity(entity))
    })
}

pub(crate) unsafe extern "C" fn behaviour_task(
    host: *mut c_void,
    entity: AckeeEntity,
    out: *mut c_char,
    capacity: usize,
) -> usize {
    with_agents(host, 0, |api, world| {
        api.behaviour_task(world, from_abi_entity(entity))
            .map_or(0, |name| copy_text(&name, out, capacity))
    })
}

pub(crate) unsafe extern "C" fn behaviour_finish_task(
    host: *mut c_void,
    entity: AckeeEntity,
    name: *const c_char,
    length: usize,
    succeeded: bool,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    with_agents(host, false, |api, world| {
        api.behaviour_finish_task(world, from_abi_entity(entity), name, succeeded)
    })
}

pub(crate) unsafe extern "C" fn perception_noise(
    host: *mut c_void,
    position: *const AckeeVec3,
    loudness: f32,
    instigator: AckeeEntity,
) {
    // SAFETY: the module passes null or a readable vector.
    let Some(position) = (unsafe { vec3(position) }) else {
        return;
    };
    with_agents(host, (), |api, world| {
        api.noise(world, position.to_array(), loudness, optional(instigator));
    });
}

pub(crate) unsafe extern "C" fn perception_damage(
    host: *mut c_void,
    victim: AckeeEntity,
    instigator: AckeeEntity,
    amount: f32,
) {
    with_agents(host, (), |api, world| {
        api.damage(world, from_abi_entity(victim), optional(instigator), amount);
    });
}

pub(crate) unsafe extern "C" fn perception_target(
    host: *mut c_void,
    entity: AckeeEntity,
) -> AckeeEntity {
    with_agents(host, AckeeEntity::default(), |api, world| {
        api.perception_target(world, from_abi_entity(entity))
            .map_or(AckeeEntity::default(), to_abi_entity)
    })
}

pub(crate) unsafe extern "C" fn perception_sense(
    host: *mut c_void,
    entity: AckeeEntity,
    source: AckeeEntity,
) -> u32 {
    with_agents(host, ACKEE_SENSE_NONE, |api, world| {
        api.perception_sense(world, from_abi_entity(entity), from_abi_entity(source))
    })
}

pub(crate) unsafe extern "C" fn perception_forget(host: *mut c_void, entity: AckeeEntity) -> bool {
    with_agents(host, false, |api, world| {
        api.perception_forget(world, from_abi_entity(entity))
    })
}

pub(crate) unsafe extern "C" fn env_query(
    host: *mut c_void,
    entity: AckeeEntity,
    path: *const c_char,
    length: usize,
    out: *mut AckeeQueryItem,
    capacity: u32,
    count: *mut u32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }) else {
        return false;
    };
    let Some(items) = with_agents(host, None, |api, world| {
        api.env_query(world, from_abi_entity(entity), path)
    }) else {
        return false;
    };
    if !out.is_null() {
        for (i, (position, score)) in items.iter().take(capacity as usize).enumerate() {
            let item = AckeeQueryItem {
                position: abi_vec3(ackee_core::math::Vec3::from_array(*position)),
                score: *score,
            };
            // SAFETY: the module guarantees `out` is writable for `capacity` items.
            unsafe { out.add(i).write(item) };
        }
    }
    put(count, u32::try_from(items.len()).unwrap_or(u32::MAX))
}
