//! Water (Phase 52).
//!
//! - [`waves`]: the authoritative surface, Gerstner waves from a JONSWAP spectrum in closed
//!   form, the same on every machine.
//! - [`body`]: oceans, lakes, rivers and custom bodies: where they are, their level, flow and
//!   the bed they carve.
//! - [`buoyancy`]: what the water does to a floating body.
//!
//! Gameplay water is computed on the CPU from position, time and seed alone, as rain's lattice
//! is: hashable, replayable and identical everywhere. Every detail the GPU adds is visual only.

pub mod body;
pub mod buoyancy;
pub mod field;
pub mod mesh;
pub mod presets;
pub mod waves;

pub use body::{Sample, Shape, WaterBody};
pub use buoyancy::{Buoyancy, Forces, WaterAt};
pub use field::{PlacedBody, WaterField, WaterPoint};
pub use waves::{Wave, WaveSettings, Waves};
