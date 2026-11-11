//! Convex decomposition for collision (Phase 75f): a concave mesh as a few convex hulls, which
//! is what a physics engine collides cheaply and what a dynamic body can be made of.
//!
//! The decomposition is V-HACD's, from the `parry3d` the physics already runs on: the mesh is
//! voxelised, the voxels split by planes until each part is close enough to its hull, and each
//! part's hull taken (of its voxels, so a hull stands up to a voxel proud of the surface: a
//! box's is about 7% larger at the default resolution). It is deterministic: the same triangles and settings give the same hulls,
//! point for point (the algorithm has no randomness, and runs on one thread here).

use ackee_core::math::Vec3;
use rapier3d::parry::transformation::vhacd::{VHACD, VHACDParameters};

/// How a mesh is cut into hulls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecompositionSettings {
    /// The most hulls the mesh becomes.
    pub max_hulls: u32,
    /// Voxels along the mesh's longest side: more follows the mesh more closely, and costs
    /// more to cook.
    pub resolution: u32,
    /// How far a part may stray from its hull before it is cut again, as a fraction of the
    /// mesh's size. 0.05 by default: lower cuts even a box into slabs, because a voxelised
    /// box's corners are not quite its hull's.
    pub concavity: f32,
}

impl Default for DecompositionSettings {
    fn default() -> Self {
        Self {
            max_hulls: 16,
            resolution: 64,
            concavity: 0.05,
        }
    }
}

/// The convex pieces of the mesh `vertices` and `indices` make, each as its hull's corners
/// and triangles, in V-HACD's order. Empty for a mesh with no volume.
pub fn convex_decomposition(
    vertices: &[Vec3],
    indices: &[[u32; 3]],
    settings: &DecompositionSettings,
) -> Vec<(Vec<Vec3>, Vec<[u32; 3]>)> {
    if vertices.len() < 4 || indices.is_empty() {
        return Vec::new();
    }
    let parameters = VHACDParameters {
        resolution: settings.resolution.clamp(8, 512),
        concavity: settings.concavity.max(0.0),
        max_convex_hulls: settings.max_hulls.max(1),
        ..Default::default()
    };
    let decomposition = VHACD::decompose(&parameters, vertices, indices, false);
    decomposition
        .compute_convex_hulls(parameters.convex_hull_downsampling)
        .into_iter()
        .filter(|(points, triangles)| points.len() >= 4 && !triangles.is_empty())
        .collect()
}
