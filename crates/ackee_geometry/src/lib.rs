//! Virtual geometry: turning a mesh of millions of triangles into a cluster DAG the GPU can
//! pick a cut of, and the `*.ackgeo` file that holds one.
//!
//! [`ackee_asset::meshlets`](../ackee_asset/meshlets/index.html) cuts a mesh into clusters and
//! stops. That is enough to cull a wall the camera cannot see, and nothing at all for a statue
//! of two million triangles ten metres away: every one of its clusters is in view, facing the
//! right way and in front of everything, so all two million triangles are drawn to fill a
//! hundred pixels.
//!
//! This crate builds the levels that are missing. Level 0 is the mesh's own clusters. Groups of
//! four to eight neighbouring clusters are simplified together to half their triangles and cut
//! into clusters again, which is level 1; that repeats until one cluster is left. Each cluster
//! records the **error** its own simplification introduced, as a distance in the mesh's own
//! units, and that error is the maximum of its children's and its own — so error only grows
//! towards the root, and "every cluster whose error is under a pixel, whose parent's is not" is
//! a well-defined cut of the DAG that the GPU can find without looking at the whole thing.
//!
//! Three properties make the cut usable, and each is a test:
//!
//! - **Level 0 is exact.** The clusters at the bottom hold the mesh's own triangles, each
//!   exactly once, so a cut taken entirely at level 0 draws the source mesh.
//! - **The error is monotonic.** A parent's error is never below a child's, so a cut chosen by
//!   comparing errors against a threshold is a connected front through the DAG.
//! - **Any consistent cut is watertight.** [`fn@simplify`] locks the vertices on a group's
//!   boundary, so a group's outer edge comes out of the simplifier exactly as it went in, and
//!   two clusters from different levels meeting along that edge share their vertices to the
//!   bit. There is no crack to see between them and no depth to fight over.
//!
//! Everything here is deterministic — no hashing of addresses, no threads, no accumulation
//! whose order could change — so a mesh cooked twice gives the same bytes, on any thread count.
//! That is what `ackee parity` rests on.
//!
//! Beside it are the level designer's meshes (Phase 78, ADR 0111), held to the same rule:
//! [`blockout`] builds parametric shapes and subtracts cuts from them, [`spline`] bends meshes
//! along curves and places instances on them, and [`exact`] holds the arithmetic that keeps
//! both the same on every machine.

#![forbid(unsafe_code)]

pub mod blockout;
pub mod dag;
pub mod displace;
pub mod exact;
pub mod format;
pub mod micromap;
pub mod simplify;
pub mod spline;

pub use dag::{Cluster, ClusterGroup, Page, Part, VirtualGeometry, build};
pub use format::{
    GEOMETRY_MAGIC, GEOMETRY_SUFFIX, GEOMETRY_VERSION, GeometryHeader, PAGE_WORDS, PROXY_ERROR,
    PROXY_SUFFIX, decode, decode_page, encode, encode_page, geometry_name, is_geometry, page_name,
    proxy_name,
};
pub use simplify::{Simplified, simplify};

/// A vertex as the geometry arena holds it: 14 floats, in the layout `Vertex` in
/// `ackee_render::renderer` declares and `ARENA_VERTEX_FLOATS` counts.
///
/// A cluster's vertices are written into a page in exactly this form, so a page loaded from
/// disk is a block of vertices a shader reads with no unpacking at all.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub tangent: [f32; 4],
    pub uv1: [f32; 2],
}

/// Floats a [`Vertex`] is written as. Must match `ARENA_VERTEX_FLOATS` in
/// `ackee_render::geometry`.
pub const VERTEX_FLOATS: usize = 14;

impl Vertex {
    /// The vertex as the floats a page holds.
    pub fn to_floats(self) -> [f32; VERTEX_FLOATS] {
        [
            self.position[0],
            self.position[1],
            self.position[2],
            self.normal[0],
            self.normal[1],
            self.normal[2],
            self.uv[0],
            self.uv[1],
            self.tangent[0],
            self.tangent[1],
            self.tangent[2],
            self.tangent[3],
            self.uv1[0],
            self.uv1[1],
        ]
    }

    /// A vertex read back from a page's floats.
    pub fn from_floats(f: &[f32]) -> Self {
        Self {
            position: [f[0], f[1], f[2]],
            normal: [f[3], f[4], f[5]],
            uv: [f[6], f[7]],
            tangent: [f[8], f[9], f[10], f[11]],
            uv1: [f[12], f[13]],
        }
    }

    /// The vertex `t` of the way from `self` to `other`. Directions are renormalized, so an
    /// interpolated normal stays a normal.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        use glam::{Vec2, Vec3, Vec4};
        let position = Vec3::from(self.position).lerp(Vec3::from(other.position), t);
        let normal = Vec3::from(self.normal)
            .lerp(Vec3::from(other.normal), t)
            .normalize_or(Vec3::from(self.normal));
        let tangent = Vec4::from(self.tangent).lerp(Vec4::from(other.tangent), t);
        // The tangent's w is a handedness of ±1 and has no meaningful middle; the endpoint
        // nearer the result keeps its sign.
        let handedness = if t < 0.5 {
            self.tangent[3]
        } else {
            other.tangent[3]
        };
        let fallback = Vec3::new(self.tangent[0], self.tangent[1], self.tangent[2]);
        let direction = tangent
            .truncate()
            .normalize_or(fallback.normalize_or(Vec3::X));
        Self {
            position: position.to_array(),
            normal: normal.to_array(),
            uv: Vec2::from(self.uv).lerp(Vec2::from(other.uv), t).to_array(),
            tangent: [direction.x, direction.y, direction.z, handedness],
            uv1: Vec2::from(self.uv1)
                .lerp(Vec2::from(other.uv1), t)
                .to_array(),
        }
    }
}

/// A mesh the builder is given: a triangle list over one vertex array.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    /// Three indices per triangle.
    pub indices: Vec<u32>,
}

impl Mesh {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// The mesh's triangles, dropping any whose indices are out of range: a cooked mesh should
    /// have none, and a builder that trusted them would panic on an asset instead of skipping
    /// it.
    pub fn triangles(&self) -> impl Iterator<Item = [u32; 3]> + '_ {
        let count = self.vertices.len() as u32;
        self.indices
            .as_chunks::<3>()
            .0
            .iter()
            .copied()
            .filter(move |t| t.iter().all(|&i| i < count))
    }
}
