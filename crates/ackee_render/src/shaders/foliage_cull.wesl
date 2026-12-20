// Foliage culling on the Full tier (foliage.rs): every candidate instance of a layer is tested
// against the view frustum and the layer's cull distance, and visible ones are copied into the
// block of their level of detail, whose indirect draw counts them. The Downlevel tier runs the
// same test on the CPU.
//
// Three dispatches, each reading what the one before it wrote, so that the blocks hold the visible instances in
// the order the candidates came in, every run:
//
// 1. `cs_foliage_cull`, a thread a candidate: the test, and the candidate's place among the
//    visible ones of its level in its own workgroup, and each workgroup's count per level.
// 2. `cs_foliage_scan`, one workgroup: the counts become where each workgroup's instances
//    start in each block, and the totals the draws' instance counts.
// 3. `cs_foliage_scatter`, a thread a candidate: each visible one copied to its place.
//
// Appending with an atomic counter would be one dispatch, but its order is the order the lanes
// got there, which is not the same from one run to the next. The blocks are drawn as instances,
// and instances rasterize in order: where two blades meet at exactly the same depth, which one
// shows depends on which was drawn first.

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
// A word a candidate: its level in the high half and its place among its workgroup's
// candidates of that level in the low one, or `CULLED`.
@group(0) @binding(4) var<storage, read_write> ranks: array<u32>;
// `MAX_LODS` words a workgroup of the first pass: how many of each level it kept, which the
// scan turns into where they start in the level's block.
@group(0) @binding(5) var<storage, read_write> groups: array<u32>;

// Levels of detail at most (MAX_FOLIAGE_LODS in foliage.rs), and the word a culled candidate
// ranks as.
const MAX_LODS: u32 = 4u;
const CULLED: u32 = 0xffffffffu;
// Threads a workgroup, in every pass (CULL_WORKGROUP in foliage.rs).
const WORKGROUP: u32 = 64u;

// The level of detail `instance` is drawn at, or `CULLED`.
fn level_of(instance: Instance) -> u32 {
    let scale = instance.placement.w;
    let base = instance.placement.xyz;
    // Up the way it stands: a felled tree's is over the ground it lies on.
    let q = instance.rotation;
    let up = vec3<f32>(
        2.0 * (q.x * q.y - q.w * q.z),
        1.0 - 2.0 * (q.x * q.x + q.z * q.z),
        2.0 * (q.y * q.z + q.w * q.x),
    );
    let center = base + up * (cull.bounds.y * scale);
    let radius = cull.bounds.x * scale;
    for (var p = 0u; p < 6u; p++) {
        let plane = cull.planes[p];
        if dot(plane.xyz, center) + plane.w < -radius {
            return CULLED;
        }
    }
    let distance = length(base - cull.camera.xyz);
    if distance > cull.camera.w {
        return CULLED;
    }
    var lod = cull.counts.y - 1u;
    for (var level = 0u; level < cull.counts.y; level++) {
        if distance <= cull.lods[level] {
            lod = level;
            break;
        }
    }
    return lod;
}

var<workgroup> levels: array<u32, 64>;

@compute @workgroup_size(64)
fn cs_foliage_cull(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let index = id.x;
    var lod = CULLED;
    if index < cull.counts.x {
        lod = level_of(candidates[index]);
    }
    levels[lane] = lod;
    workgroupBarrier();
    if index < cull.counts.x {
        // The lanes before this one that kept an instance of the same level.
        var before = 0u;
        for (var other = 0u; other < lane; other++) {
            before += u32(levels[other] == lod);
        }
        ranks[index] = select((lod << 16u) | before, CULLED, lod == CULLED);
    }
    if lane < MAX_LODS {
        var kept = 0u;
        for (var other = 0u; other < WORKGROUP; other++) {
            kept += u32(levels[other] == lane);
        }
        groups[group.x * MAX_LODS + lane] = kept;
    }
}

var<workgroup> kept_through: array<u32, 64>;

// One workgroup. For each level, the first pass's workgroups are split into 64 runs; each lane
// adds up its run, a scan over the lanes says where each run starts, and each lane then turns
// its run's counts into where they start. The last lane sets the level's draw.
@compute @workgroup_size(64)
fn cs_foliage_scan(@builtin(local_invocation_index) lane: u32) {
    let workgroups = (cull.counts.x + WORKGROUP - 1u) / WORKGROUP;
    let per_lane = (workgroups + WORKGROUP - 1u) / WORKGROUP;
    let begin = min(lane * per_lane, workgroups);
    let end = min(begin + per_lane, workgroups);
    for (var lod = 0u; lod < cull.counts.y; lod++) {
        var run = 0u;
        for (var g = begin; g < end; g++) {
            run += groups[g * MAX_LODS + lod];
        }
        kept_through[lane] = run;
        workgroupBarrier();
        for (var stride = 1u; stride < WORKGROUP; stride *= 2u) {
            var below = 0u;
            if lane >= stride {
                below = kept_through[lane - stride];
            }
            workgroupBarrier();
            kept_through[lane] += below;
            workgroupBarrier();
        }
        var at = kept_through[lane] - run;
        for (var g = begin; g < end; g++) {
            let kept = groups[g * MAX_LODS + lod];
            groups[g * MAX_LODS + lod] = at;
            at += kept;
        }
        if lane == WORKGROUP - 1u {
            atomicStore(&draws[lod].instance_count, min(kept_through[lane], cull.counts.z));
        }
        // The next level reuses the scan's workgroup memory.
        workgroupBarrier();
    }
}

@compute @workgroup_size(64)
fn cs_foliage_scatter(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
) {
    let index = id.x;
    if index >= cull.counts.x {
        return;
    }
    let rank = ranks[index];
    if rank == CULLED {
        return;
    }
    let lod = rank >> 16u;
    let slot = groups[group.x * MAX_LODS + lod] + (rank & 0xffffu);
    if slot < cull.counts.z {
        visible[lod * cull.counts.z + slot] = candidates[index];
    }
}
