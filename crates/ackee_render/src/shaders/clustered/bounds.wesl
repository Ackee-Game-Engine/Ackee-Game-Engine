// cluster_bounds (Full tier): each cluster's view-space box, from the tile corner rays and the
// slice depths the CPU computes. Mirrors BoundsInputs::bounds in clustered/mod.rs.

import package::clustered::common::{CLUSTER_DIMS, ClusterBounds, cluster_index};

struct BoundsInputs {
    // 17 x 10 view-space directions with z = -1, row by row from the top left.
    corners: array<vec4<f32>, 170>,
    // 25 slice depths, four per element.
    slice_depths: array<vec4<f32>, 7>,
};

@group(0) @binding(0) var<uniform> inputs: BoundsInputs;
@group(0) @binding(1) var<storage, read_write> bounds: array<ClusterBounds>;

fn slice_depth(slice: u32) -> f32 {
    return inputs.slice_depths[slice / 4u][slice % 4u];
}

@compute @workgroup_size(8, 8, 4)
fn cs_bounds(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id >= CLUSTER_DIMS) {
        return;
    }
    let width = CLUSTER_DIMS.x + 1u;
    let near = slice_depth(id.z);
    let far = slice_depth(id.z + 1u);
    var lo = vec3<f32>(1e30);
    var hi = vec3<f32>(-1e30);
    for (var i = 0u; i < 4u; i++) {
        let corner = inputs.corners[(id.x + i % 2u) + (id.y + i / 2u) * width].xyz;
        let a = corner * near;
        let b = corner * far;
        lo = min(min(lo, a), b);
        hi = max(max(hi, a), b);
    }
    bounds[cluster_index(id)] = ClusterBounds(vec4<f32>(lo, 0.0), vec4<f32>(hi, 0.0));
}
