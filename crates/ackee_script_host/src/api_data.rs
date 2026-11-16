//! ABI 1.52 (Phase 26): walking a system's queries, reaching its resources, typed access to data
//! components for behaviours, and the commands that spawn, insert, remove and despawn.
//!
//! These are `manual` rows of the ABI table: their work is raw memory (columns, values copied in
//! and out), which the generated shims do not describe.

use std::ffi::c_void;

use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::{HostState, with_host, with_host_own_entity, with_host_parallel_safe};
use crate::data::Value;
use crate::from_abi_entity;
use crate::host_data::Handle;
use crate::module_commands::{ModuleCommand, QueuedValue};

/// # Safety
/// `s` must be null-or-valid for its length.
unsafe fn name<'a>(s: AckeeStr) -> Option<&'a str> {
    if s.data.is_null() {
        return None;
    }
    // SAFETY: caller contract.
    let bytes = unsafe { std::slice::from_raw_parts(s.data.cast::<u8>(), s.length) };
    std::str::from_utf8(bytes).ok()
}

/// Whether the caller may queue commands: any behaviour, and a system that declared them.
fn may_queue(state: &mut HostState) -> bool {
    match state.system_run() {
        Some(run) => run.commands,
        None => true,
    }
}

pub(crate) unsafe extern "C" fn system_query_next(
    host: *mut c_void,
    query: u32,
    out: *mut AckeeChunk,
) -> bool {
    if out.is_null() {
        return false;
    }
    with_host_parallel_safe(host, false, |state, _| {
        let Some(run) = state.system_run() else {
            return false;
        };
        // SAFETY: `out` is writable (module contract).
        run.next(query as usize, unsafe { &mut *out })
    })
}

pub(crate) unsafe extern "C" fn system_mark_changed(
    host: *mut c_void,
    query: u32,
    column: u32,
    first: u32,
    count: u32,
) -> u32 {
    with_host_parallel_safe(host, 0, |state, _| {
        state.system_run().map_or(0, |run| {
            run.mark_changed(
                query as usize,
                column as usize,
                first as usize,
                count as usize,
            ) as u32
        })
    })
}

pub(crate) unsafe extern "C" fn system_resource(host: *mut c_void, index: u32) -> *mut c_void {
    with_host_parallel_safe(host, std::ptr::null_mut(), |state, _| {
        state
            .system_run()
            .map_or(std::ptr::null_mut(), |run| run.resource(index as usize))
    })
}

pub(crate) unsafe extern "C" fn data_handle(host: *mut c_void, text: AckeeStr) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(text) = (unsafe { name(text) }) else {
        return 0;
    };
    with_host_parallel_safe(host, 0, |state, world| {
        state
            .script_host()
            .map_or(0, |host| host.data_handle(world, text))
    })
}

pub(crate) unsafe extern "C" fn resource_handle(host: *mut c_void, text: AckeeStr) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(text) = (unsafe { name(text) }) else {
        return 0;
    };
    with_host_parallel_safe(host, 0, |state, _| {
        state.script_host().map_or(0, |host| {
            host.resolve_resource(text, None)
                .map_or(0, |i| host.resource_types[i].resource_id.index() + 1)
        })
    })
}

pub(crate) unsafe extern "C" fn data_get(
    host: *mut c_void,
    entity: AckeeEntity,
    data: u32,
    write: bool,
) -> *mut c_void {
    let entity = from_abi_entity(entity);
    with_host_own_entity(host, entity, Ptr::null(), |state, world| {
        // A system walks its queries; only a main-thread one (which is not parallel) may reach
        // an entity by id, and it gets here through `with_host_own_entity`'s serial path.
        let Some(handle) = state.script_host().and_then(|h| h.handle(world, data)) else {
            return Ptr::null();
        };
        let id = match handle {
            Handle::Data(i) => state.script_host().map(|h| h.data_types[i].component_id),
            Handle::Engine(_, i)
                if write
                    && !state
                        .script_host()
                        .is_some_and(|h| h.engine_terms[i].writable) =>
            {
                None
            }
            Handle::Engine(id, _) => Some(id),
        };
        let Some(id) = id else {
            return Ptr::null();
        };
        let ptr = match write {
            true => world.get_mut_by_id(entity, id),
            false => world.get_by_id(entity, id),
        };
        Ptr(ptr.map_or(std::ptr::null_mut(), |p| p.as_ptr().cast()))
    })
    .0
}

pub(crate) unsafe extern "C" fn resource_get(
    host: *mut c_void,
    resource: u32,
    write: bool,
) -> *mut c_void {
    with_host(host, Ptr::null(), |_, world| {
        let Some(index) = resource.checked_sub(1) else {
            return Ptr::null();
        };
        let id = ackee_ecs::DynamicResourceId::from_index(index);
        let ptr = match write {
            true => world.dynamic_resource_mut(id),
            false => world.dynamic_resource(id),
        };
        Ptr(ptr.map_or(std::ptr::null_mut(), |p| p.as_ptr().cast()))
    })
    .0
}

/// A raw pointer the host-state helpers can return (they want `Clone`).
#[derive(Clone, Copy)]
struct Ptr(*mut c_void);

impl Ptr {
    fn null() -> Self {
        Self(std::ptr::null_mut())
    }
}

/// Copies one value of `handle`'s component from module memory.
///
/// # Safety
/// `value` must be valid for the component's size.
unsafe fn queued(
    state: &HostState,
    world: &World,
    handle: u32,
    value: *const c_void,
    spawnable: bool,
) -> Option<QueuedValue> {
    let host = state.script_host()?;
    let handle = host.handle(world, handle)?;
    match handle {
        Handle::Data(_) => {}
        // Of the engine components, only the insertable ones (a `Transform`) go in with a
        // command; a crowd's agents are the crowd's to make.
        Handle::Engine(_, i) if spawnable && host.engine_terms[i].insertable => {}
        Handle::Engine(..) => return None,
    }
    let (component, size, entities) = host.handle_value(handle);
    if value.is_null() && size > 0 {
        return None;
    }
    // Copied, not viewed as bytes: a value may have padding its module never wrote.
    let value = match size {
        0 => Value::from_bytes(&[]),
        // SAFETY: caller contract.
        _ => unsafe { Value::copied_from(value.cast::<u8>(), size) },
    };
    Some(QueuedValue {
        component,
        value,
        entities,
    })
}

pub(crate) unsafe extern "C" fn command_spawn(
    host: *mut c_void,
    data: *const u32,
    values: *const *const c_void,
    count: u32,
) -> AckeeEntity {
    let zero = AckeeEntity {
        index: 0,
        generation: 0,
    };
    if count > 0 && (data.is_null() || values.is_null()) {
        return zero;
    }
    with_host_parallel_safe(host, zero, |state, world| {
        if !may_queue(state) {
            state.refuse();
            return zero;
        }
        let (handles, pointers) = if count == 0 {
            (&[][..], &[][..])
        } else {
            // SAFETY: the module passes `count` handles and values.
            unsafe {
                (
                    std::slice::from_raw_parts(data, count as usize),
                    std::slice::from_raw_parts(values, count as usize),
                )
            }
        };
        let mut out = Vec::with_capacity(handles.len());
        for (&handle, &value) in handles.iter().zip(pointers) {
            // SAFETY: each value is valid for its component's size (module contract).
            let Some(value) = (unsafe { queued(state, world, handle, value, true) }) else {
                return zero;
            };
            if out
                .iter()
                .any(|v: &QueuedValue| v.component == value.component)
            {
                return zero;
            }
            out.push(value);
        }
        state.module_commands.spawn(out)
    })
}

pub(crate) unsafe extern "C" fn command_insert(
    host: *mut c_void,
    entity: AckeeEntity,
    data: u32,
    value: *const c_void,
) -> bool {
    with_host_parallel_safe(host, false, |state, world| {
        if !may_queue(state) {
            state.refuse();
            return false;
        }
        // SAFETY: the value is valid for its component's size (module contract).
        let Some(value) = (unsafe { queued(state, world, data, value, true) }) else {
            return false;
        };
        state
            .module_commands
            .push(ModuleCommand::Insert(entity, value));
        true
    })
}

pub(crate) unsafe extern "C" fn command_remove(
    host: *mut c_void,
    entity: AckeeEntity,
    data: u32,
) -> bool {
    with_host_parallel_safe(host, false, |state, world| {
        if !may_queue(state) {
            state.refuse();
            return false;
        }
        let Some(handle) = state.script_host().and_then(|h| h.handle(world, data)) else {
            return false;
        };
        let component = match handle {
            Handle::Data(i) => state.script_host().map(|h| h.data_types[i].component_id),
            Handle::Engine(..) => None,
        };
        let Some(component) = component else {
            return false;
        };
        state
            .module_commands
            .push(ModuleCommand::Remove(entity, component));
        true
    })
}

pub(crate) unsafe extern "C" fn command_despawn(host: *mut c_void, entity: AckeeEntity) -> bool {
    with_host_parallel_safe(host, false, |state, _| {
        if !may_queue(state) {
            state.refuse();
            return false;
        }
        state.module_commands.push(ModuleCommand::Despawn(entity));
        true
    })
}
