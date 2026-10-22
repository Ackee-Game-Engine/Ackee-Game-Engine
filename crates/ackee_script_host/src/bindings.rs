//! Listening across entities (Phase 37f, ABI 1.25): one component's function bound to another
//! entity's event, and script components found, added and removed by type.
//!
//! A binding names the event's source entity and the event, and the listener entity, its
//! script component and the function to call. When the source emits the event, every binding
//! of it is queued in the order the bindings were made, and the calls run at the start of the
//! next update, after the graphs listening on the source itself (`on.*` nodes). A call to a
//! listener that has gone since is dropped, and a binding ends when either entity is
//! despawned or the listener's component removed, so nothing is ever called on a dead object.
//!
//! Every entity also has a `Destroyed` event of the made-up component [`ENTITY_COMPONENT`],
//! raised as it is despawned: a graph on the entity hears it before `EndPlay`, and bindings to
//! it are called with the entity already gone.

use std::ffi::c_void;

use ackee_ecs::{Entity, World};
use ackee_reflect::EventDesc;
use ackee_script_api::{ACKEE_ERROR, ACKEE_OK, AckeeEntity, AckeeStatus, AckeeStr};

use crate::api::{HostRequest, with_host};
use crate::error::ScriptError;
use crate::{ScriptEvent, ScriptHost, from_abi_entity, to_abi_entity};

/// The made-up component whose `Destroyed` event every entity raises as it is despawned.
pub const ENTITY_COMPONENT: &str = "entity";
/// The name of that event.
pub const DESTROYED_EVENT: &str = "Destroyed";
/// The made-up component whose `ClientConnected` and `ClientDisconnected` events a server
/// raises on every scripted entity, with the client's number.
pub const NET_COMPONENT: &str = "net";

/// One component's function bound to another entity's event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventBinding {
    /// The entity whose event it is.
    pub source: Entity,
    pub event: String,
    /// The entity the function is called on.
    pub listener: Entity,
    /// The listener's script component, qualified.
    pub component: String,
    pub function: String,
}

/// A binding's call waiting for the next update.
#[derive(Debug, Clone)]
pub(crate) struct BoundCall {
    pub binding: EventBinding,
    pub args: Vec<ackee_reflect::PropertyValue>,
}

impl ScriptHost {
    /// The event `name` that `source` can raise: one a script component on it declares, or
    /// every entity's `Destroyed`.
    pub(crate) fn bindable_event(
        &self,
        world: &World,
        source: Entity,
        name: &str,
    ) -> Option<EventDesc> {
        if name == DESTROYED_EVENT {
            return Some(EventDesc {
                name: name.to_owned(),
                params: Vec::new(),
            });
        }
        self.find_event(world, source, name).map(|(_, desc)| desc)
    }

    /// Checks a binding against the world and the loaded types, qualifying its component.
    pub(crate) fn check_binding(
        &self,
        world: &World,
        mut binding: EventBinding,
    ) -> Result<EventBinding, ScriptError> {
        binding.component = self.resolve_type(&binding.component)?;
        if !self.has_script(world, binding.listener, &binding.component) {
            return Err(ScriptError::MissingComponent {
                entity: binding.listener,
                type_name: binding.component,
            });
        }
        let function = self
            .functions(&binding.component)
            .into_iter()
            .find(|f| f.name == binding.function)
            .ok_or_else(|| ScriptError::UnknownFunction {
                type_name: binding.component.clone(),
                function: binding.function.clone(),
            })?;
        let event = self
            .bindable_event(world, binding.source, &binding.event)
            .ok_or_else(|| {
                ScriptError::InvalidArguments(format!(
                    "no script component of the source declares the event `{}`",
                    binding.event
                ))
            })?;
        let matches = function.params.len() == event.params.len()
            && function
                .params
                .iter()
                .zip(&event.params)
                .all(|(f, e)| f.ty == e.ty);
        if !matches {
            return Err(ScriptError::InvalidArguments(format!(
                "`{}` doesn't take what the event `{}` carries",
                binding.function, binding.event
            )));
        }
        Ok(binding)
    }

    /// Binds a function of a script component on one entity to another entity's event (see
    /// the module documentation). Binding the same function to the same event again does
    /// nothing.
    pub fn bind_event(&mut self, world: &World, binding: EventBinding) -> Result<(), ScriptError> {
        let binding = self.check_binding(world, binding)?;
        if !self.bindings.contains(&binding) {
            self.bindings.push(binding);
        }
        Ok(())
    }

    /// Ends a binding; `false` when there was none. The component may be a short name.
    pub fn unbind_event(&mut self, mut binding: EventBinding) -> bool {
        if let Ok(qualified) = self.resolve_type(&binding.component) {
            binding.component = qualified;
        }
        let before = self.bindings.len();
        self.bindings.retain(|b| *b != binding);
        self.bindings.len() != before
    }

    /// The bindings in the order they were made.
    pub fn event_bindings(&self) -> &[EventBinding] {
        &self.bindings
    }

    /// Queues the calls of every binding of these events, event by event and, within one,
    /// in the order the bindings were made.
    pub(crate) fn queue_bound_calls(&mut self, events: &[ScriptEvent]) {
        for event in events {
            for binding in &self.bindings {
                if binding.source == event.entity && binding.event == event.name {
                    self.bound_calls.push(BoundCall {
                        binding: binding.clone(),
                        args: event.args.clone(),
                    });
                }
            }
        }
    }

    /// Ends the bindings an entity is in: as the listener when `listener`, as the source
    /// otherwise.
    pub(crate) fn drop_bindings(&mut self, entity: Entity, listener: bool) {
        self.bindings.retain(|b| {
            if listener {
                b.listener != entity
            } else {
                b.source != entity
            }
        });
    }

    /// Runs the calls bindings queued, dropping those whose listener has gone.
    pub(crate) fn run_bound_calls(&mut self, world: &mut World) {
        let calls = std::mem::take(&mut self.bound_calls);
        for call in calls {
            let binding = &call.binding;
            if !world.is_alive(binding.listener)
                || !self.has_script(world, binding.listener, &binding.component)
            {
                continue;
            }
            if let Err(error) = self.invoke_function(
                world,
                binding.listener,
                &binding.component,
                &binding.function,
                &call.args,
            ) {
                ackee_core::log::warn!(
                    target: "script",
                    %error,
                    event = %binding.event,
                    function = %binding.function,
                    "a bound event handler failed"
                );
            }
        }
    }

    /// Removes a script component from an entity, after its `on_end_play` (or a graph's
    /// `EndPlay`) if it began play; its bindings as a listener end. `false` when the entity
    /// hasn't got it.
    pub fn remove_script(&mut self, world: &mut World, entity: Entity, type_name: &str) -> bool {
        let Ok(qualified) = self.resolve_type(type_name) else {
            return false;
        };
        let Some(id) = self.component_id(&qualified) else {
            return false;
        };
        if !world.has_by_id(entity, id) {
            return false;
        }
        self.end_play_one(world, entity, &qualified);
        self.bindings
            .retain(|b| !(b.listener == entity && b.component == qualified));
        // Its observers (ABI 1.47) end with it.
        crate::api_reactivity::drop_observers(world, |o| {
            o.observer == entity && o.component == qualified
        });
        let removed = world.remove_by_id(entity, id);
        // And what a graph component was waiting on.
        self.cancel_orphaned_waits(world);
        removed
    }

    /// The entities holding a script component, oldest first.
    pub fn entities_with_script(&self, world: &World, type_name: &str) -> Vec<Entity> {
        let Some(id) = self
            .resolve_type(type_name)
            .ok()
            .and_then(|q| self.component_id(&q))
        else {
            return Vec::new();
        };
        let mut entities: Vec<Entity> = world.entities_with(id);
        entities.sort_by_key(|e| e.index());
        entities
    }

    /// Applies what callbacks asked for, in order: bindings, and components added and removed.
    pub(crate) fn apply_requests(&mut self, world: &mut World, requests: Vec<HostRequest>) {
        for request in requests {
            match request {
                HostRequest::Bind(binding) => {
                    if !self.bindings.contains(&binding) {
                        self.bindings.push(binding);
                    }
                }
                HostRequest::Unbind(binding) => {
                    self.bindings.retain(|b| *b != binding);
                }
                HostRequest::Add(entity, type_name) => {
                    if world.is_alive(entity)
                        && !self.has_script(world, entity, &type_name)
                        && let Err(error) = self.add_script(world, entity, &type_name)
                    {
                        ackee_core::log::warn!(target: "script", %error, "component_add failed");
                    }
                }
                HostRequest::Remove(entity, type_name) => {
                    self.remove_script(world, entity, &type_name);
                }
            }
        }
    }
}

/// # Safety
/// `s` must be null or valid for its length.
unsafe fn text<'a>(s: AckeeStr) -> Option<&'a str> {
    if s.data.is_null() {
        return None;
    }
    // SAFETY: caller contract.
    let bytes = unsafe { std::slice::from_raw_parts(s.data.cast::<u8>(), s.length) };
    std::str::from_utf8(bytes).ok()
}

/// # Safety
/// Module contract: valid strings.
unsafe fn binding_arg(
    source: AckeeEntity,
    event: AckeeStr,
    listener: AckeeEntity,
    component: AckeeStr,
    function: AckeeStr,
) -> Option<EventBinding> {
    // SAFETY: caller contract.
    let (event, component, function) = unsafe { (text(event)?, text(component)?, text(function)?) };
    Some(EventBinding {
        source: from_abi_entity(source),
        event: event.to_owned(),
        listener: from_abi_entity(listener),
        component: component.to_owned(),
        function: function.to_owned(),
    })
}

pub(crate) unsafe extern "C" fn event_bind(
    host: *mut c_void,
    source: AckeeEntity,
    event: AckeeStr,
    listener: AckeeEntity,
    component: AckeeStr,
    function: AckeeStr,
) -> AckeeStatus {
    // SAFETY: module contract.
    let Some(binding) = (unsafe { binding_arg(source, event, listener, component, function) })
    else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |state, world| {
        // SAFETY: the host outlives every callback it runs.
        let Some(script_host) = (unsafe { state.script_host.as_ref() }) else {
            return ACKEE_ERROR;
        };
        match script_host.check_binding(world, binding) {
            Ok(binding) => {
                state.requests.push(HostRequest::Bind(binding));
                ACKEE_OK
            }
            Err(error) => {
                ackee_core::log::warn!(target: "script", %error, "event_bind");
                ACKEE_ERROR
            }
        }
    })
}

pub(crate) unsafe extern "C" fn event_unbind(
    host: *mut c_void,
    source: AckeeEntity,
    event: AckeeStr,
    listener: AckeeEntity,
    component: AckeeStr,
    function: AckeeStr,
) -> AckeeStatus {
    // SAFETY: module contract.
    let Some(mut binding) = (unsafe { binding_arg(source, event, listener, component, function) })
    else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |state, _| {
        // SAFETY: the host outlives every callback it runs.
        if let Some(script_host) = unsafe { state.script_host.as_ref() }
            && let Ok(qualified) = script_host.resolve_type(&binding.component)
        {
            binding.component = qualified;
        }
        state.requests.push(HostRequest::Unbind(binding));
        ACKEE_OK
    })
}

pub(crate) unsafe extern "C" fn component_has(
    host: *mut c_void,
    entity: AckeeEntity,
    component: AckeeStr,
) -> bool {
    // SAFETY: module contract.
    let Some(component) = (unsafe { text(component) }) else {
        return false;
    };
    with_host(host, false, |state, world| {
        // SAFETY: the host outlives every callback it runs.
        let Some(script_host) = (unsafe { state.script_host.as_ref() }) else {
            return false;
        };
        script_host
            .resolve_type(component)
            .is_ok_and(|q| script_host.has_script(world, from_abi_entity(entity), &q))
    })
}

/// A request to add or remove a component, checked now and applied when the callback returns.
///
/// # Safety
/// Module contract: a valid string.
unsafe fn component_request(
    host: *mut c_void,
    entity: AckeeEntity,
    component: AckeeStr,
    add: bool,
) -> AckeeStatus {
    // SAFETY: module contract.
    let Some(component) = (unsafe { text(component) }) else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |state, world| {
        // SAFETY: the host outlives every callback it runs.
        let Some(script_host) = (unsafe { state.script_host.as_ref() }) else {
            return ACKEE_ERROR;
        };
        let entity = from_abi_entity(entity);
        let Ok(qualified) = script_host.resolve_type(component) else {
            return ACKEE_ERROR;
        };
        if !world.is_alive(entity) || script_host.has_script(world, entity, &qualified) == add {
            return ACKEE_ERROR;
        }
        state.requests.push(if add {
            HostRequest::Add(entity, qualified)
        } else {
            HostRequest::Remove(entity, qualified)
        });
        ACKEE_OK
    })
}

pub(crate) unsafe extern "C" fn component_add(
    host: *mut c_void,
    entity: AckeeEntity,
    component: AckeeStr,
) -> AckeeStatus {
    // SAFETY: forwarded module contract.
    unsafe { component_request(host, entity, component, true) }
}

pub(crate) unsafe extern "C" fn component_remove(
    host: *mut c_void,
    entity: AckeeEntity,
    component: AckeeStr,
) -> AckeeStatus {
    // SAFETY: forwarded module contract.
    unsafe { component_request(host, entity, component, false) }
}

pub(crate) unsafe extern "C" fn entities_with_component(
    host: *mut c_void,
    component: AckeeStr,
    out: *mut AckeeEntity,
    capacity: u32,
) -> u32 {
    // SAFETY: module contract.
    let Some(component) = (unsafe { text(component) }) else {
        return 0;
    };
    with_host(host, 0, |state, world| {
        // SAFETY: the host outlives every callback it runs.
        let Some(script_host) = (unsafe { state.script_host.as_ref() }) else {
            return 0;
        };
        let entities = script_host.entities_with_script(world, component);
        if !out.is_null() {
            for (i, entity) in entities.iter().take(capacity as usize).enumerate() {
                // SAFETY: `out` holds `capacity` entities (module contract).
                unsafe { out.add(i).write(to_abi_entity(*entity)) };
            }
        }
        u32::try_from(entities.len()).unwrap_or(u32::MAX)
    })
}
