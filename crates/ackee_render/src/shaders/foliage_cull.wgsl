// Foliage culling on the Full tier (foliage.rs): every candidate instance of a layer is tested
// against the view frustum and the layer's cull distance, and visible ones are copied into the
// block of their level of detail, whose indirect draw counts them. The Downlevel tier runs the
// same test on the CPU.

struct Instance {
    // xyz: base, w: scale
    placement: vec4<f32>,
    rotation: vec4<f32>,
};

struct DrawArgs {
    index_count: u32,
    instance_count: atomic<u32>,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
};

struct Cull {
    // Inward-facing frustum planes: dot(xyz, point) + w >= 0 inside.
    planes: array<vec4<f32>, 6>,
    // xyz: camera position, w: cull distance
    camera: vec4<f32>,
    // Where each level of detail ends
    lods: vec4<f32>,
    // x: candidates, y: levels of detail, z: instances each level's block holds
    counts: vec4<u32>,
    // x: bounding sphere radius at scale 1, y: its center's height above the base at scale 1
    bounds: vec4<f32>,
};

@group(0) @binding(0) var<uniform> cull: Cull;
@group(0) @binding(1) var<storage, read> candidates: array<Instance>;
@group(0) @binding(2) var<storage, read_write> visible: array<Instance>;
@group(0) @binding(3) var<storage, read_write> draws: array<DrawArgs>;

@compute @workgroup_size(64)
fn cs_foliage_cull(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if index >= cull.counts.x {
        return;
    }
    let instance = candidates[index];
    let scale = instance.placement.w;
    let base = instance.placement.xyz;
    let center = base + vec3<f32>(0.0, cull.bounds.y * scale, 0.0);
    let radius = cull.bounds.x * scale;
    for (var p = 0u; p < 6u; p++) {
        let plane = cull.planes[p];
        if dot(plane.xyz, center) + plane.w < -radius {
            return;
        }
    }
    let distance = length(base - cull.camera.xyz);
    if distance > cull.camera.w {
        return;
    }
    var lod = cull.counts.y - 1u;
    for (var level = 0u; level < cull.counts.y; level++) {
        if distance <= cull.lods[level] {
            lod = level;
            break;
        }
    }
    let slot = atomicAdd(&draws[lod].instance_count, 1u);
    if slot < cull.counts.z {
        visible[lod * cull.counts.z + slot] = instance;
    }
}
