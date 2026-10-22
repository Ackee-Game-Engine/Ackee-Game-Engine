//! Navigation: meshes baked from a scene's colliders for each agent type, in tiles, with
//! off-mesh links, area costs, a 3D grid for flyers, and the queries gameplay makes on them
//! ([ADR 0055](../../../docs/adr/0055-navigation-meshes.md)).
//!
//! The bake is the Recast pipeline written from its published description rather than ported
//! from its source:
//!
//! 1. [`heightfield`] — triangles rasterized into columns of solid spans; walkable by slope;
//!    low obstacles, ledges and low ceilings filtered.
//! 2. [`compact`] — the open space above each walkable span, linked to its neighbours, eroded by
//!    the agent's radius, painted by area volumes, and measured into a distance field.
//! 3. [`regions`] — watershed regions over the distance field, none covering a column twice.
//! 4. [`contours`] — each region's outline, simplified, holes bridged in.
//! 5. [`polymesh`] — convex polygons by ear clipping and merging.
//! 6. [`detail`] — a finer triangulation of each polygon that follows the floor's height.
//!
//! [`tile`] runs all six for one tile, [`mod@bake`] runs every tile of every agent type on the
//! worker pool, [`navmesh`] stitches the tiles and the links together, [`query`] finds paths on
//! it, [`fly`] is the flyers' grid, [`mod@format`] the baked file, and [`world`] the resource a
//! running scene queries.
//!
//! **Determinism.** Tiles bake in parallel and are collected in tile order; after rasterizing,
//! everything is integer voxel coordinates until polygons become world positions; the slope
//! limit's cosine comes from a fixed series; searches break ties by node number; random points
//! come from a seed the caller passes. The same input gives the same bytes and the same paths
//! on one thread or many.

pub mod bake;
pub mod compact;
pub mod config;
pub mod contours;
pub mod detail;
pub mod fly;
pub mod format;
pub mod gpu;
pub mod heightfield;
pub mod navmesh;
pub mod polymesh;
pub mod query;
pub mod regions;
pub mod tile;
pub mod world;

pub use bake::{AgentNav, NavData, bake};
pub use config::{
    AREA_NULL, AREA_WALKABLE, AgentType, AreaVolume, BakeSettings, LinkDesc, LinkKind, MAX_AREAS,
    NavInput, QueryFilter, input_hash,
};
pub use fly::FlyGrid;
pub use navmesh::{NavMesh, PolyRef};
pub use query::{NavQuery, POINT_END, POINT_LINK, POINT_START, Path, PathPoint, RaycastHit};
pub use world::NavWorld;

/// The baked file's format version. Bumped whenever a bake would produce different bytes.
pub const FORMAT_VERSION: u32 = 1;
