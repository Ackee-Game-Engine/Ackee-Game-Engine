//! ABI 1.4: engine-allocated strings and arrays, calling component functions, events, and
//! reflected field access.

use std::ffi::{c_char, c_void};

use ackee_reflect::raw::{self, RawArray, RawString};
use ackee_reflect::{PropertyValue, TypeDesc};
use ackee_script_api::*;

use ackee_ecs::{Entity, World};
use ackee_scene::EngineComponents;

use crate::api::{HOST_API, HostState, with_host};
use crate::api_gameplay::text;
use crate::values::{from_abi_value, to_abi_value};
use crate::{CallRoute, ScriptEvent, from_abi_entity};

// Both sides agree on the string and array headers.
const _: () = {
    assert!(size_of::<AckeeString>() == size_of::<RawString>());
    assert!(size_of::<AckeeArray>() == size_of::<RawArray>());
    assert!(std::mem::offset_of!(AckeeString, length) == std::mem::offset_of!(RawString, length));
    assert!(std::mem::offset_of!(AckeeArray, capacity) == std::mem::offset_of!(RawArray, capacity));
};

pub(crate) unsafe extern "C" fn string_assign(
    _host: *mut c_void,
    string: *mut AckeeString,
    data: *const c_char,
    length: usize,
) {
    // SAFETY: the module passes a valid header and `length` readable bytes.
    let (Some(header), bytes) = (unsafe { string.cast::<RawString>().as_mut() }, unsafe {
        if data.is_null() {
            &[][..]
        } else {
            std::slice::from_raw_parts(data.cast::<u8>(), length)
        }
    }) else {
        return;
    };
    // SAFETY: the header's buffer came from this allocator. `bytes` may point into the
    // string itself (assigning a string to itself); copy first in that case.
    unsafe {
        if !header.data.is_null() && bytes.as_ptr() == header.data.cast_const() {
            let copy = bytes.to_vec();
            raw::string_assign(header, &copy);
        } else {
            raw::string_assign(header, bytes);
        }
    }
}

pub(crate) unsafe extern "C" fn string_release(_host: *mut c_void, string: *mut AckeeString) {
    // SAFETY: the module passes a valid header whose buffer came from this allocator.
    if let Some(header) = unsafe { string.cast::<RawString>().as_mut() } {
        // SAFETY: as above.
        unsafe { raw::string_release(header) };
    }
}

pub(crate) unsafe extern "C" fn array_resize(
    _host: *mut c_void,
    array: *mut AckeeArray,
    element_size: u32,
    element_align: u32,
    length: u32,
) -> AckeeStatus {
    // SAFETY: the module passes a valid header whose buffer came from this allocator with
    // this element layout.
    let Some(header) = (unsafe { array.cast::<RawArray>().as_mut() }) else {
        return ACKEE_ERROR;
    };
    // SAFETY: as above.
    if unsafe {
        raw::array_resize(
            header,
            element_size as usize,
            element_align as usize,
            length,
        )
    } {
        ACKEE_OK
    } else {
        ACKEE_ERROR
    }
}

pub(crate) unsafe extern "C" fn array_release(
    _host: *mut c_void,
    array: *mut AckeeArray,
    element_size: u32,
    element_align: u32,
) {
    // SAFETY: as for `array_resize`.
    if let Some(header) = unsafe { array.cast::<RawArray>().as_mut() } {
        // SAFETY: as above.
        unsafe { raw::array_release(header, element_size as usize, element_align as usize) };
    }
}

/// # Safety
/// `s` must be null or valid for its length.
unsafe fn str_arg<'a>(s: AckeeStr) -> Option<&'a str> {
    // SAFETY: caller contract.
    unsafe { text(s.data, s.length) }
}

/// # Safety
/// `args` must be null or valid for `count` values.
unsafe fn abi_args<'a>(args: *const AckeeValue, count: u32) -> &'a [AckeeValue] {
    if count == 0 || args.is_null() {
        return &[];
    }
    // SAFETY: caller contract.
    unsafe { std::slice::from_raw_parts(args, count as usize) }
}

/// What a call by name found to do.
enum Prepared {
    Call(crate::PreparedCall),
    /// An RPC the router sent elsewhere.
    Sent,
    /// An RPC that runs here, on the object whose callback is making the call.
    RunHere,
}

/// How a call by name was made.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CallMode {
    /// `call_function`: any function; the result is written out.
    Function,
    /// `net_call_rpc`: RPC-flagged functions only; no result.
    Rpc,
}

pub(crate) unsafe extern "C" fn call_function(
    host: *mut c_void,
    entity: AckeeEntity,
    component: AckeeStr,
    function: AckeeStr,
    args: *const AckeeValue,
    arg_count: u32,
    out: *mut AckeeValue,
) -> AckeeStatus {
    // SAFETY: forwarded module contract.
    let (status, _) = unsafe {
        call_by_name(
            host,
            entity,
            component,
            function,
            args,
            arg_count,
            out,
            CallMode::Function,
        )
    };
    status
}

pub(crate) unsafe extern "C" fn net_call_rpc(
    host: *mut c_void,
    entity: AckeeEntity,
    component: AckeeStr,
    function: AckeeStr,
    args: *const AckeeValue,
    arg_count: u32,
    out_run_here: *mut bool,
) -> AckeeStatus {
    // SAFETY: forwarded module contract.
    let (status, run_here) = unsafe {
        call_by_name(
            host,
            entity,
            component,
            function,
            args,
            arg_count,
            std::ptr::null_mut(),
            CallMode::Rpc,
        )
    };
    if !out_run_here.is_null() {
        // SAFETY: `out_run_here` is writable (module contract).
        unsafe { out_run_here.write(status == ACKEE_OK && run_here) };
    }
    status
}

/// Calls a function by name; returns the status and whether the caller must run it itself
/// (an RPC that runs on the calling object).
///
/// # Safety
/// The module contract of `call_function`: valid strings, `arg_count` readable arguments,
/// and a writable (or null) `out`.
#[allow(clippy::too_many_arguments)]
unsafe fn call_by_name(
    host: *mut c_void,
    entity: AckeeEntity,
    component: AckeeStr,
    function: AckeeStr,
    args: *const AckeeValue,
    arg_count: u32,
    out: *mut AckeeValue,
    mode: CallMode,
) -> (AckeeStatus, bool) {
    let name = if mode == CallMode::Rpc {
        "net_call_rpc"
    } else {
        "call_function"
    };
    // SAFETY: the module passes valid strings and arguments.
    let (Some(component), Some(function), args) = (
        unsafe { str_arg(component) },
        unsafe { str_arg(function) },
        unsafe { abi_args(args, arg_count) },
    ) else {
        return (ACKEE_ERROR, false);
    };
    let target = from_abi_entity(entity);
    // Look everything up with the world borrowed, then call with nothing borrowed: the
    // function may call back into the engine.
    let prepared = with_host(host, None, |state, world| {
        // SAFETY: the host outlives every callback it runs.
        let script_host = unsafe { state.script_host.as_ref() }?;
        let call = match script_host.prepare_call(world, target, component, function) {
            Ok(call) => call,
            Err(error) => {
                ackee_core::log::warn!(target: "script", %error, "{name} failed");
                return None;
            }
        };
        let values: Option<Vec<PropertyValue>> = args
            .iter()
            .zip(&call.desc.params)
            // SAFETY: argument strings are valid for the call (module contract).
            .map(|(arg, param)| unsafe { from_abi_value(arg, &param.ty) })
            .collect();
        let values = match values {
            Some(values) if args.len() == call.desc.params.len() => values,
            _ => {
                ackee_core::log::warn!(target: "script", function, "{name}: bad arguments");
                return None;
            }
        };
        if let Err(error) = call.desc.check_args(&values) {
            ackee_core::log::warn!(target: "script", %error, "{name}: bad arguments");
            return None;
        }
        let rpc = crate::is_rpc(&call.desc);
        if mode == CallMode::Rpc && !rpc {
            ackee_core::log::warn!(target: "script", function, "net_call_rpc: the function is not an RPC");
            return None;
        }
        let active = state.active_objects.contains(&call.object);
        // An RPC may run elsewhere; that needs no local object, so a component may send
        // its own RPCs from its callbacks.
        if rpc {
            let component = script_host.resolve_type(component).ok()?;
            match script_host.route_call(world, target, &component, &call.desc, &values) {
                CallRoute::Local | CallRoute::LocalAndRemote => {}
                CallRoute::Remote => return Some(Prepared::Sent),
                CallRoute::Denied(reason) => {
                    ackee_core::log::warn!(target: "script", function, %reason, "{name}: refused");
                    return None;
                }
            }
            if active && mode == CallMode::Rpc {
                return Some(Prepared::RunHere);
            }
        }
        if active {
            ackee_core::log::warn!(
                target: "script",
                function,
                "{name}: the component is running a callback and can't be called through the engine"
            );
            return None;
        }
        state.active_objects.push(call.object);
        Some(Prepared::Call(call))
    });
    let call = match prepared {
        None => return (ACKEE_ERROR, false),
        Some(Prepared::Sent) => {
            if !out.is_null() {
                // SAFETY: `out` is writable (module contract); zeroed is "no result".
                unsafe { out.write(std::mem::zeroed()) };
            }
            return (ACKEE_OK, false);
        }
        Some(Prepared::RunHere) => return (ACKEE_OK, true),
        Some(Prepared::Call(call)) => call,
    };
    if let Some(graph) = call.graph.clone() {
        let values: Vec<ackee_graph::Value> = args
            .iter()
            .zip(&call.desc.params)
            // SAFETY: argument strings are valid for the call (module contract).
            .filter_map(|(arg, param)| unsafe { from_abi_value(arg, &param.ty) })
            .map(|v| ackee_graph::Value::from(&v))
            .collect();
        // SAFETY: the object is live and was marked active above.
        let result =
            unsafe { crate::graph::run_call(&graph, call.object, host, target, function, &values) };
        with_host(host, (), |state, _| {
            state.active_objects.retain(|&o| o != call.object);
        });
        let Ok(outputs) = result else {
            return (ACKEE_ERROR, false);
        };
        if !out.is_null() {
            let value = call
                .desc
                .returns
                .as_ref()
                .and(outputs.first())
                .map(PropertyValue::from)
                .and_then(|v| crate::values::to_abi_value(&v));
            // SAFETY: `out` is writable (module contract); results are never text, so the
            // value borrows nothing.
            unsafe { out.write(value.unwrap_or_else(|| std::mem::zeroed())) };
        }
        return (ACKEE_OK, false);
    }
    let context = AckeeContext {
        api: &HOST_API,
        host,
        entity,
    };
    // SAFETY: a zeroed value is a valid "no result".
    let mut result: AckeeValue = unsafe { std::mem::zeroed() };
    // SAFETY: `object` is a live object of the function's component, arguments were checked
    // against its parameters, and `result` is writable.
    let status = unsafe {
        (call.invoke)(
            call.object.cast(),
            &context,
            args.as_ptr(),
            arg_count,
            &mut result,
        )
    };
    with_host(host, (), |state, _| {
        state.active_objects.retain(|&o| o != call.object);
    });
    if status != ACKEE_OK {
        return (ACKEE_ERROR, false);
    }
    if let Some(returns) = &call.desc.returns {
        if result.type_ != returns.kind() as u32 {
            ackee_core::log::warn!(target: "script", function, "function returned the wrong type");
            return (ACKEE_ERROR, false);
        }
        if !out.is_null() {
            // SAFETY: `out` is writable (module contract).
            unsafe { out.write(result) };
        }
    } else if !out.is_null() {
        // SAFETY: as above.
        unsafe { out.write(std::mem::zeroed()) };
    }
    (ACKEE_OK, false)
}

pub(crate) unsafe extern "C" fn event_emit(
    host: *mut c_void,
    entity: AckeeEntity,
    event: AckeeStr,
    args: *const AckeeValue,
    arg_count: u32,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string and arguments.
    let (Some(event), args) = (unsafe { str_arg(event) }, unsafe {
        abi_args(args, arg_count)
    }) else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |state, world| {
        // SAFETY: the host outlives every callback it runs.
        let Some(script_host) = (unsafe { state.script_host.as_ref() }) else {
            return ACKEE_ERROR;
        };
        let entity = from_abi_entity(entity);
        let Some((component, desc)) = script_host.find_event(world, entity, event) else {
            ackee_core::log::warn!(target: "script", event, "event_emit: no component on the entity declares this event");
            return ACKEE_ERROR;
        };
        let values: Option<Vec<PropertyValue>> = args
            .iter()
            .zip(&desc.params)
            // SAFETY: argument strings are valid for the call (module contract).
            .map(|(arg, param)| unsafe { from_abi_value(arg, &param.ty) })
            .collect();
        let Some(values) = values.filter(|v| v.len() == args.len()) else {
            return ACKEE_ERROR;
        };
        if let Err(error) = desc.check_args(&values) {
            ackee_core::log::warn!(target: "script", %error, "event_emit: bad arguments");
            return ACKEE_ERROR;
        }
        state.events.push(ScriptEvent {
            entity,
            component,
            name: event.to_owned(),
            args: values,
        });
        ACKEE_OK
    })
}

pub(crate) unsafe extern "C" fn component_get_field(
    host: *mut c_void,
    entity: AckeeEntity,
    component: AckeeStr,
    field: AckeeStr,
    out: *mut AckeeValue,
) -> AckeeStatus {
    // SAFETY: the module passes valid strings.
    let (Some(component), Some(field)) = (unsafe { str_arg(component) }, unsafe { str_arg(field) })
    else {
        return ACKEE_ERROR;
    };
    if out.is_null() {
        return ACKEE_ERROR;
    }
    with_host(host, ACKEE_ERROR, |state, world| {
        // SAFETY: the host outlives every callback it runs.
        let Some(script_host) = (unsafe { state.script_host.as_ref() }) else {
            return ACKEE_ERROR;
        };
        let entity = from_abi_entity(entity);
        let Some((object, desc)) = script_host.field_location(world, entity, component, field)
        else {
            return engine_get_field(state, world, entity, component, field, out);
        };
        if !crate::types::passable(&desc.ty) || state.active_objects.contains(&object) {
            return ACKEE_ERROR;
        }
        // SAFETY: the field lies within the live object; string values point into the
        // object's buffer, which stays valid until the property changes.
        let value = unsafe { borrowed_value(&desc.ty, object.add(desc.offset)) };
        // SAFETY: `out` is writable (module contract).
        unsafe { out.write(value) };
        ACKEE_OK
    })
}

/// Reads a field as an ABI value, borrowing string bytes from the object.
///
/// # Safety
/// `ptr` must hold a live value of a passable type `ty`.
unsafe fn borrowed_value(ty: &TypeDesc, ptr: *const u8) -> AckeeValue {
    if let TypeDesc::String | TypeDesc::Asset = ty {
        // SAFETY: caller contract.
        let header = unsafe { ptr.cast::<RawString>().read_unaligned() };
        return AckeeValue {
            type_: ty.kind() as u32,
            _reserved: 0,
            data: AckeeValueData {
                string: AckeeStr {
                    data: header.data.cast_const().cast(),
                    length: header.length as usize,
                },
            },
        };
    }
    // SAFETY: caller contract.
    let value = unsafe { ackee_reflect::read(ty, ptr) };
    to_abi_value(&value).expect("passable values convert")
}

pub(crate) unsafe extern "C" fn component_set_field(
    host: *mut c_void,
    entity: AckeeEntity,
    component: AckeeStr,
    field: AckeeStr,
    value: *const AckeeValue,
) -> AckeeStatus {
    // SAFETY: the module passes valid strings and a readable value.
    let (Some(component), Some(field), Some(value)) = (
        unsafe { str_arg(component) },
        unsafe { str_arg(field) },
        unsafe { value.as_ref() },
    ) else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |state, world| {
        // SAFETY: the host outlives every callback it runs.
        let Some(script_host) = (unsafe { state.script_host.as_ref() }) else {
            return ACKEE_ERROR;
        };
        let entity = from_abi_entity(entity);
        let Some((object, desc)) = script_host.field_location(world, entity, component, field)
        else {
            return engine_set_field(world, entity, component, field, value);
        };
        if state.active_objects.contains(&object) {
            return ACKEE_ERROR;
        }
        // SAFETY: the value's strings are valid for the call (module contract).
        let Some(converted) = (unsafe { from_abi_value(value, &desc.ty) }) else {
            return ACKEE_ERROR;
        };
        // SAFETY: the field lies within the live object. Writing a string may replace the
        // very buffer `value` borrows from, so `converted` holds its own copy.
        match unsafe { ackee_reflect::write(&desc.ty, object.add(desc.offset), &converted) } {
            Ok(()) => ACKEE_OK,
            Err(_) => ACKEE_ERROR,
        }
    })
}

/// Reads a field of a reflected engine component (`Transform`, `Camera`, ...). Text is kept
/// in the host state, so it stays valid until the callbacks finish.
fn engine_get_field(
    state: &mut HostState,
    world: &World,
    entity: Entity,
    component: &str,
    field: &str,
    out: *mut AckeeValue,
) -> AckeeStatus {
    let Some(value) = world
        .resource::<EngineComponents>()
        .and_then(|registry| registry.get_field(world, entity, component, field))
    else {
        return ACKEE_ERROR;
    };
    let is_string = matches!(value, PropertyValue::String(_));
    let value = match value {
        PropertyValue::String(text) | PropertyValue::Asset(text) => {
            state.engine_text.push(text);
            let kept = state.engine_text.last().expect("just pushed");
            let borrowed = AckeeStr {
                data: kept.as_ptr().cast(),
                length: kept.len(),
            };
            AckeeValue {
                type_: if is_string {
                    ACKEE_PROPERTY_STRING
                } else {
                    ACKEE_PROPERTY_ASSET
                },
                _reserved: 0,
                data: AckeeValueData { string: borrowed },
            }
        }
        other => match to_abi_value(&other) {
            Some(value) => value,
            None => return ACKEE_ERROR,
        },
    };
    // SAFETY: `out` is writable (module contract).
    unsafe { out.write(value) };
    ACKEE_OK
}

/// Writes a field of a reflected engine component.
fn engine_set_field(
    world: &mut World,
    entity: Entity,
    component: &str,
    field: &str,
    value: &AckeeValue,
) -> AckeeStatus {
    let Some(registry) = world.resource::<EngineComponents>() else {
        return ACKEE_ERROR;
    };
    let Some(ty) = registry
        .get(component)
        .and_then(|c| c.field(field))
        .map(|f| f.ty.clone())
    else {
        return ACKEE_ERROR;
    };
    // SAFETY: the value's strings are valid for the call (module contract).
    let Some(converted) = (unsafe { from_abi_value(value, &ty) }) else {
        return ACKEE_ERROR;
    };
    // The registry is a plain resource; take it out so the setter can borrow the world.
    let Some(registry) = world.remove_resource::<EngineComponents>() else {
        return ACKEE_ERROR;
    };
    let result = registry.set_field(world, entity, component, field, converted);
    world.insert_resource(registry);
    match result {
        Ok(()) => ACKEE_OK,
        Err(error) => {
            ackee_core::log::warn!(target: "script", %error, "component_set_field failed");
            ACKEE_ERROR
        }
    }
}
