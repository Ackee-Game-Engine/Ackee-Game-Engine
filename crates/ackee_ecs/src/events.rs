//! The world's event log (ADR 0158): what triggered systems look back on.
//!
//! An observer (Phase 66) runs at once for each trigger. A system runs once per stage, so it
//! needs to see everything that happened since its last run. The log keeps, in order, what some
//! system watches and nothing else, so an event nobody listens for costs one lookup:
//!
//! - events by name ([`World::log_events`]), raised with [`World::trigger_event`] or
//!   [`World::send_event`] (with data);
//! - the removals of a component ([`World::log_removals`]).
//!
//! Each record has a sequence number. A system keeps the number it last saw and reads the
//! records after it. A record stays until every stage has had a whole turn since it was made:
//! two frames ([`World::advance_event_frame`]) and two fixed steps
//! ([`World::advance_event_fixed_step`]), since a fast display runs several frames between two
//! fixed steps. While the game is paused no fixed step runs, so the log also has a limit,
//! [`MAX_EVENT_RECORDS`], past which the oldest go.

use std::collections::{BTreeSet, VecDeque};

use crate::component::ComponentId;
use crate::entity::Entity;
use crate::world::World;

/// The most records the log keeps.
pub const MAX_EVENT_RECORDS: usize = 1 << 16;

/// What a record is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventKind {
    /// An event by name.
    Event(String),
    /// The component left the entity (removed, or the entity despawned).
    Removed(ComponentId),
}

/// One record of the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRecord {
    pub seq: u64,
    pub kind: EventKind,
    /// The entity it happened to, which may be gone by the time it is read; none for an event
    /// of the whole world.
    pub entity: Option<Entity>,
    /// What the sender attached; empty for a removal.
    pub data: Vec<u8>,
    frame: u64,
    fixed_step: u64,
}

/// The log a world keeps.
#[derive(Debug, Default)]
pub(crate) struct EventLog {
    records: VecDeque<EventRecord>,
    next: u64,
    frame: u64,
    fixed_step: u64,
    watched_events: BTreeSet<String>,
    watched_removals: BTreeSet<ComponentId>,
}

impl EventLog {
    pub(crate) fn push(&mut self, kind: EventKind, entity: Option<Entity>, data: &[u8]) {
        let watched = match &kind {
            EventKind::Event(name) => self.watched_events.contains(name),
            EventKind::Removed(component) => self.watched_removals.contains(component),
        };
        if !watched {
            return;
        }
        if self.records.len() == MAX_EVENT_RECORDS {
            self.records.pop_front();
        }
        self.next += 1;
        self.records.push_back(EventRecord {
            seq: self.next,
            kind,
            entity,
            data: data.to_vec(),
            frame: self.frame,
            fixed_step: self.fixed_step,
        });
    }

    pub(crate) fn watches_removal(&self, component: ComponentId) -> bool {
        self.watched_removals.contains(&component)
    }

    pub(crate) fn watches_any_removal(&self) -> bool {
        !self.watched_removals.is_empty()
    }

    /// Lets go of the records every stage has had a turn at.
    fn trim(&mut self) {
        let (frame, step) = (self.frame, self.fixed_step);
        while self
            .records
            .front()
            .is_some_and(|r| r.frame + 1 < frame && r.fixed_step + 1 < step)
        {
            self.records.pop_front();
        }
    }
}

impl World {
    /// Raises the event `name` with `data`, on `entity` or (`None`) on the whole world:
    /// observers of it on the entity run at the next flush, as for [`World::trigger_event`], and
    /// the log keeps it with its data for triggered systems.
    pub fn send_event(&mut self, entity: Option<Entity>, name: &str, data: &[u8]) {
        if let Some(entity) = entity {
            self.trigger_observers(entity, name);
        }
        if self.event_log.watched_events.contains(name) {
            self.event_log
                .push(EventKind::Event(name.to_owned()), entity, data);
        }
    }

    /// Logs every event called `name` from now on (a system triggered by it).
    pub fn log_events(&mut self, name: &str) {
        if !self.event_log.watched_events.contains(name) {
            self.event_log.watched_events.insert(name.to_owned());
        }
    }

    /// Whether events called `name` are logged: for a sender whose data is work to gather.
    pub fn logs_events(&self, name: &str) -> bool {
        self.event_log.watched_events.contains(name)
    }

    /// Logs every removal of `component` from now on (a system triggered by its removal).
    pub fn log_removals(&mut self, component: ComponentId) {
        self.event_log.watched_removals.insert(component);
    }

    /// The sequence number of the latest record; a new reader starts here.
    pub fn event_cursor(&self) -> u64 {
        self.event_log.next
    }

    /// The records after `seq`, oldest first.
    pub fn events_since(&self, seq: u64) -> impl Iterator<Item = &EventRecord> {
        let start = self.event_log.records.partition_point(|r| r.seq <= seq);
        self.event_log.records.range(start..)
    }

    /// Starts a new frame of the log. The schedule calls it as each frame starts.
    pub fn advance_event_frame(&mut self) {
        self.event_log.frame += 1;
        self.event_log.trim();
    }

    /// Ends a fixed step of the log. The schedule calls it after each fixed update.
    pub fn advance_event_fixed_step(&mut self) {
        self.event_log.fixed_step += 1;
        self.event_log.trim();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component::Component;

    #[derive(Debug, Clone, Copy)]
    struct Health(#[allow(dead_code)] u32);
    impl Component for Health {}

    #[test]
    fn watched_events_are_read_after_a_cursor() {
        let mut world = World::new();
        let e = world.spawn_bundle((Health(1),));
        world.log_events("hit");
        world.log_events("heal");
        let start = world.event_cursor();
        world.send_event(Some(e), "hit", &[7]);
        world.trigger_event(e, "heal");
        world.send_event(None, "hit", &[]);
        world.send_event(Some(e), "unwatched", &[1]);
        let seen: Vec<_> = world
            .events_since(start)
            .map(|r| (r.kind.clone(), r.entity, r.data.clone()))
            .collect();
        assert_eq!(
            seen,
            [
                (EventKind::Event("hit".into()), Some(e), vec![7]),
                (EventKind::Event("heal".into()), Some(e), vec![]),
                (EventKind::Event("hit".into()), None, vec![]),
            ]
        );
        assert_eq!(world.events_since(world.event_cursor()).count(), 0);
    }

    #[test]
    fn a_record_outlasts_the_frames_between_two_fixed_steps() {
        let mut world = World::new();
        world.log_events("hit");
        world.send_event(None, "hit", &[]);
        // Six frames of a fast display with no fixed step: still there for the fixed update.
        for _ in 0..6 {
            world.advance_event_frame();
        }
        assert_eq!(world.events_since(0).count(), 1);
        world.advance_event_fixed_step();
        assert_eq!(
            world.events_since(0).count(),
            1,
            "a whole step to be read in"
        );
        world.advance_event_fixed_step();
        assert_eq!(world.events_since(0).count(), 0);

        // And several steps in one frame leave it for the frame's own stages.
        world.send_event(None, "hit", &[]);
        for _ in 0..6 {
            world.advance_event_fixed_step();
        }
        world.advance_event_frame();
        assert_eq!(world.events_since(0).count(), 1);
        world.advance_event_frame();
        assert_eq!(world.events_since(0).count(), 0);
    }

    #[test]
    fn a_paused_game_does_not_grow_the_log_for_ever() {
        let mut world = World::new();
        world.log_events("hit");
        for _ in 0..MAX_EVENT_RECORDS + 10 {
            world.send_event(None, "hit", &[]);
            world.advance_event_frame();
        }
        assert_eq!(world.events_since(0).count(), MAX_EVENT_RECORDS);
    }

    #[test]
    fn watched_removals_are_logged() {
        let mut world = World::new();
        let id = world.register_component::<Health>();
        world.log_removals(id);
        let a = world.spawn_bundle((Health(1),));
        let b = world.spawn_bundle((Health(2),));
        let start = world.event_cursor();
        world.remove::<Health>(a);
        world.despawn(b);
        let gone: Vec<Option<Entity>> = world.events_since(start).map(|r| r.entity).collect();
        assert_eq!(gone, [Some(a), Some(b)]);
    }
}
