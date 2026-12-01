// Rasterizing the small clusters by hand (virtual_software.rs).
//
// A cluster a few pixels across costs a fixed-function rasterizer far more in triangle setup
// than it pays back in pixels: a hundred triangles are set up, clipped and binned to cover
// twenty pixels between them. Past a certain size on the screen it is cheaper to walk the
// triangles in a compute shader and write the pixels directly — which is what the traversal's
// second bin is for.
//
// # Two passes, not one
//
// The obvious way needs a 64-bit atomic: pack the depth above the id, `atomicMin` the pair, and
// the lowest depth carries its own id with it. WGSL has no 64-bit atomic that wgpu 30 exposes,
// and the shapes that emulate one with two 32-bit atomics all have the same race — the thread
// that wins the depth is not necessarily the last to write the id.
//
// So it is two passes over the same triangles. The first writes the nearest depth per pixel with
// `atomicMin`. The second walks them again and writes an id only where the depth it computes is
// the depth that won, with `atomicMin` on the id itself so a tie between two clusters at exactly
// the same depth goes to the lower one — which is a rule rather than a race, and gives the same
// frame every run.
//
// # One pass, where the device has a 64-bit atomic (Phase 86e)
//
// Built with `SOFTWARE_WIDE` on a device with `SHADER_INT64_ATOMIC_MIN_MAX`, the pixel is one
// 64-bit word: the depth's complement above the id's, and `atomicMax` keeps the nearest depth
// and, on a tie, the lower id -- the same rule the two passes keep, in one pass and one walk of
// the triangles. Zero, which a cleared buffer holds, is "nothing here": a depth's complement is
// never zero, since a depth in [0, 1] is never all ones.
//
// # Depth the hardware agrees with
//
// The merged pixels go into the same visibility buffer and the same depth buffer the hardware
// bin drew into, so the depth has to be the depth the fixed-function rasterizer would have
// written. Clip-space Z is affine in screen space, so interpolating it with plain screen-space
// barycentrics — not the perspective-correct ones — is exactly what the hardware does.

import package::common::virtual_geometry::{
    Cluster, VG_PAGE_WORDS, VG_VERTEX_FLOATS, VirtualInstance, VirtualObject, VirtualPair,
    vg_local_index, vg_mirrored, vg_pack_id, vg_slot, vg_slot_has, vg_sway, vg_sway_factor
};

// What a software raster pass is told. Must match `SoftwareUniform` in virtual_software.rs.
struct VirtualSoftware {
    view_proj: mat4x4<f32>,
    // x: the bin's first entry, y: entries in it, z: the screen width, w: the screen height
    bin: vec4<u32>,
    // x: where the id words start in the shared buffer, which is one word per pixel past the
    // depths. y: pixels on the screen, zw: unused. Named for the blocks of the buffer rather
    // than its layout, because `layout` is a reserved word in WGSL.
    blocks: vec4<u32>,
    // The frame's wind, and x: this frame's sway time, y: `SWAY_AMPLITUDE` (Phase 86b).
    wind: vec4<f32>,
    wind_time: vec4<f32>,
};

@group(0) @binding(0) var<uniform> soft: VirtualSoftware;
@group(0) @binding(1) var<storage, read> vs_clusters: array<Cluster>;
@group(0) @binding(2) var<storage, read> vs_pages: array<u32>;
@group(0) @binding(3) var<storage, read> vs_page_table: array<u32>;
@group(0) @binding(4) var<storage, read> vs_instances: array<VirtualInstance>;
@group(0) @binding(5) var<storage, read> vs_objects: array<VirtualObject>;
@group(0) @binding(6) var<storage, read> vs_lists: array<VirtualPair>;
// A 64-bit word a pixel: the depth's complement, then the id's.
@if(SOFTWARE_WIDE)
@group(0) @binding(7) var<storage, read_write> vs_wide: array<atomic<u64>>;
// The depths, then the ids: one buffer, because a compute stage is only promised eight storage
// buffers and this pass wants every one of them.
@if(!SOFTWARE_WIDE)
@group(0) @binding(7) var<storage, read_write> vs_pixels: array<atomic<u32>>;

// The same buffer again, read-only, for the merge — which is a fragment stage, and a fragment
// stage may not hold a writable storage buffer. A wide word reads as its two halves, the low
// one first.
@group(1) @binding(0) var<uniform> merge: VirtualSoftware;
@if(SOFTWARE_WIDE)
@group(1) @binding(1) var<storage, read> vm_wide: array<vec2<u32>>;
@if(!SOFTWARE_WIDE)
@group(1) @binding(1) var<storage, read> vm_pixels: array<u32>;
@group(1) @binding(2) var<storage, read> vm_lists: array<VirtualPair>;

// Threads per workgroup, which is also how many triangles of a cluster are walked at once. Must
// match `SOFTWARE_WORKGROUP` in virtual_software.rs.
const VS_WORKGROUP: u32 = 64u;

// What a pixel holds where nothing has been written: the furthest depth, and no id.
const VS_EMPTY_DEPTH: u32 = 0xffffffffu;
const VS_NO_ID: u32 = 0xffffffffu;

fn vs_page_base(cluster: Cluster) -> u32 {
    return vs_page_table[cluster.page] * VG_PAGE_WORDS;
}

fn vs_position(base: u32, cluster: Cluster, local: u32) -> vec3<f32> {
    let at = base + cluster.vertex_offset + local * VG_VERTEX_FLOATS;
    return vec3<f32>(
        bitcast<f32>(vs_pages[at]),
        bitcast<f32>(vs_pages[at + 1u]),
        bitcast<f32>(vs_pages[at + 2u]),
    );
}

fn vs_triangle(base: u32, cluster: Cluster, triangle: u32) -> vec3<u32> {
    let first = triangle * 3u;
    var corners = vec3<u32>(0u);
    for (var corner = 0u; corner < 3u; corner++) {
        let at = first + corner;
        let word = vs_pages[base + cluster.triangle_offset + at / 4u];
        corners[corner] = vg_local_index(word, at);
    }
    return corners;
}

// A triangle's three corners in screen pixels, with clip-space Z kept alongside. `w` of zero
// means the triangle crosses the camera plane and is left to the hardware bin — a software
// rasterizer that clipped would be a rasterizer, and clusters this small are never that close.
struct VsTriangle {
    a: vec3<f32>,
    b: vec3<f32>,
    c: vec3<f32>,
    ok: bool,
};

fn vs_project(entry: u32, triangle: u32) -> VsTriangle {
    var out: VsTriangle;
    out.ok = false;
    let pair = vs_lists[soft.bin.x + entry];
    let cluster = vs_clusters[pair.y];
    if triangle >= cluster.triangle_count {
        return out;
    }
    let base = vs_page_base(cluster);
    let corners = vs_triangle(base, cluster, triangle);
    let instance = vs_instances[pair.x];
    let model = vs_objects[instance.data.x].model;
    // A swaying material leans as the hardware raster leans it (Phase 86b).
    let sways = vg_slot_has(instance.slots.z, vg_slot(cluster));
    let factor = vg_sway_factor(model, soft.wind, soft.wind_time.x, soft.wind_time.y);
    var screen: array<vec3<f32>, 3>;
    for (var corner = 0u; corner < 3u; corner++) {
        let position = vs_position(base, cluster, corners[corner]);
        var clip = soft.view_proj * model * vec4<f32>(position, 1.0);
        if sways {
            let placed = model * vec4<f32>(position, 1.0);
            clip = soft.view_proj * vec4<f32>(vg_sway(model, placed.xyz, soft.wind, factor), placed.w);
        }
        if clip.w <= 1e-6 {
            return out;
        }
        let ndc = clip.xyz / clip.w;
        screen[corner] = vec3<f32>(
            (ndc.x * 0.5 + 0.5) * f32(soft.bin.z),
            (0.5 - ndc.y * 0.5) * f32(soft.bin.w),
            ndc.z,
        );
    }
    out.a = screen[0];
    out.b = screen[1];
    out.c = screen[2];
    // A model matrix that mirrors the mesh winds its triangles the other way: taken the other
    // way round, the back-face test below keeps the faces the hardware bin keeps.
    if vg_mirrored(model) {
        out.b = screen[2];
        out.c = screen[1];
    }
    out.ok = true;
    return out;
}

// The id a pixel holds: the bin entry and the triangle within its cluster, one higher so zero
// can mean "nothing". The instance and the cluster come back through the bin, which is what
// makes one word enough for two copies of the same statue.
fn vs_pack(entry: u32, triangle: u32) -> u32 {
    return ((entry + 1u) << 7u) | (triangle & 0x7fu);
}

// Walks one triangle's pixels. `write_id` is the second pass: the first only lowers the depth.
fn vs_raster(entry: u32, triangle: u32, write_id: bool) {
    let projected = vs_project(entry, triangle);
    if !projected.ok {
        return;
    }
    let a = projected.a;
    let b = projected.b;
    let c = projected.c;
    let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
    // Back faces are dropped, as the hardware bin drops them, and a triangle with no area
    // covers no pixel centre. A front face's area comes out *negative* here: the screen has y
    // downwards, which flips the winding the projection produced. The sign is not a convention
    // to reason about but one to check — the hardware bin draws the same clusters, and the two
    // pictures only agree this way round.
    if area >= -1e-9 {
        return;
    }
    let low = vec2<i32>(floor(min(min(a.xy, b.xy), c.xy)));
    let high = vec2<i32>(ceil(max(max(a.xy, b.xy), c.xy)));
    let width = i32(soft.bin.z);
    let height = i32(soft.bin.w);
    let x0 = max(low.x, 0);
    let y0 = max(low.y, 0);
    let x1 = min(high.x, width - 1);
    let y1 = min(high.y, height - 1);
    for (var y = y0; y <= y1; y++) {
        for (var x = x0; x <= x1; x++) {
            let p = vec2<f32>(f32(x) + 0.5, f32(y) + 0.5);
            let w0 = ((b.x - p.x) * (c.y - p.y) - (c.x - p.x) * (b.y - p.y)) / area;
            let w1 = ((c.x - p.x) * (a.y - p.y) - (a.x - p.x) * (c.y - p.y)) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            // Clip-space Z is affine in screen space, so plain barycentrics give exactly the
            // depth the fixed-function rasterizer writes.
            let depth = w0 * a.z + w1 * b.z + w2 * c.z;
            if depth < 0.0 || depth > 1.0 {
                continue;
            }
            let bits = bitcast<u32>(depth);
            let pixel = u32(y) * soft.bin.z + u32(x);
            // The nearest depth wins, and of two at one depth the lower id: the complements
            // turn both into "the larger word wins".
            @if(SOFTWARE_WIDE)
            let word = (u64(~bits) << 32u) | u64(~vs_pack(entry, triangle));
            @if(SOFTWARE_WIDE)
            atomicMax(&vs_wide[pixel], word);
            @if(!SOFTWARE_WIDE)
            if !write_id {
                atomicMin(&vs_pixels[pixel], bits);
                continue;
            }
            // Only the triangles that won the depth write an id, and a tie goes to the lower
            // id — a rule rather than a race, so the frame is the same every run.
            @if(!SOFTWARE_WIDE)
            if atomicLoad(&vs_pixels[pixel]) == bits {
                atomicMin(&vs_pixels[soft.blocks.x + pixel], vs_pack(entry, triangle));
            }
        }
    }
}

// The one pass: every triangle of every cluster in the bin, a workgroup a cluster. The buffer
// was cleared to zero by a copy-engine clear before it.
@if(SOFTWARE_WIDE)
@compute @workgroup_size(VS_WORKGROUP)
fn cs_vg_soft_wide(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
) {
    if group.x >= soft.bin.y {
        return;
    }
    for (var triangle = local.x; triangle < 128u; triangle += VS_WORKGROUP) {
        vs_raster(group.x, triangle, true);
    }
}
@if(!SOFTWARE_WIDE)
@compute @workgroup_size(VS_WORKGROUP)
fn cs_vg_soft_clear(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= soft.blocks.y {
        return;
    }
    atomicStore(&vs_pixels[id.x], VS_EMPTY_DEPTH);
    atomicStore(&vs_pixels[soft.blocks.x + id.x], VS_NO_ID);
}

@if(!SOFTWARE_WIDE)
@compute @workgroup_size(VS_WORKGROUP)
fn cs_vg_soft_depth(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
) {
    if group.x >= soft.bin.y {
        return;
    }
    // One workgroup per cluster, a thread per triangle, walked in strides so a cluster of
    // a hundred triangles is two passes of sixty-four rather than a hundred workgroups.
    for (var triangle = local.x; triangle < 128u; triangle += VS_WORKGROUP) {
        vs_raster(group.x, triangle, false);
    }
}

@if(!SOFTWARE_WIDE)
@compute @workgroup_size(VS_WORKGROUP)
fn cs_vg_soft_id(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
) {
    if group.x >= soft.bin.y {
        return;
    }
    for (var triangle = local.x; triangle < 128u; triangle += VS_WORKGROUP) {
        vs_raster(group.x, triangle, true);
    }
}

// ----- the merge ---------------------------------------------------------------------------

// A full-screen triangle that writes the software pixels into the visibility buffer, with
// `frag_depth` so the depth test decides between them and whatever the hardware bin drew.

@vertex
fn vs_vg_merge(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

struct MergeOut {
    @location(0) seen: vec2<u32>,
    @builtin(frag_depth) depth: f32,
};

@fragment
fn fs_vg_merge(@builtin(position) position: vec4<f32>) -> MergeOut {
    let pixel = u32(position.y) * merge.bin.z + u32(position.x);
    @if(SOFTWARE_WIDE)
    let word = vm_wide[pixel];
    @if(SOFTWARE_WIDE)
    if word.y == 0u {
        discard;
    }
    @if(SOFTWARE_WIDE)
    let id = ~word.x;
    @if(SOFTWARE_WIDE)
    let depth_bits = ~word.y;
    @if(!SOFTWARE_WIDE)
    let id = vm_pixels[merge.blocks.x + pixel];
    @if(!SOFTWARE_WIDE)
    if id == VS_NO_ID {
        discard;
    }
    @if(!SOFTWARE_WIDE)
    let depth_bits = vm_pixels[pixel];
    let entry = (id >> 7u) - 1u;
    let pair = vm_lists[merge.bin.x + entry];
    var out: MergeOut;
    out.seen = vec2<u32>(vg_pack_id(pair.y, id & 0x7fu), pair.x);
    out.depth = bitcast<f32>(depth_bits);
    return out;
}
