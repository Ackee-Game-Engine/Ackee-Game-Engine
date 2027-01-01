//! Things built from parts (ABI 1.67, ADR 0168).
//!
//! [`Built::new`] takes what an assembly says is on, and the parts' own files, to one table of named
//! numbers and curves. Nothing in it is about cars: a game's own names are numbers as good as any.
//! The names this crate reads are an engine's ([`engine`]) and a vehicle's ([`setup`]). [`wear`]
//! uses parts up, [`problems`] holds an assembly against a game's limits, and [`livery`] paints one.
//!
//! Nothing in here knows an entity, a clock or a random number, so the same parts give the same bits.

mod build;
pub mod engine;
mod limits;
pub mod livery;
mod sample;
pub mod setup;
mod wear;

pub use build::{Built, Parts, Place, Spot, Tuned, hash};
pub use engine::{Engine, Running};
pub use limits::problems;
pub use sample::{Input, sample};
pub use wear::{Use, wear};
