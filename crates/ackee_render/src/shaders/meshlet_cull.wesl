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
// 4. `cs_meshlet_compact`, after each of the two passes that keep meshlets: one workgroup per
//    bucket, writing what they kept into the bucket's block of the visible list.
//
// Kept meshlets are marked rather than appended. An append takes the next slot of the block as
// the lanes happen to reach it, which differs from run to run, and the order of a bucket's
// meshlets is the order its one instanced draw rasterizes them in: where two of them meet at
// exactly the same depth — the corner of two walls, a coplanar top — which one shows depends
// on which came first. So the passes above only set a bit in the meshlet's own place in its
// bucket (the draw's place in the bucket, `extra.z`, plus the meshlet), and the compaction
// writes the marked ones out in draw order and then meshlet order, the same every run.
//
// Splitting the first two is what keeps the work proportional to what is on screen: a warehouse
// of twenty thousand crates is twenty thousand threads in the first pass, and meshlet threads
// only for the draws that survived it. Splitting the last one off is what keeps the occlusion
// test from dropping something that was hidden a frame ago and is not hidden now — the case a
// single-phase test gets wrong, and the one a camera turning a corner meets every frame.
//
// A meshlet reaches a bucket through exactly one of the two paths, so nothing is drawn twice.

import package::common::meshlet::{
    MESHLET_NO_CONE_CULL, MESHLET_SUN_ONLY, Meshlet, MeshletInstance, VisibleMeshlet,
    meshlet_cone_culled, meshlet_in_frustum, meshlet_local_camera, meshlet_mirrored,
    meshlet_model_scale, meshlet_world_sphere
};

struct MeshletObject {
    model: mat4x4<f32>,
    normal_matrix: mat4x4<f32>,
};

struct MeshletCull {
    // Inward-facing frustum planes with unit normals: dot(xyz, point) + w is a distance, and
    // >= 0 inside.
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
    // pyramid culled and drop what it did not, which is the Occlusion debug view. z: the widest
    // row the mesh-shader path's grid is laid out in. w: 1 in the camera's view, which leaves
    // out the draws flagged `MESHLET_SUN_ONLY`.
    flags: vec4<u32>,
    // Where this view's own blocks start, since every view culls the same draws into one set
    // of buffers. x: its surviving draws in the scratch buffer. y: its control words. z: where
    // the marks start in the control buffer, which are every view's and come after every
    // view's control words. w: 1 where the cascade's receivers below cull too.
    offsets: vec4<u32>,
    // What the pyramid's depths were rendered with: the previous frame's view-projection in
    // the second pass, this frame's in the third.
    pyramid_view_proj: mat4x4<f32>,
    // A cascade's receivers, where `offsets.w` is 1 (`CascadeReceivers` in shadows.rs): the
    // slice the camera reads this cascade for, as inward planes with their margin. A draw whose
    // sphere, swept along the light (`sweep.xyz`) down to the lowest surface in view
    // (`sweep.w`), stays outside it casts onto nothing the cascade shades.
    receivers: array<vec4<f32>, 6>,
    sweep: vec4<f32>,
    // The compaction's (`cs_compact_*`): x where its words start in the control buffer (a
    // count per chunk of `COMPACT_BITS` marks, made a prefix by the scan, then a base per
    // bucket), y the chunks, z the buckets, w the marks this view and phase have (its meshlets).
    compact: vec4<u32>,
    // x: the words from one draw's `MeshletDrawInfo` to the next, yzw: unused
    draw_info: vec4<u32>,
};

// `CascadeReceivers::reached_by` in shadows.rs, the same arithmetic.
fn shadow_reaches_receivers(sphere: vec4<f32>) -> bool {
    let descent = -cull.sweep.y;
    if descent < 0.05 {
        return true;
    }
    let drop = max(sphere.y + sphere.w - cull.sweep.w, 0.0);
    let end = sphere.xyz + cull.sweep.xyz * (drop / descent);
    var reaches = true;
    for (var p = 0u; p < 6u; p++) {
        let plane = cull.receivers[p];
        let near = max(dot(plane.xyz, sphere.xyz), dot(plane.xyz, end)) + plane.w;
        reaches = reaches && near >= -sphere.w;
    }
    return reaches;
}

// One bucket's indirect draw. wgpu reads the first four words as `DrawIndirectArgs`; the rest
// is this shader's own, which is why the array is strided at 32 bytes and each bucket's draw is
// issued at its own offset.
// One bucket's indirect draw. wgpu reads the first four words as `DrawIndirectArgs`; the rest
// is this shader's own, which is why the array is strided at 32 bytes and each bucket's draw is
// issued at its own offset. The mesh-shader path draws the same meshlets from a dispatch of its
// own, whose workgroup count is `instance_count` copied out between passes.
struct MeshletDraw {
    vertex_count: u32,
    instance_count: atomic<u32>,
    first_vertex: u32,
    first_instance: u32,
    // Where this bucket's block of the visible list starts. Every bucket's meshlet total is
    // known when the frame is recorded, so the blocks are exact rather than a shared pool.
    first_visible: u32,
    // The bucket's draws, which are a run of `instances`: the first of them and how many —
    // what the compaction walks. Three scalars rather than a `vec3<u32>`: a vec3 is
    // sixteen-byte aligned, which would push the struct to forty-eight bytes and leave the
    // shader striding past what the CPU wrote. `DrawArgs` in meshlets.rs is thirty-two.
    bucket_first_instance: u32,
    bucket_instances: u32,
    pad: u32,
};

// Each view has nine of these, at `cull.offsets.y`. Word 0 to 2: the meshlet pass's indirect
// dispatch (x is the surviving draw count, y and z are 1). Word 3 to 5: the deferred pass's, x
// being its thread count in workgroups. Word 6: deferred meshlets, which is also the atomic the
// third pass walks. Word 7: visible meshlets, word 8: meshlets the pyramid dropped — the last
// two for `RenderStats`, read back a frame late. After every view's words come the marks
// (`cull.offsets.z`), a bit for each slot of the visible list. They share this buffer because
// the pass already binds the eight storage buffers the Full tier promises.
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
// The per-draw uniforms (`MeshletDrawInfo`), whose second vector is the mesh-shader path's
// draw for each bucket and phase: a workgroup per meshlet kept, laid out in rows of at most
// `cull.flags.z` because a bucket can keep more than one dimension of a dispatch may count, and
// the count itself for the last row's tail. Written here rather than copied out of `draws`
// afterwards, because every view needs its own and a copy per bucket per view is five hundred
// commands a frame.
@group(0) @binding(8) var<storage, read_write> tasks: array<atomic<u32>>;
@group(0) @binding(9) var depth_pyramid: texture_2d<f32>;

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
    if cull.flags.w == 1u && (instance.extra.y & MESHLET_SUN_ONLY) != 0u {
        return;
    }
    let model = objects[instance.data.x].model;
    let sphere = meshlet_world_sphere(model, instance.bounds_min.xyz, instance.bounds_max.xyz);
    if !meshlet_in_frustum(cull.planes, sphere) {
        return;
    }
    if cull.offsets.w == 1u && !shadow_reaches_receivers(sphere) {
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
    let cone_test = cull.counts.y == 1u
        && (instance.extra.y & MESHLET_NO_CONE_CULL) == 0u
        && !meshlet_mirrored(model);
    // The cones are tested where they were cooked, in the mesh's own space.
    let local_camera =
        meshlet_local_camera(model, objects[instance.data.x].normal_matrix, cull.camera.xyz);

    for (var m = lane; m < instance.data.w; m += 64u) {
        let meshlet = meshlets[instance.data.z + m];
        let center = (model * vec4<f32>(meshlet.center, 1.0)).xyz;
        let radius = meshlet.radius * scale;
        if !meshlet_in_frustum(cull.planes, vec4<f32>(center, radius)) {
            continue;
        }
        if cone_test
            && meshlet_cone_culled(
                meshlet.cone_axis,
                meshlet.cone_cutoff,
                meshlet.center,
                meshlet.radius,
                local_camera,
            ) {
            continue;
        }
        if cull.counts.w == 1u && meshlet_occluded(center, radius) {
            if cull.flags.y == 1u {
                // The Occlusion view draws what the pyramid dropped, and nothing else.
                append(instance.extra.x, instance.extra.z + m);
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
        append(instance.extra.x, instance.extra.z + m);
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
    append(instance.extra.x, instance.extra.z + pair.y);
}

// Marks a meshlet kept, at `slot`: its place among every meshlet the bucket's draws could
// contribute, which is what the bucket's block holds, so it cannot run past the block. The
// check is there because a mark that did would land in another bucket's, or past the marks.
fn append(bucket_in_phase: u32, slot: u32) {
    let bucket = cull.flags.x + bucket_in_phase;
    atomicAdd(&control[cull.offsets.y + CONTROL_VISIBLE], 1u);
    let bit = draws[bucket].first_visible + slot;
    let word = cull.offsets.z + bit / 32u;
    if word < arrayLength(&control) {
        atomicOr(&control[word], 1u << (bit % 32u));
    }
}

// The marks set in the word holding `bit`, from `bit` up to `end` or the word's own end.
fn marks_from(bit: u32, end: u32) -> u32 {
    let offset = bit % 32u;
    let take = min(32u - offset, end - bit);
    let run = select((1u << take) - 1u, 0xffffffffu, take == 32u) << offset;
    let word = cull.offsets.z + bit / 32u;
    if word >= arrayLength(&control) {
        return 0u;
    }
    return atomicLoad(&control[word]) & run;
}

// The compaction: what the passes above marked, written out in the frame's order -- draw by
// draw, meshlet by meshlet -- into each bucket's block, and the buckets' counts set. A view's
// and phase's marks are one run of bits (every bucket's block after the one before, the run
// starting on a word), so it is a stream compaction over that run in three passes, each spread
// over chunks of `COMPACT_BITS` marks: what each chunk kept, a scan of those and each bucket's
// base, and each chunk writing its own out. Nothing depends on which lane got anywhere first.
const COMPACT_BITS: u32 = 2048u;

var<workgroup> word_kept: array<u32, 64>;
var<workgroup> run_total: u32;

// The marks of word `w` of this view's and phase's run, cut to the run.
fn run_word(w: u32) -> u32 {
    let bit = w * 32u;
    if bit >= cull.compact.w {
        return 0u;
    }
    let word = cull.offsets.z + draws[cull.flags.x].first_visible / 32u + w;
    if word >= arrayLength(&control) {
        return 0u;
    }
    var marks = atomicLoad(&control[word]);
    let left = cull.compact.w - bit;
    if left < 32u {
        marks &= (1u << left) - 1u;
    }
    return marks;
}

// Where bucket `b`'s block starts in the run.
fn bucket_start(b: u32) -> u32 {
    return draws[cull.flags.x + b].first_visible - draws[cull.flags.x].first_visible;
}

// What the 64 lanes' `word_kept` sums to below each lane, in place (an exclusive scan).
fn scan_word_kept(lane: u32) {
    let own = word_kept[lane];
    workgroupBarrier();
    for (var stride = 1u; stride < 64u; stride *= 2u) {
        var below = 0u;
        if lane >= stride {
            below = word_kept[lane - stride];
        }
        workgroupBarrier();
        word_kept[lane] += below;
        workgroupBarrier();
    }
    word_kept[lane] -= own;
    workgroupBarrier();
}

// One workgroup per chunk: how many of its marks are set.
@compute @workgroup_size(64)
fn cs_compact_count(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    word_kept[lane] = countOneBits(run_word(group.x * 64u + lane));
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride /= 2u) {
        if lane < stride {
            word_kept[lane] += word_kept[lane + stride];
        }
        workgroupBarrier();
    }
    if lane == 0u {
        atomicStore(&control[cull.compact.x + group.x], word_kept[0]);
    }
}

// One workgroup: the chunks' counts made a running sum, then each bucket's base -- the kept
// marks before its block -- and its count, which is what its draw is issued with.
@compute @workgroup_size(64)
fn cs_compact_scan(@builtin(local_invocation_index) lane: u32) {
    let chunks = cull.compact.y;
    if lane == 0u {
        var sum = 0u;
        for (var c = 0u; c < chunks; c++) {
            let kept = atomicLoad(&control[cull.compact.x + c]);
            atomicStore(&control[cull.compact.x + c], sum);
            sum += kept;
        }
        run_total = sum;
    }
    storageBarrier();
    workgroupBarrier();
    let buckets = cull.compact.z;
    let total = run_total;
    for (var b = lane; b < buckets; b += 64u) {
        let at = bucket_start(b);
        var base = total;
        if at < cull.compact.w {
            let chunk = at / COMPACT_BITS;
            base = atomicLoad(&control[cull.compact.x + chunk]);
            for (var w = chunk * 64u; w < at / 32u; w++) {
                base += countOneBits(run_word(w));
            }
            let part = at % 32u;
            if part > 0u {
                base += countOneBits(run_word(at / 32u) & ((1u << part) - 1u));
            }
        }
        atomicStore(&control[cull.compact.x + chunks + b], base);
    }
    storageBarrier();
    workgroupBarrier();
    for (var b = lane; b < buckets; b += 64u) {
        let base = atomicLoad(&control[cull.compact.x + chunks + b]);
        var next = total;
        if b + 1u < buckets {
            next = atomicLoad(&control[cull.compact.x + chunks + b + 1u]);
        }
        let entry = cull.flags.x + b;
        let kept = next - base;
        atomicStore(&draws[entry].instance_count, kept);
        let grid = entry * cull.draw_info.x + 4u;
        let width = max(min(kept, cull.flags.z), 1u);
        atomicStore(&tasks[grid], min(kept, cull.flags.z));
        atomicStore(&tasks[grid + 1u], max((kept + width - 1u) / width, 1u));
        atomicStore(&tasks[grid + 3u], kept);
    }
}

// The bucket a run's mark `q` falls in: the last whose block starts at or before it.
fn bucket_of(q: u32) -> u32 {
    var low = 0u;
    var high = cull.compact.z;
    while high - low > 1u {
        let mid = (low + high) / 2u;
        if bucket_start(mid) <= q {
            low = mid;
        } else {
            high = mid;
        }
    }
    return low;
}

// The draw of bucket `b` whose meshlets hold the block's slot `slot`: the last whose first slot
// is at or before it.
fn instance_of(b: u32, slot: u32) -> u32 {
    let entry = cull.flags.x + b;
    var low = draws[entry].bucket_first_instance;
    var high = low + draws[entry].bucket_instances;
    while high - low > 1u {
        let mid = (low + high) / 2u;
        if instances[mid].extra.z <= slot {
            low = mid;
        } else {
            high = mid;
        }
    }
    return low;
}

// One workgroup per chunk, a lane per word: each kept mark written to its bucket's block, at
// its place among the bucket's kept marks.
@compute @workgroup_size(64)
fn cs_compact_write(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let w = group.x * 64u + lane;
    var marks = run_word(w);
    word_kept[lane] = countOneBits(marks);
    scan_word_kept(lane);
    var kept = atomicLoad(&control[cull.compact.x + group.x]) + word_kept[lane];
    var bucket = 0xffffffffu;
    var base = 0u;
    var start = 0u;
    var instance = 0u;
    while marks != 0u {
        let q = w * 32u + firstTrailingBit(marks);
        marks &= marks - 1u;
        // Most of a word's marks are one draw's: the bucket and the draw are looked up again
        // only where a mark has left the last one's.
        if bucket == 0xffffffffu
            || (bucket + 1u < cull.compact.z && q >= bucket_start(bucket + 1u)) {
            bucket = bucket_of(q);
            base = atomicLoad(&control[cull.compact.x + cull.compact.y + bucket]);
            start = bucket_start(bucket);
            instance = instance_of(bucket, q - start);
        }
        let slot = q - start;
        if slot >= instances[instance].extra.z + instances[instance].data.w {
            instance = instance_of(bucket, slot);
        }
        let at = draws[cull.flags.x + bucket].first_visible + kept - base;
        if at < arrayLength(&visible) {
            visible[at] = VisibleMeshlet(instance, slot - instances[instance].extra.z);
        }
        kept += 1u;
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
