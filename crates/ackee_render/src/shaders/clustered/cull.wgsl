// light_cull (Full tier): each cluster's list of the lights that may reach it. Mirrors
// clustered/cpu.rs operation for operation, so both give the same lists.

#include "clustered/common.wgsl"

struct CullParams {
    light_count: u32,
    per_cluster: u32,
    _pad0: u32,
    _pad1: u32,
};

// A light in view space.
struct CullLight {
    // xyz: position, w: range
    center_radius: vec4<f32>,
    // xyz: where a spot light points, w: cosine of its outer angle (2 for point lights)
    direction_cos: vec4<f32>,
    // x: sine of a spot light's outer angle
    sin: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: CullParams;
@group(0) @binding(1) var<storage, read> bounds: array<ClusterBounds>;
@group(0) @binding(2) var<storage, read> lights: array<CullLight>;
// Per cluster: offset into cluster_indices, and count.
@group(0) @binding(3) var<storage, read_write> cluster_ranges: array<vec2<u32>>;
@group(0) @binding(4) var<storage, read_write> cluster_indices: array<u32>;

fn sphere_hits_box(center: vec4<f32>, box: ClusterBounds) -> bool {
    var distance_squared = 0.0;
    for (var axis = 0; axis < 3; axis++) {
        let v = center[axis];
        if v < box.min[axis] {
            let d = box.min[axis] - v;
            distance_squared += d * d;
        } else if v > box.max[axis] {
            let d = v - box.max[axis];
            distance_squared += d * d;
        }
    }
    return distance_squared <= center.w * center.w;
}

fn cone_hits_box(light: CullLight, box: ClusterBounds) -> bool {
    var sphere = vec3<f32>(0.0);
    var radius_squared = 0.0;
    for (var axis = 0; axis < 3; axis++) {
        sphere[axis] = (box.min[axis] + box.max[axis]) * 0.5;
        let half = (box.max[axis] - box.min[axis]) * 0.5;
        radius_squared += half * half;
    }
    let radius = sqrt(radius_squared);
    var length_squared = 0.0;
    var along = 0.0;
    for (var axis = 0; axis < 3; axis++) {
        let v = sphere[axis] - light.center_radius[axis];
        length_squared += v * v;
        along += v * light.direction_cos[axis];
    }
    let cos_outer = light.direction_cos.w;
    let sin_outer = light.sin.x;
    let closest = cos_outer * sqrt(max(length_squared - along * along, 0.0)) - along * sin_outer;
    let angle_cull = closest > radius;
    let front_cull = along > radius + light.center_radius.w;
    let back_cull = along < -radius;
    return !(angle_cull || front_cull || back_cull);
}

fn light_hits_cluster(light: CullLight, box: ClusterBounds) -> bool {
    return sphere_hits_box(light.center_radius, box)
        && (light.direction_cos.w > 1.5 || cone_hits_box(light, box));
}

@compute @workgroup_size(8, 8, 4)
fn cs_cull(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id >= CLUSTER_DIMS) {
        return;
    }
    let cluster = cluster_index(id);
    let box = bounds[cluster];
    let offset = cluster * params.per_cluster;
    var count = 0u;
    for (var i = 0u; i < params.light_count; i++) {
        if count < params.per_cluster && light_hits_cluster(lights[i], box) {
            cluster_indices[offset + count] = i;
            count++;
        }
    }
    cluster_ranges[cluster] = vec2<u32>(offset, count);
}
