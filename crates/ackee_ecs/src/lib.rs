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

mod archetype;
mod blob_vec;
mod bundle;
mod component;
mod entity;
mod error;
mod query;
mod world;

pub use archetype::{Archetype, ArchetypeId};
pub use blob_vec::DropFn;
pub use bundle::Bundle;
pub use component::{Component, ComponentDescriptor, ComponentId, Components};
pub use entity::Entity;
pub use error::EcsError;
pub use query::{Access, QueryData, QueryIter, ReadOnlyQueryData};
pub use world::World;
