//! Deferred world changes.
//!
//! A query borrows the world, so it can't spawn, despawn or insert while it runs.
//! Record the change in a [`CommandQueue`] instead and apply it afterwards:
//!
//! ```
//! use ackee_ecs::{CommandQueue, Component, World};
//!
//! struct Health(i32);
//! impl Component for Health {}
//!
//! let mut world = World::new();
//! let e = world.spawn_bundle(Health(0));
//! let mut commands = CommandQueue::default();
//! for (entity, health) in world.query::<(ackee_ecs::Entity, &Health)>() {
//!     if health.0 <= 0 {
//!         commands.despawn(entity);
//!     }
//! }
//! commands.apply(&mut world);
//! assert!(!world.is_alive(e));
//! ```
//!
//! The world also owns a queue ([`World::commands`]) that schedules apply at the end
//! of every stage, for changes one system wants to defer past the others.

use std::fmt;

use crate::bundle::Bundle;
use crate::component::Component;
use crate::entity::Entity;
use crate::world::World;

/// `Sync` as well as `Send` so a `CommandQueue` can live inside the world, which parallel
/// systems share.
type Command = Box<dyn FnOnce(&mut World) + Send + Sync>;

/// An ordered list of world changes, applied in the order they were recorded.
#[derive(Default)]
pub struct CommandQueue {
    commands: Vec<Command>,
}

impl fmt::Debug for CommandQueue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandQueue")
            .field("len", &self.commands.len())
            .finish()
    }
}

impl CommandQueue {
    /// Records an arbitrary change.
    pub fn push(&mut self, command: impl FnOnce(&mut World) + Send + Sync + 'static) {
        self.commands.push(Box::new(command));
    }

    /// Records spawning an entity with `bundle`.
    pub fn spawn_bundle<B: Bundle + Send + Sync + 'static>(&mut self, bundle: B) {
        self.push(move |world| {
            world.spawn_bundle(bundle);
        });
    }

    /// Records despawning `entity` (ignored if it is already gone).
    pub fn despawn(&mut self, entity: Entity) {
        self.push(move |world| {
            world.despawn(entity);
        });
    }

    /// Records inserting `value` on `entity` (ignored if the entity is gone).
    pub fn insert<T: Component>(&mut self, entity: Entity, value: T) {
        self.push(move |world| {
            let _ = world.insert(entity, value);
        });
    }

    /// Records removing component `T` from `entity`.
    pub fn remove<T: Component>(&mut self, entity: Entity) {
        self.push(move |world| {
            world.remove::<T>(entity);
        });
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Moves all commands out of `other` to the end of this queue.
    pub fn append(&mut self, other: &mut CommandQueue) {
        self.commands.append(&mut other.commands);
    }

    /// Applies every command in order, leaving the queue empty.
    pub fn apply(&mut self, world: &mut World) {
        for command in std::mem::take(&mut self.commands) {
            command(world);
        }
    }
}
