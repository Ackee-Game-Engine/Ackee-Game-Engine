//! Change detection: when component values were added and last changed.
//!
//! The world keeps a change tick that increases between systems. Adding a component
//! stamps it with the current tick, and every mutable access (`&mut T` in a query,
//! [`World::get_mut`](crate::World::get_mut), inserting over an existing value) stamps
//! its `changed` tick. The [`Added`](crate::Added) and [`Changed`](crate::Changed)
//! filters then match values stamped after the world's
//! [`last_change_tick`](crate::World::last_change_tick), which a schedule sets to the
//! tick at which the running system last ran.
//!
//! Marking is eager: taking `&mut T` counts as a change even if nothing is written.
//! Ticks are `u64`, so they never wrap.

/// When a component value was added and last changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComponentTicks {
    pub added: u64,
    pub changed: u64,
}

impl ComponentTicks {
    pub(crate) fn new(tick: u64) -> Self {
        Self {
            added: tick,
            changed: tick,
        }
    }

    /// Whether the value was added after `last_run`.
    pub fn is_added(&self, last_run: u64) -> bool {
        self.added > last_run
    }

    /// Whether the value was added or changed after `last_run`.
    pub fn is_changed(&self, last_run: u64) -> bool {
        self.changed > last_run
    }
}

/// The ticks a query runs with: changes after `last_run` are reported, and mutable
/// access is stamped with `this_run`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticks {
    pub last_run: u64,
    pub this_run: u64,
}
