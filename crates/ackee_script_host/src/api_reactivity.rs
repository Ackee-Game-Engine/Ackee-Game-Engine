//! ABI 1.47 (Phase 66): required components and observers, on the ECS's reactivity
//! (`ackee_ecs::World::require` and `World::observe`).
//!
//! **Names.** A component is named as gameplay names it elsewhere: a module's component
//! (`module.Type`, or a short name only one module uses), or an engine component the
//! [`ReactivityApi`](crate::ReactivityApi) knows (`Transform`, `PointLight`). A qualified
//! module name is looked up first, then the engine's names, then the modules' short names.
//!
//! **Requirements** are the ECS's own: a required module component is made the way
//! [`ScriptHost::add_script`] makes one (constructed, and begun at the next update), a required
//! engine component by the bridge's inserter, both at the moment the requiring component
//! arrives. They last until the modules are unloaded ([`ScriptHost::unload_all`]), which ends
//! every requirement gameplay declared, engine components' among them.
//!
//! **Declared requirements** (ABI 1.49, Phase 66a) are a module's own: each component's
//! extension entry lists the components it requires (a graph component's asset, `requires`).
//! They are resolved once a load has registered its module's components, the declaring
//! module's own short name first; a name nothing has yet stays pending and is tried again after
//! every later load and reload. They end when their module is unloaded, and a hot reload ends
//! its module's and reads them again.
//!
//! **Observers.** The ECS runs an observer's closure with the world borrowed — at a stage's
//! command flush, or at once for a removal, perhaps while the host itself is running a
//! callback — so a script observer's closure never calls into the host. It queues an
//! [`ObserverCall`] on the world's [`PendingObserverCalls`], and the host makes the queued calls
//! on the main thread at fixed points: **at the start of every [`ScriptHost::update`] (after
//! bound events) and every [`ScriptHost::fixed_update`]**, oldest first. The queue fills in the
//! ECS's own order (triggers in the order they happened, each trigger's observers in the order
//! they were added), which is the schedule's serial order, so the calls are the same at one
//! thread or many. Calls queued while the drained ones run wait for the next drain, so
//! observers that answer each other cannot loop within one.
//!
//! A queued call is dropped when its observer was removed since, or its observer entity or
//! component has gone. An observer ends with `observer_remove`, when its component is removed
//! from its entity through the host, and when its entity is despawned (at once through the
//! host, else at the next drain).

use std::collections::BTreeMap;
use std::ffi::{c_char, c_void};
use std::ptr::NonNull;
use std::sync::Arc;

use ackee_ecs::{ComponentId, Entity, ObserverFn, ObserverId, RequireFn, Trigger, World};
use ackee_reflect::{PropertyValue, TypeDesc};
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::text;
use crate::slot::ScriptType;
use crate::{ScriptHost, from_abi_entity};

/// A call an observer queued, waiting for the host (see the module documentation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObserverCall {
    /// The observer's id, as [`ScriptHost::add_observer`] gave it.
    pub id: u32,
    /// The entity whose script component's function is called.
    pub observer: Entity,
    /// That component, qualified.
    pub component: String,
    pub function: String,
    /// The entity the trigger happened to: the call's one argument.
    pub subject: Entity,
}

/// The observer calls waiting for the host, oldest first. A world resource: the observers'
/// closures push to it, and the host takes it at the start of each update and fixed update.
#[derive(Debug, Default)]
pub struct PendingObserverCalls(pub Vec<ObserverCall>);

/// A script component's function observing a trigger (ABI 1.47).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptObserver {
    pub observer: Entity,
    /// The observer's script component, qualified.
    pub component: String,
    pub function: String,
    pub trigger: Trigger,
    /// The ECS observer that queues its calls.
    pub ecs: ObserverId,
}

/// The script observers by the id gameplay holds. A world resource, so the ABI can add and
/// remove them from inside a callback.
#[derive(Debug, Default)]
pub struct ScriptObservers {
    /// The last id given; ids start at 1, as 0 means refused.
    last: u32,
    by_id: BTreeMap<u32, ScriptObserver>,
}

impl ScriptObservers {
    /// The observer with this id.
    pub fn get(&self, id: u32) -> Option<&ScriptObserver> {
        self.by_id.get(&id)
    }

    /// Every observer, by id.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &ScriptObserver)> {
        self.by_id.iter().map(|(&id, o)| (id, o))
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    fn next_id(&mut self) -> u32 {
        loop {
            self.last = self.last.wrapping_add(1);
            if self.last != 0 && !self.by_id.contains_key(&self.last) {
                return self.last;
            }
        }
    }
}

fn observers_mut(world: &mut World) -> &mut ScriptObservers {
    if !world.contains_resource::<ScriptObservers>() {
        world.insert_resource(ScriptObservers::default());
    }
    world
        .resource_mut::<ScriptObservers>()
        .expect("inserted above")
}

/// Ends the script observers `which` picks, and the ECS observers behind them.
pub(crate) fn drop_observers(world: &mut World, which: impl Fn(&ScriptObserver) -> bool) {
    let Some(observers) = world.resource_mut::<ScriptObservers>() else {
        return;
    };
    let mut ended = Vec::new();
    observers.by_id.retain(|_, o| {
        let end = which(o);
        if end {
            ended.push(o.ecs);
        }
        !end
    });
    for ecs in ended {
        world.unobserve(ecs);
    }
}

/// The requirements gameplay declared through [`ScriptHost::require_component`], as
/// (component, required) pairs in the order they were first made. A world resource, so
/// [`ScriptHost::unload_all`] can end them with the modules that made them.
#[derive(Debug, Default)]
struct ScriptRequirements(Vec<(ComponentId, ComponentId)>);

fn requirements_mut(world: &mut World) -> &mut ScriptRequirements {
    if !world.contains_resource::<ScriptRequirements>() {
        world.insert_resource(ScriptRequirements::default());
    }
    world
        .resource_mut::<ScriptRequirements>()
        .expect("inserted above")
}

/// Ends every requirement gameplay declared: their modules are going, and a required module
/// component could no longer be made.
pub(crate) fn drop_requirements(world: &mut World) {
    let Some(made) = world.remove_resource::<ScriptRequirements>() else {
        return;
    };
    for (component, required) in made.0 {
        world.unrequire(component, required);
    }
}

/// A script type's record, for a requirement to make objects of it.
#[derive(Debug, Clone, Copy)]
struct TypeRecord(NonNull<ScriptType>);

// SAFETY: type records are never freed or moved, and a requirement only reads one (its code,
// layout and graph) where the world is mutated, as the host itself does.
unsafe impl Send for TypeRecord {}
// SAFETY: as above.
unsafe impl Sync for TypeRecord {}

impl TypeRecord {
    /// Taken by method, so a closure captures the whole record (which is `Send`), not its
    /// pointer.
    fn get(self) -> NonNull<ScriptType> {
        self.0
    }
}

/// What a component name names.
#[derive(Debug, Clone, Copy)]
enum Named {
    /// A module's component: its type's index.
    Script(usize),
    /// An engine component the bridge knows.
    Engine(ComponentId),
}

impl ScriptHost {
    /// A live module type by its qualified name.
    fn script_index(&self, qualified: &str) -> Option<usize> {
        self.type_by_name
            .get(qualified)
            .copied()
            .filter(|&i| self.ty(i).vtable.is_some())
    }

    /// Resolves a component name (see the module documentation).
    fn named(&self, world: &mut World, name: &str) -> Option<Named> {
        if name.is_empty() {
            return None;
        }
        if let Some(index) = self.script_index(name) {
            return Some(Named::Script(index));
        }
        if let Some(id) = self
            .reactivity_api()
            .and_then(|api| api.component(world, name))
        {
            return Some(Named::Engine(id));
        }
        let qualified = self.resolve_type(name).ok()?;
        self.script_index(&qualified).map(Named::Script)
    }

    fn named_id(&self, named: Named) -> ComponentId {
        match named {
            Named::Script(index) => self.ty(index).component_id,
            Named::Engine(id) => id,
        }
    }

    /// From now on, whenever `component` is added to an entity that lacks `required`, a
    /// `required` with its defaults is added too, at once (ABI 1.47's `component_require`).
    /// False for a name nothing knows, an engine component the engine cannot add with its
    /// defaults as `required`, and a component requiring itself.
    pub fn require_component(&self, world: &mut World, component: &str, required: &str) -> bool {
        let (Some(component), Some(named)) =
            (self.named(world, component), self.named(world, required))
        else {
            return false;
        };
        let component = self.named_id(component);
        let Some(required_id) = self.require_named(world, component, named, required) else {
            return false;
        };
        let made = requirements_mut(world);
        if !made.0.contains(&(component, required_id)) {
            made.0.push((component, required_id));
        }
        true
    }

    /// Makes `component` require what `named` names (`required` as it was written), through the
    /// ECS; the required component's id, or `None` for a component requiring itself or an
    /// engine component the bridge cannot add with its defaults.
    fn require_named(
        &self,
        world: &mut World,
        component: ComponentId,
        named: Named,
        required: &str,
    ) -> Option<ComponentId> {
        let required_id = self.named_id(named);
        if component == required_id {
            return None;
        }
        let insert: RequireFn = match named {
            Named::Script(index) => {
                let record = TypeRecord(self.types[index]);
                Arc::new(move |world: &mut World, entity: Entity| {
                    if let Err(error) = crate::insert_script(world, entity, record.get()) {
                        ackee_core::log::warn!(
                            target: "script",
                            %error,
                            "a required script component could not be added"
                        );
                    }
                })
            }
            Named::Engine(_) => self.reactivity_api()?.inserter(required)?,
        };
        world.require(component, required_id, insert);
        Some(required_id)
    }

    /// Records what `module`'s components declare they require (ABI 1.49), still to be met.
    pub(crate) fn declare_requirements(
        &mut self,
        module: usize,
        module_name: &str,
        components: &[crate::module::ComponentDef],
    ) {
        for component in components {
            for required in &component.requires {
                self.declared.push(Declared {
                    module,
                    module_name: module_name.to_owned(),
                    component: format!("{module_name}.{}", component.name),
                    required: required.clone(),
                    made: None,
                });
            }
        }
    }

    /// Meets every declared requirement whose names now resolve, in the order they were
    /// declared; the rest stay pending.
    pub(crate) fn resolve_declared(&mut self, world: &mut World) {
        for index in 0..self.declared.len() {
            let declared = &self.declared[index];
            if declared.made.is_some() {
                continue;
            }
            let Some(component) = self.script_index(&declared.component) else {
                continue;
            };
            let own = format!("{}.{}", declared.module_name, declared.required);
            let named = match self.script_index(&own) {
                Some(index) => Some(Named::Script(index)),
                None => self.named(world, &declared.required),
            };
            let Some(named) = named else {
                continue;
            };
            let component = self.ty(component).component_id;
            let required = declared.required.clone();
            match self.require_named(world, component, named, &required) {
                Some(required_id) => self.declared[index].made = Some((component, required_id)),
                None => ackee_core::log::warn!(
                    target: "script",
                    component = %self.declared[index].component,
                    required = %required,
                    "a declared requirement cannot be met"
                ),
            }
        }
    }

    /// Ends the declared requirements of the modules `which` picks, and forgets them. A pair
    /// gameplay also declared at run time is left to `drop_requirements`.
    pub(crate) fn end_declared(&mut self, world: &mut World, which: impl Fn(usize) -> bool) {
        let runtime: Vec<(ComponentId, ComponentId)> = world
            .resource::<ScriptRequirements>()
            .map(|made| made.0.clone())
            .unwrap_or_default();
        let (ended, kept): (Vec<Declared>, Vec<Declared>) = std::mem::take(&mut self.declared)
            .into_iter()
            .partition(|declared| which(declared.module));
        self.declared = kept;
        for declared in ended {
            if let Some(pair) = declared.made
                && !runtime.contains(&pair)
                && !self.declared.iter().any(|other| other.made == Some(pair))
            {
                world.unrequire(pair.0, pair.1);
            }
        }
    }

    /// The requirements modules declared (ABI 1.49): the declaring component's qualified name,
    /// the required component's name as declared, and whether it is met (pending otherwise),
    /// in the order they were declared.
    pub fn declared_requirements(&self) -> Vec<(String, String, bool)> {
        self.declared
            .iter()
            .map(|d| (d.component.clone(), d.required.clone(), d.made.is_some()))
            .collect()
    }

    /// Calls the function `function` of the script component `component` on `observer` with
    /// the entity a trigger happens to, each time it happens (ABI 1.47's `observer_add`):
    /// `kind` is one of the `ACKEE_OBSERVE_*` constants and `subject` the component or event
    /// it watches. The observer's id, or `None` when refused: a dead `observer` or one without
    /// the component, a function that does not take exactly one entity, an unknown kind, or
    /// an unknown or empty subject.
    pub fn add_observer(
        &self,
        world: &mut World,
        observer: Entity,
        component: &str,
        function: &str,
        kind: u32,
        subject: &str,
    ) -> Option<u32> {
        if !world.is_alive(observer) {
            return None;
        }
        let component = self.resolve_type(component).ok()?;
        if !self.has_script(world, observer, &component) {
            return None;
        }
        let takes_an_entity = self.functions(&component).iter().any(|f| {
            f.name == function
                && matches!(f.params.as_slice(), [param] if param.ty == TypeDesc::Entity)
        });
        if !takes_an_entity {
            return None;
        }
        let trigger = match kind {
            ACKEE_OBSERVE_EVENT if !subject.is_empty() => Trigger::Event(subject.to_owned()),
            ACKEE_OBSERVE_ADDED | ACKEE_OBSERVE_CHANGED | ACKEE_OBSERVE_REMOVED => {
                let id = self.named(world, subject).map(|n| self.named_id(n))?;
                match kind {
                    ACKEE_OBSERVE_ADDED => Trigger::Added(id),
                    ACKEE_OBSERVE_CHANGED => Trigger::Changed(id),
                    _ => Trigger::Removed(id),
                }
            }
            _ => return None,
        };
        let id = observers_mut(world).next_id();
        let template = ObserverCall {
            id,
            observer,
            component: component.clone(),
            function: function.to_owned(),
            subject: observer,
        };
        let run: ObserverFn = Arc::new(move |world: &mut World, subject: Entity| {
            let call = ObserverCall {
                subject,
                ..template.clone()
            };
            match world.resource_mut::<PendingObserverCalls>() {
                Some(pending) => pending.0.push(call),
                None => {
                    world.insert_resource(PendingObserverCalls(vec![call]));
                }
            }
        });
        let ecs = world.observe(trigger.clone(), run);
        observers_mut(world).by_id.insert(
            id,
            ScriptObserver {
                observer,
                component,
                function: function.to_owned(),
                trigger,
                ecs,
            },
        );
        Some(id)
    }

    /// Ends an observer [`ScriptHost::add_observer`] added; calls it already queued are
    /// dropped. False for an id that is not an observer.
    pub fn remove_observer(world: &mut World, id: u32) -> bool {
        let Some(observer) = world
            .resource_mut::<ScriptObservers>()
            .and_then(|observers| observers.by_id.remove(&id))
        else {
            return false;
        };
        world.unobserve(observer.ecs);
        true
    }

    /// Triggers the event `event` on `entity` for the event observers of that name, at the
    /// next command flush (ABI 1.47's `event_trigger`). False for a dead entity or an empty
    /// name.
    pub fn trigger_event(world: &mut World, entity: Entity, event: &str) -> bool {
        if !world.is_alive(entity) || event.is_empty() {
            return false;
        }
        world.trigger_event(entity, event);
        true
    }

    /// Makes the calls observers queued (see the module documentation): ends the observers
    /// whose entity has gone, then calls each queued function, oldest first, skipping those
    /// whose observer, entity or component has gone since.
    pub(crate) fn run_observer_calls(&mut self, world: &mut World) {
        if world
            .resource::<ScriptObservers>()
            .is_some_and(|observers| !observers.is_empty())
        {
            let dead: Vec<Entity> = world
                .resource::<ScriptObservers>()
                .map(|observers| {
                    observers
                        .by_id
                        .values()
                        .map(|o| o.observer)
                        .filter(|&e| !world.is_alive(e))
                        .collect()
                })
                .unwrap_or_default();
            if !dead.is_empty() {
                drop_observers(world, |o| dead.contains(&o.observer));
            }
        }
        let calls = match world.resource_mut::<PendingObserverCalls>() {
            Some(pending) if !pending.0.is_empty() => std::mem::take(&mut pending.0),
            _ => return,
        };
        for call in calls {
            let current = world
                .resource::<ScriptObservers>()
                .is_some_and(|observers| observers.by_id.contains_key(&call.id));
            if !current
                || !world.is_alive(call.observer)
                || !self.has_script(world, call.observer, &call.component)
            {
                continue;
            }
            if let Err(error) = self.invoke_function(
                world,
                call.observer,
                &call.component,
                &call.function,
                &[PropertyValue::Entity(call.subject.to_bits())],
            ) {
                ackee_core::log::warn!(
                    target: "script",
                    %error,
                    function = %call.function,
                    "an observer failed"
                );
            }
        }
    }
}

/// The host running the callback, with the world.
fn with_reactivity<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&ScriptHost, &mut World) -> T,
) -> T {
    with_host(host, None, |state, world| {
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`).
        let script_host = unsafe { state.script_host.as_ref() }?;
        Some(f(script_host, world))
    })
    .unwrap_or(default)
}

pub(crate) unsafe extern "C" fn component_require(
    host: *mut c_void,
    component: *const c_char,
    component_length: usize,
    required: *const c_char,
    required_length: usize,
) -> bool {
    // SAFETY: the module passes valid strings.
    let names = unsafe {
        (
            text(component, component_length),
            text(required, required_length),
        )
    };
    let (Some(component), Some(required)) = names else {
        return false;
    };
    with_reactivity(host, false, |script_host, world| {
        script_host.require_component(world, component, required)
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "C" fn observer_add(
    host: *mut c_void,
    observer: AckeeEntity,
    component: *const c_char,
    component_length: usize,
    function: *const c_char,
    function_length: usize,
    kind: u32,
    subject: *const c_char,
    subject_length: usize,
) -> u32 {
    // SAFETY: the module passes valid strings.
    let names = unsafe {
        (
            text(component, component_length),
            text(function, function_length),
            text(subject, subject_length),
        )
    };
    let (Some(component), Some(function), Some(subject)) = names else {
        return 0;
    };
    with_reactivity(host, 0, |script_host, world| {
        script_host
            .add_observer(
                world,
                from_abi_entity(observer),
                component,
                function,
                kind,
                subject,
            )
            .unwrap_or(0)
    })
}

pub(crate) unsafe extern "C" fn observer_remove(host: *mut c_void, id: u32) -> bool {
    with_host(host, false, |_, world| {
        ScriptHost::remove_observer(world, id)
    })
}

pub(crate) unsafe extern "C" fn event_trigger(
    host: *mut c_void,
    entity: AckeeEntity,
    event: *const c_char,
    event_length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(event) = (unsafe { text(event, event_length) }) else {
        return false;
    };
    with_host(host, false, |_, world| {
        ScriptHost::trigger_event(world, from_abi_entity(entity), event)
    })
}

/// A requirement a module's component declared in its extension table (ABI 1.49).
#[derive(Debug, Clone)]
pub(crate) struct Declared {
    /// The declaring module's index.
    module: usize,
    module_name: String,
    /// The declaring component's qualified name.
    component: String,
    /// The required component's name as declared.
    required: String,
    /// The (component, required) pair once met.
    made: Option<(ComponentId, ComponentId)>,
}
