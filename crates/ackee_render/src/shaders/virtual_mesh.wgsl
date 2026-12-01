// Virtual geometry's raster through a mesh shader, where the device has one
// (virtual_raster.rs).
//
// `virtual_raster.wgsl` draws a bin as one indirect draw of a fixed 124 triangles an instance,
// folding away the triangles a cluster has not got, and fetches every corner of every triangle
// in a vertex shader: 372 vertex invocations a cluster however few triangles it holds, and a
// vertex shared by six triangles fetched and transformed six times. This draws the same bin with
// one mesh workgroup a cluster, which places each of the cluster's vertices once (64 at most,
// one a lane) and emits exactly its triangles. Phase 17's meshlet path made the same change and
// measured the shadow cascades four times cheaper for it.
//
// It writes the same visibility buffer, and means to write the same bits: a vertex is fetched by
// the same `vg_vertex` out of the same page and placed by the same product of the same matrices,
// so the rasterizer is handed the same positions in the same winding and resolves the same ties.
//
// The ids are the vertex path's too. The packed cluster and triangle names a triangle, so it
// rides as the triangle's `primitive_index`, which a mesh shader writes and the fragment stage
// reads back as it was written; the instance and the appearance coverage are the whole
// cluster's, so they ride on its vertices, flat. Not as `@per_primitive` locations: naga 30
// writes those for HLSL as `LOCn : primitive`, which DXC reads as a second semantic named
// `primitive` and refuses as soon as there are two ("Semantic 'primitive' overlap at 0").
// A builtin has no such trouble on either backend.
//
// The grid is two-dimensional. A bin can hold far more clusters than one dimension of a mesh
// dispatch may count (65,535 on D3D12, and wgpu's floor is 1,024), so `cs_vg_mesh_args` lays a
// bin's count out as rows of `width` workgroups and the last row's tail emits nothing.
//
// The task (amplification) variant is measured rather than assumed: a task workgroup takes 64 of
// the bin's clusters and launches a mesh workgroup for each. It never decides visibility — the
// traversal has done that, for every view, and a task shader that culled on its own would starve
// the depth pyramid the traversal's occlusion test reads, which is what Phase 17's did. It
// measures slower than no task stage, which is why `Auto` never takes it; ADR 0036 records the
// numbers.

enable wgpu_mesh_shader;
enable primitive_index;

#include "common/material.wgsl"
#include "common/lighting.wgsl"
#include "common/forward_shading.wgsl"
#include "common/virtual_geometry.wgsl"
#include "common/virtual_raster.wgsl"

// Two records per bin, the mesh path's and then the task path's: x, y and z are the workgroup
// grid an indirect draw launches, and w is the clusters the bin holds. `cs_vg_mesh_args` writes
// them; a raster pass finds its bin's pair at `vg_raster.bin.z`.
@group(3) @binding(9) var<storage, read> vg_mesh_args: array<vec4<u32>>;

// Lanes a workgroup has: a cluster's vertices are at most this many, one a lane, and its
// triangles (MAX_CLUSTER_TRIANGLES, 124) two rounds of it.
const VG_MESH_LANES: u32 = 64u;

// The bin slot a mesh workgroup draws: rows of the grid's width.
fn vg_mesh_slot(group: vec3<u32>) -> u32 {
    let args = vg_mesh_args[vg_raster.bin.z * 2u];
    return group.y * args.x + group.x;
}

// Clusters the bin holds, which the last row's tail is past.
fn vg_mesh_count() -> u32 {
    return vg_mesh_args[vg_raster.bin.z * 2u].w;
}

// ----- the camera's raster ---------------------------------------------------------------------

// What `RasterOut` carries in the vertex path: the instance and the appearance coverage with
// the frame's dither phase, flat on every vertex of the cluster ...
struct VgMeshVertex {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) instance: u32,
    @location(1) @interpolate(flat) coverage: vec2<f32>,
};

// ... and the packed cluster and triangle on the triangle.
struct VgMeshPrimitive {
    @builtin(triangle_indices) indices: vec3<u32>,
    @builtin(primitive_index) id: u32,
};

struct VgMeshOutput {
    @builtin(vertex_count) vertex_count: u32,
    @builtin(vertices) vertices: array<VgMeshVertex, 64>,
    @builtin(primitive_count) primitive_count: u32,
    @builtin(primitives) primitives: array<VgMeshPrimitive, 124>,
};

var<workgroup> vg_mesh_out: VgMeshOutput;

// Emits one cluster: `pair` is the bin's entry, `clip` the matrix its vertices are placed with
// (the view's times the model's, as the vertex path multiplies them), `coverage` what its
// triangles carry, and `live` whether the workgroup has a cluster at all. Every lane calls it
// with the same arguments, so the counts are written in uniform control flow.
//
// A swaying material's vertices are leant by the wind one at a time (Phase 86b), with
// `view_proj` and `object`; everything else is placed by `clip` as it always was.
fn vg_mesh_emit(
    pair: VirtualPair,
    clip: mat4x4<f32>,
    view_proj: mat4x4<f32>,
    object: VirtualObject,
    coverage: vec2<f32>,
    live: bool,
    lane: u32,
) {
    let cluster = vg_clusters[pair.y];
    let vertices = select(0u, cluster.vertex_count, live);
    let triangles = select(0u, cluster.triangle_count, live);
    vg_mesh_out.vertex_count = vertices;
    vg_mesh_out.primitive_count = triangles;
    let base = vg_page_base(cluster);
    let sways = vg_sways(vg_instances[pair.x], cluster);
    if lane < vertices {
        let v = vg_vertex(base, cluster, lane);
        var placed = clip * vec4<f32>(v.position, 1.0);
        if sways {
            placed = view_proj * vg_world(object, true, v.position, vg_raster.wind_time.x);
        }
        vg_mesh_out.vertices[lane].clip_position = placed;
        vg_mesh_out.vertices[lane].instance = pair.x;
        vg_mesh_out.vertices[lane].coverage = coverage;
    }
    for (var t = lane; t < triangles; t += VG_MESH_LANES) {
        vg_mesh_out.primitives[t].indices = vg_triangle_placed(base, cluster, t, object.model);
        vg_mesh_out.primitives[t].id = vg_pack_id(pair.y, t);
    }
}

@mesh(vg_mesh_out) @workgroup_size(64)
fn ms_vg_raster(
    @builtin(workgroup_id) group: vec3<u32>,
    // Not `@builtin(local_invocation_index)`, which naga 30's HLSL writer declares twice in the
    // wrapper it gives DXC: see `ms_meshlet` in meshlet_mesh.wgsl. A one-dimensional workgroup's
    // `.x` is the same value.
    @builtin(local_invocation_id) local_id: vec3<u32>,
) {
    let slot = vg_mesh_slot(group);
    let live = slot < vg_mesh_count();
    // A dispatch never launches a workgroup for an empty bin, so slot 0 is there to read
    // whenever a workgroup past the end is.
    let pair = vg_lists[vg_raster.bin.x + select(0u, slot, live)];
    let object = vg_objects[vg_instances[pair.x].data.x];
    vg_mesh_emit(
        pair,
        frame.view_proj * object.model,
        frame.view_proj,
        object,
        vg_object_coverage(object) + vec2<f32>(0.0, f32(frame.debug.y)),
        live,
        local_id.x,
    );
}

// What the fragment stage reads of a triangle: no interpolated anything, as in the vertex path.
struct VgMeshFragment {
    @builtin(position) clip_position: vec4<f32>,
    @builtin(primitive_index) id: u32,
    @location(0) @interpolate(flat) instance: u32,
    @location(1) @interpolate(flat) coverage: vec2<f32>,
};

@fragment
fn fs_vg_mesh_raster(in: VgMeshFragment) -> @location(0) vec2<u32> {
    return vec2<u32>(in.id, in.instance);
}

// `fs_vg_raster_dithered`, for a frame with a virtual model under an appearance override's
// opacity.
@fragment
fn fs_vg_mesh_raster_dithered(in: VgMeshFragment) -> @location(0) vec2<u32> {
    if in.coverage.x > 0.0
        && !coverage_keeps(ordered_dither(in.clip_position.xy), 1.0, in.coverage, 0.0) {
        discard;
    }
    return vec2<u32>(in.id, in.instance);
}

// ----- the shadow cascades ---------------------------------------------------------------------

// Depth only: the cascade's pipelines have no fragment stage unless they dither, and no frame
// uniform (the cascade's matrix is `vg_raster.view_proj`, as in `vs_vg_shadow`).

struct VgShadowVertex {
    @builtin(position) clip_position: vec4<f32>,
};

struct VgShadowPrimitive {
    @builtin(triangle_indices) indices: vec3<u32>,
};

struct VgShadowOutput {
    @builtin(vertex_count) vertex_count: u32,
    @builtin(vertices) vertices: array<VgShadowVertex, 64>,
    @builtin(primitive_count) primitive_count: u32,
    @builtin(primitives) primitives: array<VgShadowPrimitive, 124>,
};

var<workgroup> vg_shadow_out: VgShadowOutput;

fn vg_shadow_emit(pair: VirtualPair, object: VirtualObject, live: bool, lane: u32) {
    let cluster = vg_clusters[pair.y];
    let vertices = select(0u, cluster.vertex_count, live);
    let triangles = select(0u, cluster.triangle_count, live);
    vg_shadow_out.vertex_count = vertices;
    vg_shadow_out.primitive_count = triangles;
    let base = vg_page_base(cluster);
    let sways = vg_sways(vg_instances[pair.x], cluster);
    let clip = vg_raster.view_proj * object.model;
    if lane < vertices {
        let v = vg_vertex(base, cluster, lane);
        var placed = clip * vec4<f32>(v.position, 1.0);
        if sways {
            placed = vg_raster.view_proj * vg_world(object, true, v.position, vg_raster.wind_time.x);
        }
        vg_shadow_out.vertices[lane].clip_position = placed;
    }
    for (var t = lane; t < triangles; t += VG_MESH_LANES) {
        vg_shadow_out.primitives[t].indices = vg_triangle(base, cluster, t);
    }
}

@mesh(vg_shadow_out) @workgroup_size(64)
fn ms_vg_shadow(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
) {
    let slot = vg_mesh_slot(group);
    let live = slot < vg_mesh_count();
    let pair = vg_lists[vg_raster.bin.x + select(0u, slot, live)];
    let object = vg_objects[vg_instances[pair.x].data.x];
    vg_shadow_emit(pair, object, live, local_id.x);
}

// The cascade of a frame with a virtual model under an appearance override's opacity: the
// coverage rides flat on the vertices to a fragment stage that keeps the override's share of
// texels.
struct VgShadowDitheredVertex {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) coverage: vec2<f32>,
};

struct VgShadowDitheredOutput {
    @builtin(vertex_count) vertex_count: u32,
    @builtin(vertices) vertices: array<VgShadowDitheredVertex, 64>,
    @builtin(primitive_count) primitive_count: u32,
    @builtin(primitives) primitives: array<VgShadowPrimitive, 124>,
};

var<workgroup> vg_shadow_dithered_out: VgShadowDitheredOutput;

@mesh(vg_shadow_dithered_out) @workgroup_size(64)
fn ms_vg_shadow_dithered(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
) {
    let lane = local_id.x;
    let slot = vg_mesh_slot(group);
    let live = slot < vg_mesh_count();
    let pair = vg_lists[vg_raster.bin.x + select(0u, slot, live)];
    let object = vg_objects[vg_instances[pair.x].data.x];
    let cluster = vg_clusters[pair.y];
    let vertices = select(0u, cluster.vertex_count, live);
    let triangles = select(0u, cluster.triangle_count, live);
    vg_shadow_dithered_out.vertex_count = vertices;
    vg_shadow_dithered_out.primitive_count = triangles;
    let base = vg_page_base(cluster);
    let sways = vg_sways(vg_instances[pair.x], cluster);
    if lane < vertices {
        let v = vg_vertex(base, cluster, lane);
        vg_shadow_dithered_out.vertices[lane].clip_position = vg_clip(
            vg_raster.view_proj,
            object,
            sways,
            v.position,
            vg_raster.wind_time.x,
        );
        vg_shadow_dithered_out.vertices[lane].coverage = vg_object_coverage(object);
    }
    for (var t = lane; t < triangles; t += VG_MESH_LANES) {
        vg_shadow_dithered_out.primitives[t].indices = vg_triangle(base, cluster, t);
    }
}

struct VgShadowFragment {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) coverage: vec2<f32>,
};

@fragment
fn fs_vg_mesh_shadow_dithered(in: VgShadowFragment) {
    if in.coverage.x > 0.0
        && !coverage_keeps(ordered_dither(in.clip_position.xy), 1.0, in.coverage, 0.0) {
        discard;
    }
}

// ----- the material bin (Phase 86a) ------------------------------------------------------------

// A cut-out or two-sided material's clusters, a bucket at a time as `vs_vg_raster_material`
// draws them, with a mesh workgroup a cluster: a workgroup whose cluster is another bucket's
// emits nothing. The vertices carry what the coverage test reads.

struct VgMaterialVertex {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) instance: u32,
    @location(1) @interpolate(flat) coverage: vec2<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) world_position: vec3<f32>,
};

struct VgMaterialOutput {
    @builtin(vertex_count) vertex_count: u32,
    @builtin(vertices) vertices: array<VgMaterialVertex, 64>,
    @builtin(primitive_count) primitive_count: u32,
    @builtin(primitives) primitives: array<VgMeshPrimitive, 124>,
};

var<workgroup> vg_material_out: VgMaterialOutput;

// Emits one material-bin cluster, placed by `view_proj`, if it is this pass's bucket's.
fn vg_material_emit(group: vec3<u32>, lane: u32, view_proj: mat4x4<f32>, phase: f32) {
    let slot = vg_mesh_slot(group);
    let in_bin = slot < vg_mesh_count();
    let pair = vg_lists[vg_raster.bin.x + select(0u, slot, in_bin)];
    let instance = vg_instances[pair.x];
    let cluster = vg_clusters[pair.y];
    let material_slot = vg_slot(cluster);
    let live = in_bin && vg_bucket(instance, material_slot) == vg_raster.bin.w;
    let object = vg_objects[instance.data.x];
    let vertices = select(0u, cluster.vertex_count, live);
    let triangles = select(0u, cluster.triangle_count, live);
    vg_material_out.vertex_count = vertices;
    vg_material_out.primitive_count = triangles;
    let base = vg_page_base(cluster);
    let sways = vg_slot_has(instance.slots.z, material_slot);
    if lane < vertices {
        let v = vg_vertex(base, cluster, lane);
        let world = vg_world(object, sways, v.position, vg_raster.wind_time.x);
        vg_material_out.vertices[lane].clip_position = view_proj * world;
        vg_material_out.vertices[lane].instance = pair.x;
        vg_material_out.vertices[lane].coverage =
            vg_object_coverage(object) + vec2<f32>(0.0, phase);
        vg_material_out.vertices[lane].uv = v.uv;
        vg_material_out.vertices[lane].uv1 = v.uv1;
        vg_material_out.vertices[lane].world_position = world.xyz;
    }
    for (var t = lane; t < triangles; t += VG_MESH_LANES) {
        vg_material_out.primitives[t].indices =
            vg_triangle_placed(base, cluster, t, object.model);
        vg_material_out.primitives[t].id = vg_pack_id(pair.y, t);
    }
}

@mesh(vg_material_out) @workgroup_size(64)
fn ms_vg_raster_material(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
) {
    vg_material_emit(group, local_id.x, frame.view_proj, f32(frame.debug.y));
}

@mesh(vg_material_out) @workgroup_size(64)
fn ms_vg_shadow_material(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
) {
    vg_material_emit(group, local_id.x, vg_raster.view_proj, 0.0);
}

struct VgMaterialFragment {
    @builtin(position) clip_position: vec4<f32>,
    @builtin(primitive_index) id: u32,
    @location(0) @interpolate(flat) instance: u32,
    @location(1) @interpolate(flat) coverage: vec2<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) world_position: vec3<f32>,
};

@fragment
fn fs_vg_mesh_raster_masked(in: VgMaterialFragment) -> @location(0) vec2<u32> {
    if !vg_covers(in.clip_position, in.world_position, in.uv, in.uv1)
        || !vg_dither_keeps(in.clip_position, in.coverage) {
        discard;
    }
    return vec2<u32>(in.id, in.instance);
}

@fragment
fn fs_vg_mesh_raster_two_sided(in: VgMaterialFragment) -> @location(0) vec2<u32> {
    if !vg_dither_keeps(in.clip_position, in.coverage) {
        discard;
    }
    return vec2<u32>(in.id, in.instance);
}

@fragment
fn fs_vg_mesh_shadow_masked(in: VgMaterialFragment) {
    if !vg_covers(in.clip_position, in.world_position, in.uv, in.uv1)
        || !vg_dither_keeps(in.clip_position, in.coverage) {
        discard;
    }
}

// ----- the task (amplification) variant --------------------------------------------------------

// Clusters a task workgroup launches mesh workgroups for.
const VG_TASK_BATCH: u32 = 64u;

// What a task workgroup hands the mesh workgroups it launches: where its batch starts in the bin.
//
// Nothing more, though the first version handed on each cluster's bin entry and its view-model
// matrix, multiplied once in the task stage rather than in every mesh lane. It measured slower
// than no task stage at all on Vulkan (`docs/perf.md`), and it does not build on D3D12: naga 30's
// HLSL copies the payload into the mesh entry point's inner function by value, and DXC cannot
// lower the copy of an array ("External function 'llvm.memcpy' is not a DXIL function"). A
// payload of scalars it can.
struct VgTaskPayload {
    first: u32,
};

var<task_payload> vg_payload: VgTaskPayload;

// Says how many mesh workgroups a batch launches, and where it starts.
fn vg_task(group: vec3<u32>) -> vec3<u32> {
    let args = vg_mesh_args[vg_raster.bin.z * 2u + 1u];
    let first = (group.y * args.x + group.x) * VG_TASK_BATCH;
    vg_payload.first = first;
    let launched = select(0u, min(args.w - first, VG_TASK_BATCH), first < args.w);
    return vec3<u32>(launched, 1u, 1u);
}

@task @payload(vg_payload) @workgroup_size(1)
fn ts_vg_raster(@builtin(workgroup_id) group: vec3<u32>) -> @builtin(mesh_task_size) vec3<u32> {
    return vg_task(group);
}

@mesh(vg_mesh_out) @payload(vg_payload) @workgroup_size(64)
fn ms_vg_raster_amplified(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
) {
    // Launched only for the batch's live clusters, so every workgroup has one. An amplified
    // frame never dithers, so the coverage is the frame's phase alone.
    let pair = vg_lists[vg_raster.bin.x + vg_payload.first + group.x];
    let object = vg_objects[vg_instances[pair.x].data.x];
    vg_mesh_emit(
        pair,
        frame.view_proj * object.model,
        frame.view_proj,
        object,
        vec2<f32>(0.0, f32(frame.debug.y)),
        true,
        local_id.x,
    );
}

@task @payload(vg_payload) @workgroup_size(1)
fn ts_vg_shadow(@builtin(workgroup_id) group: vec3<u32>) -> @builtin(mesh_task_size) vec3<u32> {
    return vg_task(group);
}

@mesh(vg_shadow_out) @payload(vg_payload) @workgroup_size(64)
fn ms_vg_shadow_amplified(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
) {
    let pair = vg_lists[vg_raster.bin.x + vg_payload.first + group.x];
    let object = vg_objects[vg_instances[pair.x].data.x];
    vg_shadow_emit(pair, object, true, local_id.x);
}

// ----- the arguments ---------------------------------------------------------------------------

// What `cs_vg_mesh_args` lays the bins out by. Must match `MeshArgsUniform` in virtual_raster.rs.
struct VgMeshArgsParams {
    // x: bins (records pairs), y: the mesh grid's width, z: the most clusters a bin holds,
    // w: the most mesh workgroups one draw may launch
    mesh: vec4<u32>,
    // x: the task grid's width, y: the most task workgroups one draw may launch
    task: vec4<u32>,
};

@group(2) @binding(0) var<uniform> vg_args_params: VgMeshArgsParams;
@group(2) @binding(1) var<storage, read_write> vg_args_out: array<vec4<u32>>;

// `n` workgroups as rows of at most `width`, and `n` itself.
fn vg_grid(n: u32, width: u32) -> vec4<u32> {
    if n == 0u {
        return vec4<u32>(0u, 1u, 1u, 0u);
    }
    let x = min(n, width);
    return vec4<u32>(x, (n + x - 1u) / x, 1u, n);
}

// Turns each bin's count — copied into its mesh record's `w` from the traversal's counter, once
// the traversal has run — into the grids its draws launch. Recorded once a frame, before any
// pass draws from them, as the vertex path's count copies are.
@compute @workgroup_size(64)
fn cs_vg_mesh_args(@builtin(global_invocation_id) id: vec3<u32>) {
    let bin = id.x;
    if bin >= vg_args_params.mesh.x {
        return;
    }
    // A counter can run past the bin: the traversal counts what it dropped, too.
    let count = min(
        min(vg_args_out[bin * 2u].w, vg_args_params.mesh.z),
        vg_args_params.mesh.w,
    );
    vg_args_out[bin * 2u] = vg_grid(count, vg_args_params.mesh.y);
    let batches = min((count + VG_TASK_BATCH - 1u) / VG_TASK_BATCH, vg_args_params.task.y);
    let task = vg_grid(batches, vg_args_params.task.x);
    vg_args_out[bin * 2u + 1u] = vec4<u32>(task.xyz, min(count, batches * VG_TASK_BATCH));
}
