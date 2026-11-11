//! Effect graphs (Phase 76, milestone "Emitter Graph").
//!
//! An effect (`*.fx.ron`) is one or more emitters, each a **spawn**, an **update** and a
//! **render** stack of modules ([`effect`]). The built-in modules are the fixed fields Phase 41
//! gave a `ParticlesDesc`, one module a field, so every existing emitter converts to a stack and
//! lowers back to the same description bit for bit -- which is why a converted effect simulates
//! and renders exactly as it did.
//!
//! - [`effect`]: the file, the modules, conversion and lowering (76a).
//! - [`cpu`]: custom modules written as graph functions, run for each particle through the graph
//!   VM on the fixed step: deterministic at any thread count and in either language, so they can
//!   affect gameplay (76b).
//! - [`gpu`]: custom modules written as material function graphs, compiled by `ackee_material`
//!   into a compute kernel that naga validates, visual only, held to the material CPU evaluator
//!   under Phase 57's `--verify` (76b).
//! - [`grid`]: smoke and simple fluids on 2D and 3D grids, and neighbour queries, on the GPU
//!   against a CPU reference; the Downlevel tier keeps CPU particles at a reduced count (76c).
//! - [`channels`]: data channels, one pooled emitter serving many small gameplay events with a
//!   budget and distance culling per channel (76d).
//! - [`debug`]: what the effects debugger shows: counts and cost per emitter and budget
//!   warnings (76f).
//!
//! See ADR 0121 and the book's Effects chapter.

#![forbid(unsafe_code)]

pub mod channels;
pub mod cpu;
pub mod debug;
pub mod effect;
pub mod gpu;
pub mod grid;

pub use effect::{
    BUILT_IN_MODULES, CpuModuleDesc, EFFECT_EXTENSION, EffectBudget, EffectDesc, EmitterDesc,
    GpuModuleDesc, GridDesc, LifeCurve, LoweredEmitter, Module, ParticleLightDesc, Problem, Stage,
    Tier, effect_from_particles, from_particles, lower, lower_effect,
};
