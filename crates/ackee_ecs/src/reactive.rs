//! Reactivity (Phase 66): components that bring the components they need, and observers that
//! run when components come and go, change, or when an event is triggered on an entity.
//!
//! **Required components.** [`World::require`] says that whenever component `A` is added to an
//! entity that lacks `B`, a `B` is inserted too, made by the given constructor (usually its
//! default). Requirements are met at the moment `A` arrives, before anything else can see the
//! entity, in the order they were declared; a requirement's own requirements follow at once, and
//! one already met is left alone, so each is inserted once whatever the shape of the graph.
//!
//! **Observers.** [`World::observe`] registers a function for a [`Trigger`]:
//!
//! - **Added** and **Changed** observers, and **Event** observers, run at the command flush
//!   ([`World::apply_commands`], which a schedule calls at the end of every stage), in the
//!   order their triggers happened, and each trigger's observers in the order they were
//!   registered. That is the schedule's serial order (ADR 0034): an observer chain gives the same
//!   world at one thread or many. A Changed observer sees each entity whose component changed
//!   since it last looked, in entity order, after the queued triggers, but never its own
//!   writes: one that writes the component it watches does not trigger itself.
//! - **Removed** observers run at once, before the component goes, so they can still read it: on
//!   [`World::remove`], and for every component of an entity that is despawned. A despawn that
//!   frees what the engine holds (Phase 30a's cleanup) asks [`World::notify_despawn`] first, so
//!   the observers run while everything is still there, and the despawn itself does not run
//!   them again. The despawn has to follow before the next flush: one that never comes is
//!   forgotten there, and a later removal from the entity runs its observers as usual.
//!
//! Whatever observers do (insert, remove, spawn, trigger) is itself observed; a flush runs until
//! nothing is pending, at most [`MAX_OBSERVER_ROUNDS`] rounds, and leaves the rest for the next.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use crate::component::{Component, ComponentId};
use crate::entity::Entity;
use crate::world::World;

/// How many times one flush lets observers react to each other before it leaves what is
/// pending for the next flush.
pub const MAX_OBSERVER_ROUNDS: usize = 64;

/// What an observer is waiting for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Trigger {
    /// The component was added to an entity that did not have it.
    Added(ComponentId),
    /// The component's value changed (or was replaced) on an entity that already had it.
    Changed(ComponentId),
    /// The component is about to be removed, or its entity despawned.
    Removed(ComponentId),
    /// [`World::trigger_event`] fired this event on an entity.
    Event(String),
}

/// An observer's function: the world, and the entity the trigger happened to.
pub type ObserverFn = Arc<dyn Fn(&mut World, Entity) + Send + Sync>;

/// Makes and inserts a required component on an entity.
pub type RequireFn = Arc<dyn Fn(&mut World, Entity) + Send + Sync>;

/// Identifies an observer, to remove it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObserverId(u64);

#[derive(Clone)]
struct Observer {
    trigger: Trigger,
    run: ObserverFn,
    /// For a Changed observer, the tick it last looked from.
    seen: u64,
}

#[derive(Clone)]
struct Requirement {
    component: ComponentId,
    insert: RequireFn,
}

/// What a world keeps for reactivity.
#[derive(Default)]
pub(crate) struct Reactivity {
    requires: BTreeMap<ComponentId, Vec<Requirement>>,
    observers: BTreeMap<ObserverId, Observer>,
    next: u64,
    /// Triggers that happened since the last flush, in order.
    pending: Vec<(Trigger, Entity)>,
    /// Entities whose Removed observers have already run for a despawn under way. Only asked
    /// whether it holds an entity, never walked, so its order cannot reach a result.
    notified: HashSet<Entity>,
}

impl std::fmt::Debug for Reactivity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reactivity")
            .field("requires", &self.requires.len())
            .field("observers", &self.observers.len())
            .field("pending", &self.pending.len())
            .finish()
    }
}

impl Reactivity {
    fn watches(&self, trigger: &Trigger) -> bool {
        self.observers.values().any(|o| &o.trigger == trigger)
    }

    fn observers_of(&self, trigger: &Trigger) -> Vec<ObserverFn> {
        self.observers
            .values()
            .filter(|o| &o.trigger == trigger)
            .map(|o| o.run.clone())
            .collect()
    }
}

impl World {
    /// Whenever `component` is added to an entity without `required`, `insert` puts one there.
    /// Requirements are met in the order they were declared.
    pub fn require(&mut self, component: ComponentId, required: ComponentId, insert: RequireFn) {
        let list = self.reactivity.requires.entry(component).or_default();
        list.retain(|r| r.component != required);
        list.push(Requirement {
            component: required,
            insert,
        });
    }

    /// Ends the requirement that `component` brings `required`. False if there was none.
    pub fn unrequire(&mut self, component: ComponentId, required: ComponentId) -> bool {
        let Some(list) = self.reactivity.requires.get_mut(&component) else {
            return false;
        };
        let before = list.len();
        list.retain(|r| r.component != required);
        let removed = list.len() != before;
        if list.is_empty() {
            self.reactivity.requires.remove(&component);
        }
        removed
    }

    /// [`World::require`] for two Rust types, the required one made by its `Default`.
    pub fn require_default<A: Component, B: Component + Default>(&mut self) {
        let a = self.register_component::<A>();
        let b = self.register_component::<B>();
        self.require(
            a,
            b,
            Arc::new(|world: &mut World, entity: Entity| {
                let _ = world.insert(entity, B::default());
            }),
        );
    }

    /// The components `component` requires, in the order they are met.
    pub fn requirements(&self, component: ComponentId) -> Vec<ComponentId> {
        self.reactivity
            .requires
            .get(&component)
            .map(|list| list.iter().map(|r| r.component).collect())
            .unwrap_or_default()
    }

    /// Registers an observer.
    pub fn observe(&mut self, trigger: Trigger, run: ObserverFn) -> ObserverId {
        let id = ObserverId(self.reactivity.next);
        self.reactivity.next += 1;
        let seen = self.change_tick();
        self.reactivity
            .observers
            .insert(id, Observer { trigger, run, seen });
        id
    }

    /// Removes an observer. False if there was none.
    pub fn unobserve(&mut self, id: ObserverId) -> bool {
        self.reactivity.observers.remove(&id).is_some()
    }

    /// How many observers are registered.
    pub fn observer_count(&self) -> usize {
        self.reactivity.observers.len()
    }

    /// Fires a named event on an entity, for the observers of [`Trigger::Event`] at the next
    /// flush.
    pub fn trigger_event(&mut self, entity: Entity, event: &str) {
        self.send_event(Some(entity), event, &[]);
    }

    /// [`World::trigger_event`] without the log: for [`World::send_event`], which logs its data.
    pub(crate) fn trigger_observers(&mut self, entity: Entity, event: &str) {
        let trigger = Trigger::Event(event.to_owned());
        if self.reactivity.watches(&trigger) {
            self.reactivity.pending.push((trigger, entity));
        }
    }

    /// Runs the Removed observers of every component `entity` has, now, before anything of it
    /// is freed; its despawn will not run them again, if it comes before the next flush.
    pub fn notify_despawn(&mut self, entity: Entity) {
        if !self.is_alive(entity) || self.reactivity.notified.contains(&entity) {
            return;
        }
        self.run_removed_all(entity);
        self.reactivity.notified.insert(entity);
    }

    /// Runs what was triggered since the last flush, and what that triggers, until nothing is
    /// pending or [`MAX_OBSERVER_ROUNDS`] rounds have run. [`World::apply_commands`] calls it.
    ///
    /// A round runs the queued triggers' observers, then each Changed observer in the order it
    /// was registered on what changed since it last looked. A Changed observer's own writes,
    /// and the commands it queued, are applied and stamped before it looks again, so it never
    /// sees them: one that writes its own component does not trigger itself. It does see what
    /// other observers wrote, in the same round if they ran before it, else in the next.
    pub fn flush_observers(&mut self) {
        // A despawn announced with `notify_despawn` comes before the flush that follows it;
        // one that never came leaves the entity's Removed observers to run again later.
        self.reactivity.notified.clear();
        for _ in 0..MAX_OBSERVER_ROUNDS {
            let pending = std::mem::take(&mut self.reactivity.pending);
            let mut ran = !pending.is_empty();
            for (trigger, entity) in pending {
                for run in self.reactivity.observers_of(&trigger) {
                    if self.is_alive(entity) {
                        run(self, entity);
                    }
                }
            }
            // What the observers did is applied before anything looks.
            self.apply_queued();
            ran |= self.run_changed_observers();
            if !ran {
                return;
            }
        }
    }

    /// Applies the world's command queue, including what it queues in turn, without a flush.
    fn apply_queued(&mut self) {
        while !self.commands().is_empty() {
            let mut queue = std::mem::take(self.commands());
            queue.apply(self);
        }
    }

    /// Runs each Changed observer, in the order they were registered, on the entities whose
    /// component changed since it last looked, then marks what it did itself as seen. Whether
    /// any ran.
    fn run_changed_observers(&mut self) -> bool {
        let ids: Vec<ObserverId> = self
            .reactivity
            .observers
            .iter()
            .filter(|(_, o)| matches!(o.trigger, Trigger::Changed(_)))
            .map(|(&id, _)| id)
            .collect();
        let mut ran = false;
        for id in ids {
            let Some(observer) = self.reactivity.observers.get(&id) else {
                continue;
            };
            let Trigger::Changed(component) = observer.trigger else {
                continue;
            };
            let run = observer.run.clone();
            for entity in self.changed_since(component, observer.seen) {
                if self.is_alive(entity) {
                    run(self, entity);
                    ran = true;
                }
            }
            self.apply_queued();
            // Everything stamped so far, its own writes among them, is seen; whatever comes
            // after is stamped later.
            let now = self.increment_change_tick();
            if let Some(observer) = self.reactivity.observers.get_mut(&id) {
                observer.seen = now;
            }
        }
        ran
    }

    /// Called once `component` has been added to `entity` (not replaced).
    pub(crate) fn on_added(&mut self, entity: Entity, component: ComponentId) {
        if let Some(list) = self.reactivity.requires.get(&component).cloned() {
            for requirement in list {
                if !self.has_by_id(entity, requirement.component) {
                    (requirement.insert)(self, entity);
                }
            }
        }
        let trigger = Trigger::Added(component);
        if self.reactivity.watches(&trigger) {
            self.reactivity.pending.push((trigger, entity));
        }
    }

    /// Called just before `component` leaves `entity`.
    pub(crate) fn on_removing(&mut self, entity: Entity, component: ComponentId) {
        if self.reactivity.notified.contains(&entity) {
            return;
        }
        if self.event_log.watches_removal(component) && self.has_by_id(entity, component) {
            self.event_log.push(
                crate::events::EventKind::Removed(component),
                Some(entity),
                &[],
            );
        }
        for run in self.reactivity.observers_of(&Trigger::Removed(component)) {
            if self.has_by_id(entity, component) {
                run(self, entity);
            }
        }
    }

    /// Called just before `entity` is despawned.
    pub(crate) fn on_despawning(&mut self, entity: Entity) {
        if !self.reactivity.notified.remove(&entity) {
            self.run_removed_all(entity);
        }
        self.reactivity.pending.retain(|(_, e)| *e != entity);
    }

    fn run_removed_all(&mut self, entity: Entity) {
        if self.reactivity.observers.is_empty() && !self.event_log.watches_any_removal() {
            return;
        }
        for component in self.components_of(entity) {
            self.on_removing(entity, component);
        }
    }

    /// Whether anything reacts to structural changes at all, so the hot paths can skip the
    /// bookkeeping.
    pub(crate) fn reactive(&self) -> bool {
        !self.reactivity.requires.is_empty()
            || !self.reactivity.observers.is_empty()
            || self.event_log.watches_any_removal()
    }
}
