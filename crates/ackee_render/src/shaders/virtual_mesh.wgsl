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
// The ids are the vertex path's too, carried per primitive rather than per vertex, because they
// name a triangle.
//
// The grid is two-dimensional. A bin can hold far more clusters than one dimension of a mesh
// dispatch may count (65,535 on D3D12, and wgpu's floor is 1,024), so `cs_vg_mesh_args` lays a
// bin's count out as rows of `width` workgroups and the last row's tail emits nothing.
//
// The task (amplification) variant is measured rather than assumed: a task workgroup takes 64 of
// the bin's clusters, multiplies each one's model matrix by the view's once, and hands the
// pairs and products to the mesh workgroups it launches. It never decides visibility — the
// traversal has done that, for every view, and a task shader that culled on its own would starve
// the depth pyramid the traversal's occlusion test reads, which is what Phase 17's did. ADR 0036
// records what it measured.

enable wgpu_mesh_shader;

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

struct VgMeshVertex {
    @builtin(position) clip_position: vec4<f32>,
};

// What `RasterOut` carries in the vertex path, per triangle instead of per vertex: the packed
// cluster and triangle, the instance, and the appearance coverage with the frame's dither phase.
struct VgMeshPrimitive {
    @builtin(triangle_indices) indices: vec3<u32>,
    @location(0) @per_primitive @interpolate(flat) id: u32,
    @location(1) @per_primitive @interpolate(flat) instance: u32,
    @location(2) @per_primitive @interpolate(flat) coverage: vec2<f32>,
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
fn vg_mesh_emit(pair: VirtualPair, clip: mat4x4<f32>, coverage: vec2<f32>, live: bool, lane: u32) {
    let cluster = vg_clusters[pair.y];
    let vertices = select(0u, cluster.vertex_count, live);
    let triangles = select(0u, cluster.triangle_count, live);
    vg_mesh_out.vertex_count = vertices;
    vg_mesh_out.primitive_count = triangles;
    let base = vg_page_base(cluster);
    if lane < vertices {
        let v = vg_vertex(base, cluster, lane);
        vg_mesh_out.vertices[lane].clip_position = clip * vec4<f32>(v.position, 1.0);
    }
    for (var t = lane; t < triangles; t += VG_MESH_LANES) {
        vg_mesh_out.primitives[t].indices = vg_triangle(base, cluster, t);
        vg_mesh_out.primitives[t].id = vg_pack_id(pair.y, t);
        vg_mesh_out.primitives[t].instance = pair.x;
        vg_mesh_out.primitives[t].coverage = coverage;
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
        vg_object_coverage(object) + vec2<f32>(0.0, f32(frame.debug.y)),
        live,
        local_id.x,
    );
}

// What the fragment stage reads of a triangle: no interpolated anything, as in the vertex path.
struct VgMeshFragment {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @per_primitive @interpolate(flat) id: u32,
    @location(1) @per_primitive @interpolate(flat) instance: u32,
    @location(2) @per_primitive @interpolate(flat) coverage: vec2<f32>,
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

struct VgShadowPrimitive {
    @builtin(triangle_indices) indices: vec3<u32>,
};

struct VgShadowOutput {
    @builtin(vertex_count) vertex_count: u32,
    @builtin(vertices) vertices: array<VgMeshVertex, 64>,
    @builtin(primitive_count) primitive_count: u32,
    @builtin(primitives) primitives: array<VgShadowPrimitive, 124>,
};

var<workgroup> vg_shadow_out: VgShadowOutput;

fn vg_shadow_emit(pair: VirtualPair, clip: mat4x4<f32>, live: bool, lane: u32) {
    let cluster = vg_clusters[pair.y];
    let vertices = select(0u, cluster.vertex_count, live);
    let triangles = select(0u, cluster.triangle_count, live);
    vg_shadow_out.vertex_count = vertices;
    vg_shadow_out.primitive_count = triangles;
    let base = vg_page_base(cluster);
    if lane < vertices {
        let v = vg_vertex(base, cluster, lane);
        vg_shadow_out.vertices[lane].clip_position = clip * vec4<f32>(v.position, 1.0);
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
    vg_shadow_emit(pair, vg_raster.view_proj * object.model, live, local_id.x);
}

// The cascade of a frame with a virtual model under an appearance override's opacity: the
// coverage rides per triangle to a fragment stage that keeps the override's share of texels.
struct VgShadowDitheredPrimitive {
    @builtin(triangle_indices) indices: vec3<u32>,
    @location(0) @per_primitive @interpolate(flat) coverage: vec2<f32>,
};

struct VgShadowDitheredOutput {
    @builtin(vertex_count) vertex_count: u32,
    @builtin(vertices) vertices: array<VgMeshVertex, 64>,
    @builtin(primitive_count) primitive_count: u32,
    @builtin(primitives) primitives: array<VgShadowDitheredPrimitive, 124>,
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
    if lane < vertices {
        let v = vg_vertex(base, cluster, lane);
        vg_shadow_dithered_out.vertices[lane].clip_position =
            vg_raster.view_proj * object.model * vec4<f32>(v.position, 1.0);
    }
    let coverage = vg_object_coverage(object);
    for (var t = lane; t < triangles; t += VG_MESH_LANES) {
        vg_shadow_dithered_out.primitives[t].indices = vg_triangle(base, cluster, t);
        vg_shadow_dithered_out.primitives[t].coverage = coverage;
    }
}

struct VgShadowFragment {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @per_primitive @interpolate(flat) coverage: vec2<f32>,
};

@fragment
fn fs_vg_mesh_shadow_dithered(in: VgShadowFragment) {
    if in.coverage.x > 0.0
        && !coverage_keeps(ordered_dither(in.clip_position.xy), 1.0, in.coverage, 0.0) {
        discard;
    }
}

// ----- the task (amplification) variant --------------------------------------------------------

// Clusters a task workgroup hands on: one a lane.
const VG_TASK_BATCH: u32 = 64u;

// What a task workgroup hands the mesh workgroups it launches: each cluster's bin entry, and the
// matrix its vertices are placed with, multiplied once here rather than in every mesh lane.
struct VgTaskPayload {
    pairs: array<vec2<u32>, 64>,
    clip: array<mat4x4<f32>, 64>,
};

var<task_payload> vg_payload: VgTaskPayload;

// Fills a lane's entry of the payload and says how many mesh workgroups the batch launches.
// `camera` picks the frame's matrix over the cascade's.
fn vg_task(group: vec3<u32>, lane: u32, camera: bool) -> vec3<u32> {
    let args = vg_mesh_args[vg_raster.bin.z * 2u + 1u];
    let first = (group.y * args.x + group.x) * VG_TASK_BATCH;
    let count = args.w;
    let slot = first + lane;
    if slot < count {
        let pair = vg_lists[vg_raster.bin.x + slot];
        let model = vg_objects[vg_instances[pair.x].data.x].model;
        vg_payload.pairs[lane] = pair;
        if camera {
            vg_payload.clip[lane] = frame.view_proj * model;
        } else {
            vg_payload.clip[lane] = vg_raster.view_proj * model;
        }
    }
    let launched = select(0u, min(count - first, VG_TASK_BATCH), first < count);
    return vec3<u32>(launched, 1u, 1u);
}

@task @payload(vg_payload) @workgroup_size(64)
fn ts_vg_raster(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
) -> @builtin(mesh_task_size) vec3<u32> {
    return vg_task(group, local_id.x, true);
}

@mesh(vg_mesh_out) @payload(vg_payload) @workgroup_size(64)
fn ms_vg_raster_amplified(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
) {
    // Launched only for the batch's live clusters, so every workgroup has one. The frame's
    // dither phase rides along for the same fragment stage; an amplified frame never dithers.
    vg_mesh_emit(
        vg_payload.pairs[group.x],
        vg_payload.clip[group.x],
        vec2<f32>(0.0),
        true,
        local_id.x,
    );
}

@task @payload(vg_payload) @workgroup_size(64)
fn ts_vg_shadow(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
) -> @builtin(mesh_task_size) vec3<u32> {
    return vg_task(group, local_id.x, false);
}

@mesh(vg_shadow_out) @payload(vg_payload) @workgroup_size(64)
fn ms_vg_shadow_amplified(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
) {
    vg_shadow_emit(vg_payload.pairs[group.x], vg_payload.clip[group.x], true, local_id.x);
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
