//! Clustered forward shading: point and spot lights assigned to a grid of view-frustum cells
//! (froxels), so each fragment only loops over the lights near it.
//!
//! The grid is [`CLUSTER_DIMS`] tiles across the screen and depth slices spaced
//! exponentially between the camera's near and far planes. Each frame:
//! - The CPU transforms the visible lights into view space as [`CullLight`]s, and computes the
//!   corner rays and slice depths the cluster boxes are built from ([`BoundsInputs`]).
//! - **Full tier:** the `cluster_bounds` compute pass turns those into view-space boxes (only
//!   when the projection changes), and the `light_cull` compute pass writes each cluster's
//!   light list. Budget: [`FULL_LIGHTS`] lights, [`FULL_LIGHTS_PER_CLUSTER`] per cluster.
//! - **Downlevel tier:** [`cpu::bin_lights`] does the same on the CPU, and the lists go to the
//!   GPU as integer textures read with `textureLoad`. Budget: [`DOWNLEVEL_LIGHTS`] lights,
//!   [`DOWNLEVEL_LIGHTS_PER_CLUSTER`] per cluster.
//!
//! Both paths use the same inputs and the same tests in the same order, so their lists match
//! (checked by `tests/clustered.rs`).

pub mod cpu;
pub(crate) mod gpu;

use ackee_core::math::{Mat4, Vec3, Vec4};
use bytemuck::{Pod, Zeroable};

/// Tiles across, tiles down, and depth slices.
pub const CLUSTER_DIMS: [u32; 3] = [16, 9, 24];
/// Clusters in the grid.
pub const CLUSTER_COUNT: usize = (CLUSTER_DIMS[0] * CLUSTER_DIMS[1] * CLUSTER_DIMS[2]) as usize;
/// Lights the Full tier shades per frame.
pub const FULL_LIGHTS: usize = 4096;
pub const FULL_LIGHTS_PER_CLUSTER: usize = 128;
/// Lights the Downlevel tier shades per frame.
///
/// A 16 KiB uniform block, which is what a WebGPU-class device promises, divided by the
/// ninety-six bytes a light takes now that it can be a rectangle or a disc as well as a point.
/// It was 256 when a light was sixty-four bytes.
pub const DOWNLEVEL_LIGHTS: usize = 170;
pub const DOWNLEVEL_LIGHTS_PER_CLUSTER: usize = 32;

/// A cluster's index from its tile and slice.
pub fn cluster_index(x: u32, y: u32, z: u32) -> usize {
    let [dx, dy, _] = CLUSTER_DIMS;
    (x + y * dx + z * dx * dy) as usize
}

/// A cluster's view-space box (the camera looks down -Z).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct ClusterBounds {
    pub min: [f32; 4],
    pub max: [f32; 4],
}

/// What cluster boxes are built from: rays through the tile corners (scaled to depth 1) and
/// the slice depths. Uploaded as the `cluster_bounds` pass's uniform.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct BoundsInputs {
    /// `(CLUSTER_DIMS[0] + 1) * (CLUSTER_DIMS[1] + 1)` view-space directions with z = -1,
    /// row by row from the top left.
    pub corners: [[f32; 4]; 170],
    /// `CLUSTER_DIMS[2] + 1` distances from the camera, four per element.
    pub slice_depths: [[f32; 4]; 7],
}

impl BoundsInputs {
    /// The inputs for a perspective projection with these near and far distances.
    pub fn new(projection: &Mat4, near: f32, far: f32) -> Self {
        let [dx, dy, dz] = CLUSTER_DIMS;
        let inverse = projection.inverse();
        let mut corners = [[0.0; 4]; 170];
        for y in 0..=dy {
            for x in 0..=dx {
                let ndc = Vec4::new(
                    -1.0 + 2.0 * x as f32 / dx as f32,
                    1.0 - 2.0 * y as f32 / dy as f32,
                    1.0,
                    1.0,
                );
                let point = inverse * ndc;
                let point = point.truncate() / point.w;
                // Scaled so z = -1: a view-space point at distance d is this times d.
                let direction = point / -point.z;
                corners[(x + y * (dx + 1)) as usize] = direction.extend(0.0).to_array();
            }
        }
        let mut slice_depths = [[0.0; 4]; 7];
        let ratio = far / near;
        for slice in 0..=dz {
            slice_depths[slice as usize / 4][slice as usize % 4] =
                near * ratio.powf(slice as f32 / dz as f32);
        }
        Self {
            corners,
            slice_depths,
        }
    }

    fn slice_depth(&self, slice: u32) -> f32 {
        self.slice_depths[slice as usize / 4][slice as usize % 4]
    }

    /// The box of one cluster. The `cluster_bounds` compute shader does exactly this.
    pub fn bounds(&self, x: u32, y: u32, z: u32) -> ClusterBounds {
        let width = CLUSTER_DIMS[0] + 1;
        let (near, far) = (self.slice_depth(z), self.slice_depth(z + 1));
        let mut min = Vec3::splat(f32::MAX);
        let mut max = Vec3::splat(f32::MIN);
        for (cx, cy) in [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)] {
            let corner = Vec4::from(self.corners[(cx + cy * width) as usize]).truncate();
            for depth in [near, far] {
                let point = corner * depth;
                min = min.min(point);
                max = max.max(point);
            }
        }
        ClusterBounds {
            min: min.extend(0.0).to_array(),
            max: max.extend(0.0).to_array(),
        }
    }

    /// Every cluster's box, in cluster index order.
    pub fn all_bounds(&self) -> Vec<ClusterBounds> {
        let [dx, dy, dz] = CLUSTER_DIMS;
        let mut bounds = Vec::with_capacity(CLUSTER_COUNT);
        for z in 0..dz {
            for y in 0..dy {
                for x in 0..dx {
                    bounds.push(self.bounds(x, y, z));
                }
            }
        }
        bounds
    }
}

/// A light as culling sees it, in view space.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct CullLight {
    /// xyz: view-space position, w: range
    pub center_radius: [f32; 4],
    /// xyz: view-space direction a spot light points, w: cosine of its outer angle (or 2 for
    /// a point light)
    pub direction_cos: [f32; 4],
    /// x: sine of a spot light's outer angle
    pub sin: [f32; 4],
}

impl CullLight {
    /// A point light (`cone: None`) or a spot light with its outer half-angle's cosine.
    pub fn new(view: &Mat4, position: Vec3, range: f32, spot: Option<(Vec3, f32)>) -> Self {
        let center = view.transform_point3(position);
        let (direction, cos, sin) = match spot {
            Some((direction, cos_outer)) => {
                let cos = cos_outer.clamp(-1.0, 1.0);
                (
                    view.transform_vector3(direction).normalize_or(Vec3::NEG_Z),
                    cos,
                    (1.0 - cos * cos).max(0.0).sqrt(),
                )
            }
            None => (Vec3::ZERO, 2.0, 0.0),
        };
        Self {
            center_radius: center.extend(range).to_array(),
            direction_cos: direction.extend(cos).to_array(),
            sin: [sin, 0.0, 0.0, 0.0],
        }
    }
}

/// Each cluster's light list: indices into the frame's lights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightClusters {
    /// The list capacity per cluster.
    pub per_cluster: usize,
    /// Lights in each cluster.
    pub counts: Vec<u32>,
    /// `per_cluster` slots per cluster; the first `counts[i]` of cluster `i` are used.
    pub indices: Vec<u32>,
}

impl LightClusters {
    pub fn lights(&self, cluster: usize) -> &[u32] {
        let start = cluster * self.per_cluster;
        &self.indices[start..start + self.counts[cluster] as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_core::math::camera::rh::proj::directx::perspective;

    #[test]
    fn cluster_boxes_tile_the_frustum() {
        let projection = perspective(60f32.to_radians(), 16.0 / 9.0, 0.1, 100.0);
        let inputs = BoundsInputs::new(&projection, 0.1, 100.0);
        let bounds = inputs.all_bounds();
        assert_eq!(bounds.len(), CLUSTER_COUNT);
        // Slices span near to far exponentially.
        assert!((inputs.slice_depth(0) - 0.1).abs() < 1e-6);
        assert!((inputs.slice_depth(24) - 100.0).abs() < 1e-3);
        assert!((inputs.slice_depth(12) - (0.1f32 * 100.0).sqrt()).abs() < 1e-3);
        // The first slice starts at the near plane; the last ends at the far plane.
        let first = bounds[cluster_index(0, 0, 0)];
        let last = bounds[cluster_index(15, 8, 23)];
        assert!((first.max[2] + 0.1).abs() < 1e-5, "{first:?}");
        assert!((last.min[2] + 100.0).abs() < 1e-2, "{last:?}");
        // The top-left tile is up and to the left; the bottom-right one down and to the right.
        assert!(first.max[0] <= 0.0 && first.min[1] >= 0.0);
        assert!(last.min[0] >= 0.0 && last.max[1] <= 0.0);
        // Neighbouring tiles' boxes touch or overlap, so no point falls between them.
        let right = bounds[cluster_index(1, 0, 0)];
        assert!(right.min[0] <= first.max[0] && right.max[0] > first.max[0]);
        let deeper = bounds[cluster_index(0, 0, 1)];
        assert!(deeper.max[2] >= first.min[2]);
    }
}
