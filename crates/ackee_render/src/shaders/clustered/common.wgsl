// The cluster grid, shared by the clustered compute passes. CLUSTER_DIMS in clustered/mod.rs.

const CLUSTER_DIMS = vec3<u32>(16u, 9u, 24u);

// A cluster's view-space box.
struct ClusterBounds {
    min: vec4<f32>,
    max: vec4<f32>,
};

fn cluster_index(id: vec3<u32>) -> u32 {
    return id.x + id.y * CLUSTER_DIMS.x + id.z * CLUSTER_DIMS.x * CLUSTER_DIMS.y;
}
