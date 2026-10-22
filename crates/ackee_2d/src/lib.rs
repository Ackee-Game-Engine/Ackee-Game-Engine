//! 2D (Phase 58): what a 2D game needs beyond sprites, as data and geometry the engine draws
//! and simulates.
//!
//! - [`tileset`]: a sheet cut into tiles, each with a collision shape, tags and animation,
//!   and the autotiling rules that pick a tile from its neighbours ([`autotile`]).
//! - [`tilemap`]: layers of tiles in chunks, painted, filled and erased.
//! - [`chains`]: the outline of a layer's solid tiles as closed chains, with no gaps and no
//!   edge twice, for 2D physics.
//! - [`navgrid`]: a navigation grid from walkable tiles, and paths across it.
//! - [`atlas`]: sprites packed into atlases at cook time, with padding and extrusion.
//! - [`nine_slice`]: a sprite whose corners keep their size as it stretches.
//! - [`skeleton`]: 2D bones, slots and clips, read from DragonBones JSON.
//! - [`light`]: what a 2D light sees past tile and sprite occluders.
//! - [`physics`]: what a scene says about 2D bodies, colliders and joints.
//!
//! Everything here is deterministic: the same inputs give the same tiles, chains, paths and
//! atlases on every machine and in both languages.

pub mod atlas;
pub mod autotile;
pub mod chains;
pub mod light;
pub mod navgrid;
pub mod nine_slice;
pub mod physics;
pub mod skeleton;
pub mod tilemap;
pub mod tileset;
