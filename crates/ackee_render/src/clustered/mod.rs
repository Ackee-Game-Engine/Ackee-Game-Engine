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
//!
//! The Full tier bins two more things into the same grid in the same pass: decals
//! ([`crate::decals`]) and fog volumes ([`crate::fog`]), each as the bounding sphere of what it
//! covers, grown by a [`CullMargin`]. They get lists of their own after the lights' in the one
//! index buffer ([`FULL_DECALS_PER_CLUSTER`] and [`FULL_FOG_VOLUMES_PER_CLUSTER`] slots a
//! cluster), and each cluster's range carries their counts beside the lights'. The Downlevel
//! tier has neither decals nor fog volumes, so its lists are the lights' alone.

pub mod cpu;
pub(crate) mod gpu;

use std::borrow::Cow;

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
/// Decals a cluster lists on the Full tier: what one fragment can blend. Past it the first in
/// the frame's order are kept, as a cluster's lights are. Sixty-four is a wall shot to pieces
/// seen from across the room -- every hole in a screen tile at one depth -- and it has to be at
/// least the sixteen a frame once held, so that a scene that fits the old cap is painted
/// exactly as it was.
pub const FULL_DECALS_PER_CLUSTER: usize = 64;
/// Fog volumes a cluster lists on the Full tier: what one froxel adds up. Volumes are large and
/// overlap little, so this is generous; like the decals' it is at least the old sixteen.
pub const FULL_FOG_VOLUMES_PER_CLUSTER: usize = 32;
/// Where the decals' lists start in the Full tier's index buffer, after every cluster's lights.
pub const DECAL_LISTS: usize = CLUSTER_COUNT * FULL_LIGHTS_PER_CLUSTER;
/// Where the fog volumes' lists start, after the decals'.
pub const FOG_VOLUME_LISTS: usize = DECAL_LISTS + CLUSTER_COUNT * FULL_DECALS_PER_CLUSTER;

/// How much a decal's or a fog volume's bounding sphere is grown before it is binned.
///
/// A light that misses a cluster by a hair lights nothing there anyway -- its falloff has
/// reached zero -- so the lights are binned as they are. A decal or a fog volume has a hard
/// edge, and the point that reads a list is not placed by the arithmetic the cluster boxes were
/// built with: a fragment's position is interpolated across a triangle drawn through the
/// temporal filter's jittered projection, while the box it is looked up in comes from the
/// unjittered one; and a froxel's point is jittered anywhere inside the froxel while the tile
/// it looks up is taken from the froxel's corner. Either can put the point a little outside
/// the box of the cluster whose list it reads. A decal missing from that list would be a seam
/// along a tile's edge; so the sphere is grown by more than any of that can come to -- two
/// pixels, plus half a froxel where the froxels read it, at the far side of the sphere -- plus
/// the near plane, which covers a froxel between the camera and the first slice, and a
/// thousandth for the rounding in between. It costs a few extra entries in the clusters at a
/// sphere's rim, and it is what lets the clustered lists give byte for byte what walking every
/// decal and every volume gave.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CullMargin {
    /// Grown per metre of distance from the camera to the sphere's far side.
    pub per_metre: f32,
    /// Grown whatever the distance.
    pub fixed: f32,
}

impl CullMargin {
    /// The margin for a perspective `projection` drawn at `size` pixels with this `near`
    /// plane, and for points placed in a froxel grid of `froxels` across and down where there
    /// is one.
    pub fn new(
        projection: &Mat4,
        near: f32,
        size: (u32, u32),
        froxels: Option<(u32, u32)>,
    ) -> Self {
        // What one pixel spans at a metre's distance, across and down.
        let span = |scale: f32, pixels: u32| 2.0 / (scale.abs().max(1e-6) * pixels.max(1) as f32);
        let pixel = (
            span(projection.x_axis.x, size.0),
            span(projection.y_axis.y, size.1),
        );
        let froxel = froxels.map_or((0.0, 0.0), |(across, down)| {
            (
                span(projection.x_axis.x, across),
                span(projection.y_axis.y, down),
            )
        });
        let x = 2.0 * pixel.0 + 0.5 * froxel.0;
        let y = 2.0 * pixel.1 + 0.5 * froxel.1;
        Self {
            per_metre: (x * x + y * y).sqrt() + 1e-3,
            fixed: near.max(0.0),
        }
    }

    /// The radius a sphere this far from the camera (`distance`, to its centre) is binned with.
    pub fn grow(&self, distance: f32, radius: f32) -> f32 {
        radius + self.fixed + self.per_metre * (distance + radius)
    }

    /// A sphere as the culling pass sees it, grown.
    pub fn sphere(&self, view: &Mat4, camera: Vec3, centre: Vec3, radius: f32) -> CullLight {
        let grown = self.grow(centre.distance(camera), radius);
        CullLight::new(view, centre, grown, None)
    }
}

/// What a frame keeps of more `items` than the cap: the `cap` nearest the camera, by
/// `distance`, in the order they came in. Under the cap, all of them, untouched.
///
/// The nearest rather than the first, because a large level's first few thousand decals in
/// entity order are wherever the level's author put them first, and the camera is somewhere
/// else. Their order is kept because it is the order decals blend in.
pub fn nearest_kept<T: Clone>(
    items: &[T],
    cap: usize,
    distance: impl Fn(&T) -> f32,
) -> Cow<'_, [T]> {
    if items.len() <= cap {
        return Cow::Borrowed(items);
    }
    let mut order: Vec<(f32, usize)> = items
        .iter()
        .enumerate()
        .map(|(i, item)| (distance(item), i))
        .collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut kept: Vec<usize> = order[..cap].iter().map(|&(_, i)| i).collect();
    kept.sort_unstable();
    Cow::Owned(kept.into_iter().map(|i| items[i].clone()).collect())
}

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

/// The depths the slices are laid between: those of everything that is binned, and no more.
///
/// Nothing nearer than the nearest sphere or past the farthest reads a list that matters, so a
/// view from a roof, or one whose far plane is kilometres off, gives its slices to where the
/// lights are and not to the metre before the camera. Rounded out to quarter powers of two, so
/// the boxes stay as they are while the camera moves a little.
pub fn slice_range<'a>(
    near: f32,
    far: f32,
    spheres: impl IntoIterator<Item = &'a CullLight>,
) -> (f32, f32) {
    let (from, to) = spheres.into_iter().fold((far, near), |(from, to), sphere| {
        let [_, _, z, radius] = sphere.center_radius;
        (from.min(-z - radius), to.max(-z + radius))
    });
    let quarter = |depth: f32, round: fn(f32) -> f32| (round(depth.log2() * 4.0) / 4.0).exp2();
    let from = quarter(from.min(far).max(near), f32::floor).max(near);
    let to = quarter(to.min(far).max(near), f32::ceil).min(far);
    match to > from * 1.5 {
        true => (from, to),
        // Everything at one depth, or nothing at all.
        false => (near, far),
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

    /// The slices cover every sphere's reach inside the view and leave the rest of it out.
    #[test]
    fn slices_are_laid_where_the_spheres_are() {
        let at = |depth: f32, radius| {
            CullLight::new(&Mat4::IDENTITY, Vec3::new(3.0, 1.0, -depth), radius, None)
        };
        let (from, to) = slice_range(0.1, 6000.0, &[at(60.0, 10.0), at(300.0, 20.0)]);
        assert!(from <= 50.0 && from > 40.0, "{from}");
        assert!((320.0..400.0).contains(&to), "{to}");
        // A lamp around the camera, and one reaching past the far plane.
        assert_eq!(
            slice_range(0.1, 100.0, &[at(1.0, 5.0), at(99.0, 9.0)]),
            (0.1, 100.0)
        );
        // Nothing to bin, or nothing with a depth of its own, leaves the whole view.
        assert_eq!(slice_range(0.1, 100.0, &[]), (0.1, 100.0));
        assert_eq!(slice_range(0.1, 100.0, &[at(-50.0, 2.0)]), (0.1, 100.0));
        // A small move of the camera keeps the same slices.
        assert_eq!(
            slice_range(0.1, 6000.0, &[at(60.0, 10.0), at(300.0, 20.0)]),
            slice_range(0.1, 6000.0, &[at(60.3, 10.0), at(300.3, 20.0)])
        );
    }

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

    #[test]
    fn under_the_cap_everything_is_kept_and_past_it_the_nearest_in_order() {
        let items: Vec<f32> = vec![5.0, 1.0, 9.0, 3.0, 7.0];
        assert!(matches!(
            nearest_kept(&items, 5, |&d| d),
            Cow::Borrowed(kept) if kept == items.as_slice()
        ));
        // The three nearest are 1, 3 and 5, and they stay in the order they came in.
        assert_eq!(&*nearest_kept(&items, 3, |&d| d), &[5.0, 1.0, 3.0]);
        // A tie goes to the one that came first.
        assert_eq!(&*nearest_kept(&[2.0, 2.0, 2.0], 2, |&d| d), &[2.0, 2.0]);
    }

    #[test]
    fn the_margin_is_a_couple_of_pixels_and_half_a_froxel_at_the_spheres_far_side() {
        let projection = perspective(90f32.to_radians(), 1.0, 0.1, 100.0);
        // A pixel of a 100-pixel-wide frame at 90 degrees spans 2 cm a metre out.
        let pixels = CullMargin::new(&projection, 0.1, (100, 100), None);
        let two_pixels = (2.0f32 * 0.04 * 0.04).sqrt();
        assert!(
            (pixels.per_metre - two_pixels - 1e-3).abs() < 1e-4,
            "{pixels:?}"
        );
        assert_eq!(pixels.fixed, 0.1);
        // Froxels ten times coarser than the pixels add half of one.
        let froxels = CullMargin::new(&projection, 0.1, (100, 100), Some((10, 10)));
        let expected = (2.0f32 * (0.04f32 + 0.1).powi(2)).sqrt() + 1e-3;
        assert!((froxels.per_metre - expected).abs() < 1e-4, "{froxels:?}");
        // Grown by the near plane, and by the margin per metre out to the sphere's far side.
        let grown = pixels.grow(10.0, 1.0);
        assert!((grown - (1.0 + 0.1 + pixels.per_metre * 11.0)).abs() < 1e-5);
    }

    /// The shaders have the list layout written into them as constants; this is where they
    /// are checked against the ones here.
    #[test]
    fn the_shaders_list_layout_matches_this_one() {
        // The frame bind group holds the list layout since Phase 92 split it out of the lighting.
        let lighting = concat!(
            include_str!("../shaders/common/frame.wesl"),
            include_str!("../shaders/common/lighting.wesl")
        );
        let cull = include_str!("../shaders/clustered/cull.wesl");
        let has = |source: &str, line: String| {
            assert!(source.contains(&line), "the shader should say `{line}`");
        };
        has(lighting, format!("const DECAL_BASE: u32 = {FULL_LIGHTS}u;"));
        has(
            lighting,
            format!("const LIGHTS_PER_CLUSTER: u32 = {FULL_LIGHTS_PER_CLUSTER}u;"),
        );
        has(
            lighting,
            format!("const DECALS_PER_CLUSTER: u32 = {FULL_DECALS_PER_CLUSTER}u;"),
        );
        has(
            lighting,
            format!("const FOG_VOLUMES_PER_CLUSTER: u32 = {FULL_FOG_VOLUMES_PER_CLUSTER}u;"),
        );
        has(
            lighting,
            format!(
                "const MAX_REFLECTION_PROBES: i32 = {};",
                crate::reflection_probes::MAX_REFLECTION_PROBES
            ),
        );
        has(
            cull,
            format!("const DECAL_BASE: u32 = {}u;", gpu::DECAL_BASE),
        );
        has(
            cull,
            format!("const FOG_VOLUME_BASE: u32 = {}u;", gpu::FOG_VOLUME_BASE),
        );
        has(
            cull,
            format!("const DECALS_PER_CLUSTER: u32 = {FULL_DECALS_PER_CLUSTER}u;"),
        );
        has(
            cull,
            format!("const FOG_VOLUMES_PER_CLUSTER: u32 = {FULL_FOG_VOLUMES_PER_CLUSTER}u;"),
        );
        // At least the sixteen a frame held before, so a scene that fitted then is drawn whole.
        const { assert!(FULL_DECALS_PER_CLUSTER >= 16 && FULL_FOG_VOLUMES_PER_CLUSTER >= 16) };
    }
}
