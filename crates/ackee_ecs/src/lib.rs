//! Archetype ECS with runtime-registered component types.
//!
//! Every component type, whether a Rust type or a type defined by a C++
//! gameplay module, is described by a [`ComponentDescriptor`] (name, memory
//! layout, drop function). Storage is type-erased, so both kinds of component
//! live in the same archetype tables and can be queried together.
//!
//! ```
//! use ackee_ecs::{Component, World};
//!
//! struct Position(f32);
//! impl Component for Position {}
//! struct Velocity(f32);
//! impl Component for Velocity {}
//!
//! let mut world = World::new();
//! let e = world.spawn_bundle((Position(0.0), Velocity(2.0)));
//! for (pos, vel) in world.query::<(&mut Position, &Velocity)>() {
//!     pos.0 += vel.0;
//! }
//! assert_eq!(world.get::<Position>(e).unwrap().0, 2.0);
//! ```
//!
//! Queries can be narrowed with filters ([`With`], [`Without`], [`Added`],
//! [`Changed`]), structural changes can be deferred with a [`CommandQueue`], and
//! resources that must stay on one thread go in [`World::insert_non_send`].
#![expect(unsafe_code, reason = "type-erased component columns")]

mod archetype;
mod blob_vec;
mod bundle;
mod change;
mod commands;
mod component;
mod dynamic;
mod entity;
mod error;
mod events;
mod external;
mod query;
mod reactive;
mod rules;
mod system;
mod world;

pub use archetype::{Archetype, ArchetypeId};
pub use blob_vec::DropFn;
pub use bundle::Bundle;
pub use change::{ComponentTicks, Ticks};
pub use commands::CommandQueue;
pub use component::{Component, ComponentDescriptor, ComponentId, Components};
pub use dynamic::{
    DynamicChunk, DynamicCursor, DynamicIter, DynamicQuery, DynamicQueryError, DynamicRun,
    DynamicTerm, TermAccess,
};
pub use entity::Entity;
pub use error::EcsError;
pub use events::{EventKind, EventRecord, MAX_EVENT_RECORDS};
pub use external::{ExternalBody, ExternalSystem, ExternalSystems};
pub use query::{
    Access, Added, Changed, QueryChunk, QueryData, QueryFilter, QueryIter, ReadOnlyQueryData, With,
    Without,
};
pub use reactive::{MAX_OBSERVER_ROUNDS, ObserverFn, ObserverId, RequireFn, Trigger};
pub use rules::{Rule, RuleError, RuleState, Rules, rule, rule_state, set_rule_enabled};
pub use system::{SystemAccess, SystemWorld, WorldView};
pub use world::{DynamicResourceId, MigrateFn, ResourceGuard, World};
