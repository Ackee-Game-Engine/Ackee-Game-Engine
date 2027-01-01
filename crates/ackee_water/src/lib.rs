//! Water (Phase 52).
//!
//! - [`waves`]: the authoritative surface, Gerstner waves from a JONSWAP spectrum in closed
//!   form, the same on every machine.
//! - [`body`]: oceans, lakes, rivers and custom bodies: where they are, their level, flow and
//!   the bed they carve.
//! - [`buoyancy`]: what the water does to a floating body.
//! - [`pool`] and [`basin`]: water that fills ground, rises, drains and keeps to the shore the
//!   ground gives it.
//! - [`spectrum`]: the FFT ocean's short waves the renderer draws over the Gerstner surface on
//!   the Full tier (visual only).
//!
//! Gameplay water is computed on the CPU from position, time and seed alone, as rain's lattice
//! is: hashable, replayable and identical everywhere. Every detail the GPU adds is visual only.

pub mod basin;
pub mod body;
pub mod buoyancy;
pub mod field;
pub mod mesh;
pub mod pool;
pub mod presets;
pub mod spectrum;
pub mod waves;

pub use basin::{BedGrid, DryMask, Shared};
pub use body::{FlowCell, FlowMap, Inflow, Sample, Shape, WaterBody};
pub use buoyancy::{Buoyancy, Forces, WaterAt};
pub use field::{PlacedBody, WaterField, WaterPoint};
pub use waves::{Wave, WaveSettings, Waves};
