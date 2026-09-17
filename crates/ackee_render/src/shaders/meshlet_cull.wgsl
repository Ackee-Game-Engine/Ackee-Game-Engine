// GPU-driven culling for static meshes (meshlets.rs), in three compute passes.
//
// 1. `cs_instance_cull`: one thread per draw, testing the whole mesh's bounds against the view
//    frustum and appending the survivors, and writing how many there are where the next pass's
//    indirect dispatch reads it.
// 2. `cs_meshlet_cull`: one workgroup per surviving draw, a thread per meshlet — frustum,
//    normal cone, and the depth pyramid where there is one. A meshlet that lives goes into its
//    bucket's block of the visible list; one the pyramid rejected goes on the deferred list
//    instead, to be looked at again once this frame's own depth is in the pyramid.
// 3. `cs_meshlet_deferred`: one thread per deferred meshlet, after the pyramid has been rebuilt
//    from what phase two drew. What is still hidden is gone; what is not joins its bucket.
//
// Splitting the first two is what keeps the work proportional to what is on screen: a warehouse
// of twenty thousand crates is twenty thousand threads in the first pass, and meshlet threads
// only for the draws that survived it. Splitting the last one off is what keeps the occlusion
// test from dropping something that was hidden a frame ago and is not hidden now — the case a
// single-phase test gets wrong, and the one a camera turning a corner meets every frame.
//
// A meshlet reaches a bucket through exactly one of the two paths, so nothing is drawn twice.

#include "common/meshlet.wgsl"

struct MeshletObject {
    model: mat4x4<f32>,
    normal_matrix: mat4x4<f32>,
};

struct MeshletCull {
    // Inward-facing frustum planes: dot(xyz, point) + w >= 0 inside.
    planes: array<vec4<f32>, 6>,
    // xyz: the camera position the normal cones are tested against, w: unused
    camera: vec4<f32>,
    // x: draws offered, y: 1 when the normal cone test runs at all, z: where the deferred list
    // starts in the scratch buffer, w: 1 when a depth pyramid is bound
    counts: vec4<u32>,
    // x and y: the pyramid's top level in texels, z: its level count, w: unused
    pyramid: vec4<f32>,
    // x: the bucket offset appends go through, so the deferred pass fills a block of its own
    // and the two draws never have to know how much the other kept. y: 1 to keep what the
    // pyramid culled and drop what it did not, which is the Occlusion debug view. z: 1 when
    // task and mesh shaders are drawing, and the surviving draws go into their bucket's own
    // block rather than one shared list.
    flags: vec4<u32>,
    // Where this view's own blocks start, since every view culls the same draws into one set
    // of buffers. x: its surviving draws in the scratch buffer. y: its control words. zw:
    // unused.
    offsets: vec4<u32>,
    // What the pyramid's depths were rendered with: the previous frame's view-projection in
    // the second pass, this frame's in the third.
    pyramid_view_proj: mat4x4<f32>,
};

// One bucket's indirect draw. wgpu reads the first four words as `DrawIndirectArgs`; the rest
// is this shader's own, which is why the array is strided at 32 bytes and each bucket's draw is
// issued at its own offset.
// One bucket's indirect arguments, read two ways. On the compute path wgpu reads the first
// four words as `DrawIndirectArgs`; on the mesh-shader path it reads the first three as the
// task dispatch, whose `x` this shader counts and whose `y` and `z` the CPU wrote. Either way
// the words past them are this shader's own, which is why the array is strided at 32 bytes and
// each bucket is issued at its own offset.
struct MeshletDraw {
    // Compute path: the vertices a draw covers per meshlet. Mesh path: the surviving draws.
    vertex_count: atomic<u32>,
    // Compute path: the meshlets kept. Mesh path: task workgroups per surviving draw.
    instance_count: atomic<u32>,
    first_vertex: u32,
    first_instance: u32,
    // Where this bucket's block of the visible list starts. Every bucket's meshlet total is
    // known when the frame is recorded, so the blocks are exact rather than a shared pool.
    first_visible: u32,
    // Where its block of surviving draws starts, which is its first draw: the frame's draws
    // are sorted by bucket, so a bucket's are a run.
    first_survivor: u32,
    pad: vec2<u32>,
};

// Each view has nine of these, at `cull.offsets.y`. Word 0 to 2: the meshlet pass's indirect
// dispatch (x is the surviving draw count, y and z are 1). Word 3 to 5: the deferred pass's, x
// being its thread count in workgroups. Word 6: deferred meshlets, which is also the atomic the
// third pass walks. Word 7: visible meshlets, word 8: meshlets the pyramid dropped — the last
// two for `RenderStats`, read back a frame late.
const CONTROL_MESHLET_DISPATCH: u32 = 0u;
const CONTROL_DEFERRED_DISPATCH: u32 = 3u;
const CONTROL_DEFERRED: u32 = 6u;
const CONTROL_VISIBLE: u32 = 7u;
const CONTROL_OCCLUDED: u32 = 8u;

@group(0) @binding(0) var<uniform> cull: MeshletCull;
@group(0) @binding(1) var<storage, read> instances: array<MeshletInstance>;
@group(0) @binding(2) var<storage, read> objects: array<MeshletObject>;
@group(0) @binding(3) var<storage, read> meshlets: array<Meshlet>;
@group(0) @binding(4) var<storage, read_write> visible: array<VisibleMeshlet>;
@group(0) @binding(5) var<storage, read_write> draws: array<MeshletDraw>;
// Surviving draws first (`counts.z` of them at most), then the deferred meshlets.
@group(0) @binding(6) var<storage, read_write> scratch: array<VisibleMeshlet>;
@group(0) @binding(7) var<storage, read_write> control: array<atomic<u32>>;
@group(0) @binding(8) var depth_pyramid: texture_2d<f32>;

@compute @workgroup_size(64)
fn cs_instance_cull(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if index >= cull.counts.x {
        return;
    }
    let instance = instances[index];
    if instance.data.w == 0u {
        return;
    }
    let model = objects[instance.data.x].model;
    let sphere = meshlet_world_sphere(model, instance.bounds_min.xyz, instance.bounds_max.xyz);
    if !meshlet_in_frustum(cull.planes, sphere) {
        return;
    }
    if cull.flags.z == 1u {
        // The mesh-shader path dispatches per bucket, so each bucket keeps its survivors in a
        // block of its own and its task dispatch counts them.
        let bucket = cull.flags.x + instance.extra.x;
        let slot = atomicAdd(&draws[bucket].vertex_count, 1u);
        let at = draws[bucket].first_survivor + slot;
        if at < cull.counts.z {
            scratch[at] = VisibleMeshlet(index, 0u);
        }
        return;
    }
    let slot = atomicAdd(&control[cull.offsets.y + CONTROL_MESHLET_DISPATCH], 1u);
    if slot < cull.counts.x {
        scratch[cull.offsets.x + slot] = VisibleMeshlet(index, 0u);
    }
}

// One workgroup per surviving draw; each thread walks that draw's meshlets in strides of 64.
@compute @workgroup_size(64)
fn cs_meshlet_cull(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let index = scratch[cull.offsets.x + group.x].x;
    let instance = instances[index];
    let model = objects[instance.data.x].model;
    let scale = meshlet_model_scale(model);
    let cone_test = cull.counts.y == 1u && (instance.extra.y & MESHLET_NO_CONE_CULL) == 0u;

    for (var m = lane; m < instance.data.w; m += 64u) {
        let meshlet = meshlets[instance.data.z + m];
        let center = (model * vec4<f32>(meshlet.center, 1.0)).xyz;
        let radius = meshlet.radius * scale;
        if !meshlet_in_frustum(cull.planes, vec4<f32>(center, radius)) {
            continue;
        }
        if cone_test
            && meshlet_cone_culled(
                normalize((model * vec4<f32>(meshlet.cone_axis, 0.0)).xyz),
                meshlet.cone_cutoff,
                center,
                radius,
                cull.camera.xyz,
            ) {
            continue;
        }
        if cull.counts.w == 1u && meshlet_occluded(center, radius) {
            if cull.flags.y == 1u {
                // The Occlusion view draws what the pyramid dropped, and nothing else.
                append(instance.extra.x, index, m);
                continue;
            }
            let slot = atomicAdd(&control[cull.offsets.y + CONTROL_DEFERRED], 1u);
            if cull.counts.z + slot < arrayLength(&scratch) {
                scratch[cull.counts.z + slot] = VisibleMeshlet(index, m);
            }
            // One workgroup of 64 per 64 deferred meshlets, counted as each 64th is taken.
            if slot % 64u == 0u {
                atomicAdd(&control[cull.offsets.y + CONTROL_DEFERRED_DISPATCH], 1u);
            }
            continue;
        }
        if cull.flags.y == 1u {
            continue;
        }
        append(instance.extra.x, index, m);
    }
}

// The meshlets the pyramid rejected, tested again now that it holds this frame's own depth.
@compute @workgroup_size(64)
fn cs_meshlet_deferred(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= atomicLoad(&control[cull.offsets.y + CONTROL_DEFERRED]) {
        return;
    }
    let pair = scratch[cull.counts.z + id.x];
    let instance = instances[pair.x];
    let model = objects[instance.data.x].model;
    let meshlet = meshlets[instance.data.z + pair.y];
    let center = (model * vec4<f32>(meshlet.center, 1.0)).xyz;
    let radius = meshlet.radius * meshlet_model_scale(model);
    if meshlet_occluded(center, radius) {
        atomicAdd(&control[cull.offsets.y + CONTROL_OCCLUDED], 1u);
        return;
    }
    append(instance.extra.x, pair.x, pair.y);
}

// Puts a meshlet in its bucket's block and counts it into the bucket's indirect draw. The
// block holds every meshlet the bucket's draws could contribute, so `slot` cannot run past it;
// the check is there because a write that did would corrupt another bucket's.
fn append(bucket_in_phase: u32, instance: u32, meshlet: u32) {
    let bucket = cull.flags.x + bucket_in_phase;
    let slot = atomicAdd(&draws[bucket].instance_count, 1u);
    atomicAdd(&control[cull.offsets.y + CONTROL_VISIBLE], 1u);
    let at = draws[bucket].first_visible + slot;
    if at < arrayLength(&visible) {
        visible[at] = VisibleMeshlet(instance, meshlet);
    }
}

// Whether the depth pyramid says nothing of a world-space sphere can be seen.
//
// The sphere's box is projected into a screen rectangle, the pyramid level whose texels are
// about as wide as that rectangle is read at its four corners, and the meshlet is hidden when
// the furthest depth the pyramid holds there is still nearer than the sphere's nearest point.
// A pyramid texel holds the furthest depth of everything under it, so this says: even the
// deepest thing already drawn over this rectangle is in front of the sphere, and nothing of
// the sphere can show through.
//
// Conservative everywhere it is unsure. A sphere crossing the near plane, or reaching outside
// the pyramid, counts as visible.
fn meshlet_occluded(center: vec3<f32>, radius: f32) -> bool {
    var least = vec2<f32>(1.0);
    var most = vec2<f32>(-1.0);
    var nearest = 1.0;
    for (var corner = 0u; corner < 8u; corner++) {
        let point = center
            + vec3<f32>(
                select(-radius, radius, (corner & 1u) != 0u),
                select(-radius, radius, (corner & 2u) != 0u),
                select(-radius, radius, (corner & 4u) != 0u),
            );
        let clip = cull.pyramid_view_proj * vec4<f32>(point, 1.0);
        if clip.w <= 1e-4 {
            return false;
        }
        let ndc = clip.xyz / clip.w;
        least = min(least, ndc.xy);
        most = max(most, ndc.xy);
        nearest = min(nearest, ndc.z);
    }
    if any(least < vec2<f32>(-1.0)) || any(most > vec2<f32>(1.0)) {
        return false;
    }
    // Clip space to texture space: x as it is, y flipped.
    let low = vec2<f32>(least.x, -most.y) * 0.5 + 0.5;
    let high = vec2<f32>(most.x, -least.y) * 0.5 + 0.5;
    let span = (high - low) * cull.pyramid.xy;
    let level = i32(clamp(
        ceil(log2(max(max(span.x, span.y), 1.0))),
        0.0,
        cull.pyramid.z - 1.0,
    ));
    let size = vec2<f32>(textureDimensions(depth_pyramid, level));
    var furthest = 0.0;
    for (var corner = 0u; corner < 4u; corner++) {
        let uv = vec2<f32>(
            select(low.x, high.x, (corner & 1u) != 0u),
            select(low.y, high.y, (corner & 2u) != 0u),
        );
        let texel = vec2<i32>(clamp(uv * size, vec2<f32>(0.0), size - 1.0));
        furthest = max(furthest, textureLoad(depth_pyramid, texel, level).x);
    }
    return nearest > furthest;
}
