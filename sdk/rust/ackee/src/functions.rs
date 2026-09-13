//! ABI 1.4: component functions and events, and reflected field access.

use std::ffi::{CStr, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};

use ackee_script_api::*;

use crate::reflect::Value;
use crate::{Component, Context, Entity};

/// A parameter of a function or event, for the macros.
#[repr(transparent)]
#[derive(Debug, Clone, Copy)]
pub struct ParamEntry(AckeeParamInfo);

// SAFETY: the pointers inside refer to 'static C strings.
unsafe impl Sync for ParamEntry {}

impl ParamEntry {
    pub const fn new<T: crate::FunctionArg<'static>>(name: &'static CStr) -> Self {
        Self(AckeeParamInfo {
            name: name.as_ptr(),
            type_: T::TYPE,
            _reserved: 0,
            type_name: match T::TYPE_NAME {
                Some(n) => n.as_ptr(),
                None => std::ptr::null(),
            },
        })
    }
}

/// A function, for `#[ackee::functions]`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy)]
pub struct FunctionEntry(AckeeFunctionInfo);

// SAFETY: the pointers inside refer to 'static data.
unsafe impl Sync for FunctionEntry {}

impl FunctionEntry {
    pub const fn new(
        name: &'static CStr,
        flags: u32,
        params: &'static [ParamEntry],
        return_type: u32,
        return_type_name: Option<&'static CStr>,
        invoke: AckeeInvokeFn,
    ) -> Self {
        Self(AckeeFunctionInfo {
            name: name.as_ptr(),
            flags,
            param_count: params.len() as u32,
            params: params.as_ptr().cast(),
            return_type,
            _reserved: 0,
            return_type_name: match return_type_name {
                Some(n) => n.as_ptr(),
                None => std::ptr::null(),
            },
            invoke: Some(invoke),
        })
    }
}

/// An event, for `#[event(...)]`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy)]
pub struct EventEntry(AckeeEventInfo);

// SAFETY: the pointers inside refer to 'static data.
unsafe impl Sync for EventEntry {}

impl EventEntry {
    pub const fn new(name: &'static CStr, params: &'static [ParamEntry]) -> Self {
        Self(AckeeEventInfo {
            name: name.as_ptr(),
            param_count: params.len() as u32,
            _reserved: 0,
            params: params.as_ptr().cast(),
        })
    }
}

/// The functions of a component type, from `#[ackee::functions]`.
#[derive(Debug, Clone, Copy)]
pub struct FunctionTable {
    pub entries: &'static [FunctionEntry],
    /// Registers enums used by parameters and results.
    pub register: fn(&mut crate::__private::TypeRegistry),
}

impl FunctionTable {
    pub const EMPTY: Self = Self {
        entries: &[],
        register: |_| {},
    };
}

/// Gives every type a `__ackee_functions()` with no functions; `#[ackee::functions]`
/// defines an inherent one, which takes precedence.
pub trait NoFunctions {
    fn __ackee_functions() -> FunctionTable {
        FunctionTable::EMPTY
    }
}

impl<T> NoFunctions for T {}

/// Runs a function thunk: converts the arguments, calls `f` with the component and
/// context, and writes the result. Panics are caught and reported.
///
/// # Safety
/// The engine contract for `AckeeFunctionInfo::invoke`: `object` is a live `T`, `ctx` a
/// valid context, `args` valid for `arg_count` values, and `out` writable.
pub unsafe fn invoke<T: Component>(
    object: *mut c_void,
    ctx: *const AckeeContext,
    args: *const AckeeValue,
    arg_count: u32,
    out: *mut AckeeValue,
    name: &str,
    f: impl FnOnce(&mut T, &mut Context<'_>, &[Value<'_>]) -> Option<Option<Value<'static>>>,
) -> AckeeStatus {
    let raw_args = if arg_count == 0 || args.is_null() {
        &[][..]
    } else {
        // SAFETY: caller contract.
        unsafe { std::slice::from_raw_parts(args, arg_count as usize) }
    };
    // SAFETY: the values' strings are valid for the call (engine contract).
    let Some(values) = raw_args
        .iter()
        .map(|v| unsafe { Value::from_raw(v) })
        .collect::<Option<Vec<_>>>()
    else {
        return ACKEE_ERROR;
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller contract; the engine never calls into an object re-entrantly.
        let (this, raw) = unsafe { (&mut *object.cast::<T>(), &*ctx) };
        // SAFETY: `raw` comes from the engine.
        let mut context = unsafe { Context::from_raw(raw) };
        f(this, &mut context, &values)
    }));
    match result {
        Ok(Some(value)) => {
            if !out.is_null() {
                let raw = value.map(Value::to_raw).unwrap_or(AckeeValue {
                    type_: 0,
                    _reserved: 0,
                    data: AckeeValueData { u64_: 0 },
                });
                // SAFETY: `out` is writable (engine contract).
                unsafe { out.write(raw) };
            }
            ACKEE_OK
        }
        Ok(None) => {
            crate::log(
                crate::LogLevel::Error,
                &format!(
                    "{}::{name} was called with arguments of the wrong type",
                    T::NAME.to_str().unwrap_or("?")
                ),
            );
            ACKEE_ERROR
        }
        Err(payload) => {
            crate::__private::report_panic::<T>(name, &*payload);
            ACKEE_ERROR
        }
    }
}

fn raw_str(s: &str) -> AckeeStr {
    AckeeStr {
        data: s.as_ptr().cast(),
        length: s.len(),
    }
}

impl Context<'_> {
    /// Calls a function of a component (`"Type"` or `"module.Type"`, in any language) on
    /// an entity. Returns its result (`Some(None)` for functions without one), or `None`
    /// if the call failed.
    ///
    /// A component can't call its own functions this way while one of its callbacks runs;
    /// call the method directly instead.
    pub fn call_function(
        &mut self,
        entity: Entity,
        component: &str,
        function: &str,
        args: &[Value<'_>],
    ) -> Option<Option<Value<'static>>> {
        let raw_args: Vec<AckeeValue> = args.iter().map(|a| a.to_raw()).collect();
        // SAFETY: a zeroed value is valid.
        let mut out: AckeeValue = unsafe { std::mem::zeroed() };
        // SAFETY: the strings and arguments are valid for the call and `out` is writable.
        let status = unsafe {
            (self.api().call_function)(
                self.raw.host,
                entity.0,
                raw_str(component),
                raw_str(function),
                raw_args.as_ptr(),
                raw_args.len() as u32,
                &mut out,
            )
        };
        if status != ACKEE_OK {
            return None;
        }
        if out.type_ == 0 {
            return Some(None);
        }
        // SAFETY: results never carry strings.
        Some(unsafe { Value::from_raw(&out) })
    }

    /// Emits an event this entity's component declares with `#[event(...)]`.
    pub fn emit_event(&mut self, event: &str, args: &[Value<'_>]) -> bool {
        let raw_args: Vec<AckeeValue> = args.iter().map(|a| a.to_raw()).collect();
        // SAFETY: the string and arguments are valid for the call.
        unsafe {
            (self.api().event_emit)(
                self.raw.host,
                self.raw.entity,
                raw_str(event),
                raw_args.as_ptr(),
                raw_args.len() as u32,
            ) == ACKEE_OK
        }
    }

    /// Reads a reflected property of a component on another entity. Text is copied.
    pub fn field(&self, entity: Entity, component: &str, field: &str) -> Option<OwnedValue> {
        // SAFETY: a zeroed value is valid.
        let mut out: AckeeValue = unsafe { std::mem::zeroed() };
        // SAFETY: the strings are valid for the call and `out` is writable.
        let status = unsafe {
            (self.api().component_get_field)(
                self.raw.host,
                entity.0,
                raw_str(component),
                raw_str(field),
                &mut out,
            )
        };
        if status != ACKEE_OK {
            return None;
        }
        // SAFETY: string values point into the component and are copied right away.
        unsafe { Value::from_raw(&out) }.map(OwnedValue::from)
    }

    /// Writes a reflected property of a component on another entity.
    pub fn set_field(
        &mut self,
        entity: Entity,
        component: &str,
        field: &str,
        value: Value<'_>,
    ) -> bool {
        let raw = value.to_raw();
        // SAFETY: the strings and value are valid for the call.
        unsafe {
            (self.api().component_set_field)(
                self.raw.host,
                entity.0,
                raw_str(component),
                raw_str(field),
                &raw,
            ) == ACKEE_OK
        }
    }
}

/// A [`Value`] that owns its text.
#[derive(Debug, Clone, PartialEq)]
pub enum OwnedValue {
    Value(Value<'static>),
    String(String),
    Asset(String),
}

impl From<Value<'_>> for OwnedValue {
    fn from(value: Value<'_>) -> Self {
        match value {
            Value::String(s) => Self::String(s.to_owned()),
            Value::Asset(s) => Self::Asset(s.to_owned()),
            Value::Bool(v) => Self::Value(Value::Bool(v)),
            Value::I32(v) => Self::Value(Value::I32(v)),
            Value::I64(v) => Self::Value(Value::I64(v)),
            Value::U32(v) => Self::Value(Value::U32(v)),
            Value::U64(v) => Self::Value(Value::U64(v)),
            Value::F32(v) => Self::Value(Value::F32(v)),
            Value::F64(v) => Self::Value(Value::F64(v)),
            Value::Vec2(v) => Self::Value(Value::Vec2(v)),
            Value::Vec3(v) => Self::Value(Value::Vec3(v)),
            Value::Vec4(v) => Self::Value(Value::Vec4(v)),
            Value::Quat(v) => Self::Value(Value::Quat(v)),
            Value::Color(v) => Self::Value(Value::Color(v)),
            Value::Entity(v) => Self::Value(Value::Entity(v)),
            Value::Enum(v) => Self::Value(Value::Enum(v)),
        }
    }
}
