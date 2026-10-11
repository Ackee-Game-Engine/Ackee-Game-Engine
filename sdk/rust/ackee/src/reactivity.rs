//! Required components and observers (ABI 1.47, Phase 66).
//!
//! A component can bring the components it needs: once [`Context::require_component`] says a
//! `Door` requires a `Hinge`, every entity a `Door` is added to without a `Hinge` gets one
//! too, at once, before anything else sees the entity. And a component's
//! function can observe what happens to entities: [`Context::observe`] calls it with the entity
//! each time a component is added to one, changes on one or is removed from one, or an event
//! is triggered on one ([`Context::trigger_event`]).
//!
//! Components are named as gameplay names them elsewhere: a module's component
//! (`module.Type`, or a short name only one module uses), or an engine component by its name
//! (`Transform`, `PointLight`). An observer's function takes one [`Entity`], the one the
//! trigger happened to. The engine calls it at the start of its next update or fixed update
//! after the trigger, in the order the triggers happened and, for one trigger, in the order the
//! observers were added. Additions, changes and events are seen at the end of the stage they
//! happen in, and removals at once, but every call waits for that next update: by the time a
//! removal's observer runs, the component, or the whole entity if it was despawned, is gone,
//! so the observer cannot read it. A changed observer is not called for its own writes.
//!
//! On an engine older than 1.47 nothing can be required or observed.

use ackee_script_api::*;

use crate::{Context, Entity};

/// What an observer watches ([`Context::observe`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Observe<'a> {
    /// The component is added to an entity that did not have it.
    Added(&'a str),
    /// The component changes (or is replaced) on an entity that already had it.
    Changed(&'a str),
    /// The component is about to be removed, or its entity despawned.
    Removed(&'a str),
    /// The event is triggered on an entity ([`Context::trigger_event`]).
    Event(&'a str),
}

impl<'a> Observe<'a> {
    /// The ABI's `ACKEE_OBSERVE_*` kind, and the component or event.
    fn raw(self) -> (u32, &'a str) {
        match self {
            Self::Added(component) => (ACKEE_OBSERVE_ADDED, component),
            Self::Changed(component) => (ACKEE_OBSERVE_CHANGED, component),
            Self::Removed(component) => (ACKEE_OBSERVE_REMOVED, component),
            Self::Event(event) => (ACKEE_OBSERVE_EVENT, event),
        }
    }
}

impl Context<'_> {
    /// Whether the engine has required components and observers (ABI 1.47).
    pub fn has_reactivity(&self) -> bool {
        self.api().abi_minor >= ACKEE_REACTIVITY_MINOR
    }

    /// From now on, whenever `component` is added to an entity that lacks `required`, a
    /// `required` with its defaults is added too, at once. False for a name the engine does
    /// not know, an engine component it cannot add with its defaults, and a component
    /// requiring itself.
    pub fn require_component(&mut self, component: &str, required: &str) -> bool {
        // SAFETY: both names are valid for their lengths.
        self.has_reactivity()
            && unsafe {
                (self.api().component_require)(
                    self.raw.host,
                    component.as_ptr().cast(),
                    component.len(),
                    required.as_ptr().cast(),
                    required.len(),
                )
            }
    }

    /// Calls the function `function` of the component `component` on `observer` with the
    /// entity `trigger` happens to, each time it happens. The function must take one
    /// [`Entity`]. The observer's id, for [`Context::stop_observing`]; `None` when refused: a
    /// dead `observer` or one without the component, a function that does not take one entity,
    /// or an unknown component or empty event to watch. The observer also ends when its entity
    /// is despawned.
    pub fn observe(
        &mut self,
        observer: Entity,
        component: &str,
        function: &str,
        trigger: Observe<'_>,
    ) -> Option<u32> {
        if !self.has_reactivity() {
            return None;
        }
        let (kind, subject) = trigger.raw();
        // SAFETY: the names are valid for their lengths.
        let id = unsafe {
            (self.api().observer_add)(
                self.raw.host,
                observer.0,
                component.as_ptr().cast(),
                component.len(),
                function.as_ptr().cast(),
                function.len(),
                kind,
                subject.as_ptr().cast(),
                subject.len(),
            )
        };
        (id != 0).then_some(id)
    }

    /// Ends an observer; calls it has already queued are dropped. False for an id that is not
    /// an observer.
    pub fn stop_observing(&mut self, id: u32) -> bool {
        // SAFETY: plain values.
        self.has_reactivity() && unsafe { (self.api().observer_remove)(self.raw.host, id) }
    }

    /// Triggers the event `event` on `entity`, for the observers of
    /// [`Observe::Event`]`(event)` at the end of the stage. False for a dead entity or an empty
    /// name.
    pub fn trigger_event(&mut self, entity: Entity, event: &str) -> bool {
        // SAFETY: `event` is valid for its length.
        self.has_reactivity()
            && unsafe {
                (self.api().event_trigger)(
                    self.raw.host,
                    entity.0,
                    event.as_ptr().cast(),
                    event.len(),
                )
            }
    }
}
