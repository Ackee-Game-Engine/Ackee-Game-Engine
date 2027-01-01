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

/// A module's own function (ABI 1.59), which a rule in a scene's rules file calls as
/// `module.name`: a type `#[rule_function]` names as the function is, so `ackee::module!`'s
/// `functions:` list can name it.
pub trait RuleFunction {
    fn entry() -> RuleFunctionEntry;
}

/// What `#[rule_function]` makes of a function.
#[derive(Debug, Clone, Copy)]
pub struct RuleFunctionEntry {
    pub entry: FunctionEntry,
    /// Registers enums its parameters use.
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

/// One test a component runs (ABI 1.30): what `#[ackee::test]` declares. Strings end in NUL.
#[derive(Debug, Clone, Copy)]
pub struct TestDecl {
    pub name: &'static str,
    pub component: &'static str,
    pub scene: &'static str,
    pub replay: Option<&'static str>,
    pub frames: u32,
}

/// The default for components without `#[ackee::test]`: they run no test. The attribute adds
/// an inherent `__ackee_test`, which `module!` finds first.
pub trait NoTest {
    fn __ackee_test() -> Option<TestDecl> {
        None
    }
}

impl<T> NoTest for T {}

/// The arguments of a call, or `None` if one is of no known type.
///
/// # Safety
/// `args` must be null or valid for `arg_count` values, whose strings are valid for the call.
unsafe fn read_args<'a>(args: *const AckeeValue, arg_count: u32) -> Option<Vec<Value<'a>>> {
    if arg_count == 0 || args.is_null() {
        return Some(Vec::new());
    }
    // SAFETY: caller contract.
    let raw = unsafe { std::slice::from_raw_parts(args, arg_count as usize) };
    // SAFETY: as above.
    raw.iter().map(|v| unsafe { Value::from_raw(v) }).collect()
}

/// Runs a rule function's thunk: converts the arguments, calls `f` with the context, and catches
/// a panic.
///
/// # Safety
/// The engine contract for [`AckeeModuleExt::functions`]: `ctx` is a valid context, and `args` is
/// valid for `arg_count` values.
pub unsafe fn invoke_rule(
    ctx: *const AckeeContext,
    args: *const AckeeValue,
    arg_count: u32,
    name: &'static CStr,
    f: impl FnOnce(&mut Context<'_>, &[Value<'_>]) -> Option<()>,
) -> AckeeStatus {
    // SAFETY: caller contract.
    let (ctx, values) = unsafe { (&*ctx, read_args(args, arg_count)) };
    let name = name.to_str().unwrap_or("?");
    let result = catch_unwind(AssertUnwindSafe(|| f(&mut Context { raw: ctx }, &values?)));
    let problem = match result {
        Ok(Some(())) => return ACKEE_OK,
        Ok(None) => "was called with arguments of the wrong type".to_owned(),
        Err(payload) => format!("panicked: {}", crate::__private::panic_text(&*payload)),
    };
    crate::log(
        crate::LogLevel::Error,
        &format!("rule function {name} {problem}"),
    );
    ACKEE_ERROR
}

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
    // SAFETY: caller contract; the values' strings are valid for the call.
    let Some(values) = (unsafe { read_args(args, arg_count) }) else {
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

    /// Whether the engine binds handlers to other entities' events and finds, adds and
    /// removes components by type (ABI 1.25).
    pub fn has_event_bindings(&self) -> bool {
        self.api().abi_minor >= ACKEE_EVENT_BIND_MINOR
    }

    /// Binds the function `function` of the component `component` on `listener` to the event
    /// `event` that a component of `source` emits (ABI 1.25). Each time `source` emits it, the
    /// function is called with the event's arguments at the start of the next update; the
    /// bindings of one event are called in the order they were made, and a binding ends when
    /// either entity is despawned. Every entity also raises `Destroyed` as it goes. Takes
    /// effect when the callback returns. False, binding nothing, when the listener hasn't got
    /// the component, the component the function, the source the event, or the function's
    /// parameters aren't the event's; and on an engine older than 1.25.
    pub fn bind_event(
        &mut self,
        source: Entity,
        event: &str,
        listener: Entity,
        component: &str,
        function: &str,
    ) -> bool {
        if !self.has_event_bindings() {
            return false;
        }
        // SAFETY: the strings are valid for the call.
        unsafe {
            (self.api().event_bind)(
                self.raw.host,
                source.0,
                raw_str(event),
                listener.0,
                raw_str(component),
                raw_str(function),
            ) == ACKEE_OK
        }
    }

    /// Ends a binding [`Context::bind_event`] made.
    pub fn unbind_event(
        &mut self,
        source: Entity,
        event: &str,
        listener: Entity,
        component: &str,
        function: &str,
    ) -> bool {
        if !self.has_event_bindings() {
            return false;
        }
        // SAFETY: the strings are valid for the call.
        unsafe {
            (self.api().event_unbind)(
                self.raw.host,
                source.0,
                raw_str(event),
                listener.0,
                raw_str(component),
                raw_str(function),
            ) == ACKEE_OK
        }
    }

    /// Whether `entity` has the script component `component` (`module.Type`, or a short name
    /// one module uses). False on an engine older than 1.25.
    pub fn has_component(&self, entity: Entity, component: &str) -> bool {
        // SAFETY: the string is valid for the call.
        self.has_event_bindings()
            && unsafe { (self.api().component_has)(self.raw.host, entity.0, raw_str(component)) }
    }

    /// Adds the script component `component` to `entity` when the callback returns; it begins
    /// play on the next update. False for a type no module has or one the entity holds.
    pub fn add_component(&mut self, entity: Entity, component: &str) -> bool {
        // SAFETY: the string is valid for the call.
        self.has_event_bindings()
            && unsafe {
                (self.api().component_add)(self.raw.host, entity.0, raw_str(component)) == ACKEE_OK
            }
    }

    /// Removes the script component `component` from `entity` when the callback returns,
    /// after its `on_end_play`. False when the entity hasn't got it.
    pub fn remove_component(&mut self, entity: Entity, component: &str) -> bool {
        // SAFETY: the string is valid for the call.
        self.has_event_bindings()
            && unsafe {
                (self.api().component_remove)(self.raw.host, entity.0, raw_str(component))
                    == ACKEE_OK
            }
    }

    /// The entities holding the script component `component`, oldest first.
    pub fn entities_with(&self, component: &str) -> Vec<Entity> {
        if !self.has_event_bindings() {
            return Vec::new();
        }
        let mut out = vec![AckeeEntity::default(); 16];
        loop {
            // SAFETY: the string is valid for the call and `out` holds its length.
            let count = unsafe {
                (self.api().entities_with_component)(
                    self.raw.host,
                    raw_str(component),
                    out.as_mut_ptr(),
                    out.len() as u32,
                )
            } as usize;
            if count <= out.len() {
                out.truncate(count);
                return out.into_iter().map(Entity).collect();
            }
            out.resize(count, AckeeEntity::default());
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
