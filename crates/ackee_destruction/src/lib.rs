//! Destruction and soft bodies (Phase 62).
//!
//! - [`fracture()`] breaks a closed mesh at cook time into a [`GeometryCollection`]: pieces, the
//!   faces the breaks made (drawn with an interior material), the connections between pieces
//!   that touch, and the strain each holds. Voronoi, clustered and slice patterns, seeded and
//!   deterministic.
//! - [`strain`] breaks it at run time: damage strains the connections near where it lands,
//!   and the pieces still joined form islands, one rigid body each.
//! - [`dents`] pushes a mesh in where it was hit.
//! - [`soft`] simulates soft props as tetrahedra with XPBD.
//!
//! The crate knows nothing of the engine: the engine gives it meshes, damage and collisions,
//! and makes bodies, meshes and messages of what it answers.

// Particles, corners and axes are walked by index alongside other arrays of the same length.
#![allow(clippy::needless_range_loop)]

pub mod clip;
pub mod dents;
pub mod fracture;
pub mod math;
pub mod soft;
pub mod strain;
pub mod triangulate;

pub use dents::{Dent, add_dent, dent_mesh};
pub use fracture::{
    Connection, FractureSettings, GeometryCollection, MeshInput, Pattern, Piece, cuboid, fracture,
};
pub use soft::{Collide, Ground, SoftBody, SoftSettings, TetMesh, tetrahedralize};
pub use strain::FractureState;
