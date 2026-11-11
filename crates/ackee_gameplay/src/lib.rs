//! Gameplay frameworks (Phase 54): the pieces Unreal and Unity ship for a game's own rules,
//! and that both of the engine's games had written for themselves.
//!
//! - [`tags`]: hierarchical gameplay tags (`Status.Burning`), matched with their parents.
//! - [`attributes`]: typed attributes with modifiers applied in one fixed order.
//! - [`effects`]: effect assets that apply modifiers and tags, timed or not, stacking by rule,
//!   and that a client can predict and have rolled back.
//! - [`tables`]: typed data tables, with a lossless CSV round trip and validation by line.
//! - [`smart_objects`]: objects that advertise interactions in slots agents claim.
//!
//! Phase 87 completes them:
//! - [`abilities`]: abilities granted and activated, their costs and cooldowns as effects, their
//!   latent tasks and their cues, predicted and rolled back as effects are.
//! - [`cameras`]: gameplay camera rigs as data, shakes, modifiers and blends between targets.
//! - [`rules`]: a thin reference match: players, teams, scores, respawns and phases.
//!
//! Phase 81b adds [`cine`]: cinematic camera rigs (rails, cranes, look-at, handheld shakes)
//! and focus that follows a target.
//!
//! This crate is data and rules only: no world, no clock, no network. The engine holds the
//! components, steps them on the fixed tick, saves and replicates them; every language reads
//! what the engine computed, so the arithmetic happens in one place.

pub mod abilities;
pub mod attributes;
pub mod cameras;
pub mod cine;
pub mod effects;
pub mod rules;
pub mod smart_objects;
pub mod tables;
pub mod tags;
