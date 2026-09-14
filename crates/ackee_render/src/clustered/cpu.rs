//! CPU light binning for the Downlevel tier (and the reference the compute path is tested
//! against). The tests here mirror `shaders/clustered/cull.wgsl` operation for operation.

use super::{CLUSTER_COUNT, ClusterBounds, CullLight, LightClusters};

/// Whether a sphere touches a box: the squared distance from the center to the box.
// Indexed loops, to match the WGSL step for step.
#[allow(clippy::needless_range_loop)]
fn sphere_hits_box(center: [f32; 4], bounds: &ClusterBounds) -> bool {
    let mut distance_squared = 0.0;
    for axis in 0..3 {
        let v = center[axis];
        if v < bounds.min[axis] {
            let d = bounds.min[axis] - v;
            distance_squared += d * d;
        } else if v > bounds.max[axis] {
            let d = v - bounds.max[axis];
            distance_squared += d * d;
        }
    }
    distance_squared <= center[3] * center[3]
}

/// Whether a spot light's cone can reach a box's bounding sphere (Bart Wronski's test).
#[allow(clippy::needless_range_loop)]
fn cone_hits_box(light: &CullLight, bounds: &ClusterBounds) -> bool {
    let mut sphere = [0.0f32; 3];
    let mut radius_squared = 0.0;
    for axis in 0..3 {
        sphere[axis] = (bounds.min[axis] + bounds.max[axis]) * 0.5;
        let half = (bounds.max[axis] - bounds.min[axis]) * 0.5;
        radius_squared += half * half;
    }
    let radius = radius_squared.sqrt();
    let mut v = [0.0f32; 3];
    let mut length_squared = 0.0;
    let mut along = 0.0;
    for axis in 0..3 {
        v[axis] = sphere[axis] - light.center_radius[axis];
        length_squared += v[axis] * v[axis];
        along += v[axis] * light.direction_cos[axis];
    }
    let (cos, sin) = (light.direction_cos[3], light.sin[0]);
    let closest = cos * (length_squared - along * along).max(0.0).sqrt() - along * sin;
    let angle_cull = closest > radius;
    let front_cull = along > radius + light.center_radius[3];
    let back_cull = along < -radius;
    !(angle_cull || front_cull || back_cull)
}

/// Whether a light may affect anything in a cluster.
pub fn light_hits_cluster(light: &CullLight, bounds: &ClusterBounds) -> bool {
    sphere_hits_box(light.center_radius, bounds)
        && (light.direction_cos[3] > 1.5 || cone_hits_box(light, bounds))
}

/// Each cluster's lights, in light order, up to `per_cluster` of them.
pub fn bin_lights(
    bounds: &[ClusterBounds],
    lights: &[CullLight],
    per_cluster: usize,
) -> LightClusters {
    let mut counts = vec![0u32; CLUSTER_COUNT];
    let mut indices = vec![0u32; CLUSTER_COUNT * per_cluster];
    for (cluster, bounds) in bounds.iter().enumerate().take(CLUSTER_COUNT) {
        let mut count = 0;
        for (i, light) in lights.iter().enumerate() {
            if count < per_cluster && light_hits_cluster(light, bounds) {
                indices[cluster * per_cluster + count] = i as u32;
                count += 1;
            }
        }
        counts[cluster] = count as u32;
    }
    LightClusters {
        per_cluster,
        counts,
        indices,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clustered::{BoundsInputs, CLUSTER_DIMS, cluster_index};
    use ackee_core::math::camera::rh::proj::directx::perspective;
    use ackee_core::math::{Mat4, Vec3};

    fn bounds() -> Vec<ClusterBounds> {
        let projection = perspective(90f32.to_radians(), 1.0, 0.1, 100.0);
        BoundsInputs::new(&projection, 0.1, 100.0).all_bounds()
    }

    #[test]
    fn point_lights_land_in_the_clusters_around_them() {
        let bounds = bounds();
        let view = Mat4::IDENTITY;
        // 10 m straight ahead, 1 m reach: the middle tiles of the slices around 10 m.
        let light = CullLight::new(&view, Vec3::new(0.0, 0.0, -10.0), 1.0, None);
        let clusters = bin_lights(&bounds, &[light], 8);
        let hit: Vec<usize> = (0..CLUSTER_COUNT)
            .filter(|&c| clusters.counts[c] > 0)
            .collect();
        assert!(!hit.is_empty());
        let middle = cluster_index(7, 4, 0) % (CLUSTER_DIMS[0] * CLUSTER_DIMS[1]) as usize;
        let tiles: std::collections::HashSet<usize> = hit
            .iter()
            .map(|c| c % (CLUSTER_DIMS[0] * CLUSTER_DIMS[1]) as usize)
            .collect();
        assert!(tiles.contains(&middle), "{tiles:?}");
        for &c in &hit {
            let b = bounds[c];
            assert!(
                b.max[2] >= -11.0 && b.min[2] <= -9.0,
                "slice near 10 m: {b:?}"
            );
        }
        // Behind the camera, nothing.
        let behind = CullLight::new(&view, Vec3::new(0.0, 0.0, 10.0), 1.0, None);
        assert!(
            bin_lights(&bounds, &[behind], 8)
                .counts
                .iter()
                .all(|&c| c == 0)
        );
    }

    #[test]
    fn spot_cones_skip_clusters_behind_and_beside_them() {
        let bounds = bounds();
        let view = Mat4::IDENTITY;
        let position = Vec3::new(0.0, 0.0, -10.0);
        let point = CullLight::new(&view, position, 5.0, None);
        // Pointing further away with a narrow cone.
        let spot = CullLight::new(
            &view,
            position,
            5.0,
            Some((Vec3::NEG_Z, 10f32.to_radians().cos())),
        );
        let (points, spots) = (
            bin_lights(&bounds, &[point], 8),
            bin_lights(&bounds, &[spot], 8),
        );
        let total = |c: &LightClusters| c.counts.iter().sum::<u32>();
        assert!(total(&spots) > 0 && total(&spots) < total(&points));
        for (cluster, bounds) in bounds.iter().enumerate() {
            if spots.counts[cluster] > 0 {
                assert!(points.counts[cluster] > 0, "the cone is inside the sphere");
                assert!(bounds.min[2] <= -9.0, "nothing in front of the apex");
            }
        }
    }

    #[test]
    fn lists_keep_light_order_and_the_capacity() {
        let bounds = bounds();
        let lights: Vec<CullLight> = (0..10)
            .map(|_| CullLight::new(&Mat4::IDENTITY, Vec3::new(0.0, 0.0, -10.0), 2.0, None))
            .collect();
        let clusters = bin_lights(&bounds, &lights, 4);
        let busy = (0..CLUSTER_COUNT)
            .find(|&c| clusters.counts[c] > 0)
            .unwrap();
        assert_eq!(clusters.lights(busy), [0, 1, 2, 3]);
    }
}
