// light_cull (Full tier): each cluster's list of the lights that may reach it, and of the decals
// and fog volumes whose (grown) bounding spheres touch it. Mirrors clustered/cpu.rs operation
// for operation, so both give the same lists.

import package::clustered::common::{CLUSTER_DIMS, ClusterBounds, cluster_index};

struct CullParams {
    light_count: u32,
    per_cluster: u32,
    decal_count: u32,
    fog_volume_count: u32,
};

// Where the decals' and the fog volumes' spheres start in `lights` (DECAL_BASE and
// FOG_VOLUME_BASE in clustered/gpu.rs: FULL_LIGHTS, then MAX_DECALS more).
const DECAL_BASE: u32 = 4096u;
const FOG_VOLUME_BASE: u32 = 8192u;
// Slots a cluster has for each (FULL_DECALS_PER_CLUSTER and FULL_FOG_VOLUMES_PER_CLUSTER in
// clustered/mod.rs). Their lists follow every cluster's lights in `cluster_indices`.
const DECALS_PER_CLUSTER: u32 = 64u;
const FOG_VOLUMES_PER_CLUSTER: u32 = 32u;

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
// Per cluster: offset of its lights in cluster_indices, and how many lights, decals and fog
// volumes it lists.
@group(0) @binding(3) var<storage, read_write> cluster_ranges: array<vec4<u32>>;
@group(0) @binding(4) var<storage, read_write> cluster_indices: array<u32>;

// Squared distance from a coordinate to an interval (0 inside it).
fn axis_distance_squared(v: f32, lo: f32, hi: f32) -> f32 {
    if v < lo {
        let d = lo - v;
        return d * d;
    } else if v > hi {
        let d = v - hi;
        return d * d;
    }
    return 0.0;
}

// Written out per axis (no loops over vector components), which FXC on D3D12 needs; the sums
// run in the same order as cpu.rs.
fn sphere_hits_box(center: vec4<f32>, box: ClusterBounds) -> bool {
    let distance_squared = axis_distance_squared(center.x, box.min.x, box.max.x)
        + axis_distance_squared(center.y, box.min.y, box.max.y)
        + axis_distance_squared(center.z, box.min.z, box.max.z);
    return distance_squared <= center.w * center.w;
}

fn cone_hits_box(light: CullLight, box: ClusterBounds) -> bool {
    let sphere = (box.min.xyz + box.max.xyz) * 0.5;
    let half = (box.max.xyz - box.min.xyz) * 0.5;
    let radius = sqrt(half.x * half.x + half.y * half.y + half.z * half.z);
    let v = sphere - light.center_radius.xyz;
    let length_squared = v.x * v.x + v.y * v.y + v.z * v.z;
    let along = v.x * light.direction_cos.x + v.y * light.direction_cos.y + v.z * light.direction_cos.z;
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
    // The decals and the fog volumes, as spheres and in the frame's order: a fragment blends
    // its decals in the order its list has them, which has to be the order they came in.
    let cluster_count = CLUSTER_DIMS.x * CLUSTER_DIMS.y * CLUSTER_DIMS.z;
    let decal_offset = cluster_count * params.per_cluster + cluster * DECALS_PER_CLUSTER;
    var decals = 0u;
    for (var i = 0u; i < params.decal_count; i++) {
        if decals < DECALS_PER_CLUSTER && sphere_hits_box(lights[DECAL_BASE + i].center_radius, box) {
            cluster_indices[decal_offset + decals] = i;
            decals++;
        }
    }
    let fog_offset = cluster_count * (params.per_cluster + DECALS_PER_CLUSTER)
        + cluster * FOG_VOLUMES_PER_CLUSTER;
    var fog_volumes = 0u;
    for (var i = 0u; i < params.fog_volume_count; i++) {
        if fog_volumes < FOG_VOLUMES_PER_CLUSTER
            && sphere_hits_box(lights[FOG_VOLUME_BASE + i].center_radius, box) {
            cluster_indices[fog_offset + fog_volumes] = i;
            fog_volumes++;
        }
    }
    cluster_ranges[cluster] = vec4<u32>(offset, count, decals, fog_volumes);
}
