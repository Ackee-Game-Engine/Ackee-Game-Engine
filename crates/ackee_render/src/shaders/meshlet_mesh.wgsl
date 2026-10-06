// The GPU-driven meshlet path drawn with a mesh shader, where the GPU has one (meshlets.rs).
//
// The compute cull is the same on both paths: `meshlet_cull.wgsl` tests every meshlet and
// appends the ones that live to their bucket's block of the visible list. What differs is how
// those reach the rasterizer.
//
// The compute path draws the list as instances of a fixed 124 triangles, folding away the
// triangles a meshlet has not got, and fetches each vertex in a vertex shader — so it runs 372
// vertex invocations per meshlet however few triangles it holds, with no reuse between the
// corners of a shared vertex. This path dispatches one mesh workgroup per visible meshlet and
// emits its vertices and triangles exactly: 64 invocations at most, each vertex once. On the
// warehouse's shadow cascades that is the difference between 22 ms and 5.
//
// There is no task shader. A task shader earns its place by culling, and the culling has
// already happened in a compute pass whose results four other views share: the depth pre-pass,
// the shadow cascades, and the deferred pass that recovers what the depth pyramid wrongly hid.
// Doing it again here would be work, not saving.
//
// The fragment stages are forward.wgsl's, because the mesh shader emits the same `VertexOut`:
// shading does not know or care which path put the triangle there, which is what makes the two
// comparable.

enable wgpu_mesh_shader;

#include "common/object.wgsl"
#include "common/material.wgsl"
#include "common/lighting.wgsl"
#include "common/forward_shading.wgsl"
#include "common/meshlet.wgsl"

// Which bucket this draw is, bound with a dynamic offset; see `MeshletDrawInfo` in
// meshlet_draw.wgsl.
struct MeshletDrawInfo {
    base: vec4<u32>,
    tasks: vec4<u32>,
};

@group(3) @binding(0) var<uniform> meshlet_draw: MeshletDrawInfo;
@group(3) @binding(1) var<storage, read> meshlet_visible: array<VisibleMeshlet>;
@group(3) @binding(2) var<storage, read> meshlet_instances: array<MeshletInstance>;
@group(3) @binding(3) var<storage, read> meshlet_table: array<Meshlet>;
@group(3) @binding(4) var<storage, read> meshlet_vertex_table: array<u32>;
@group(3) @binding(5) var<storage, read> meshlet_triangle_table: array<u32>;
@group(3) @binding(6) var<storage, read> meshlet_vertices: array<f32>;

struct MeshletPrimitive {
    @builtin(triangle_indices) indices: vec3<u32>,
};

// A meshlet is at most 64 vertices and 124 triangles (MESHLET_MAX_* in ackee_asset::meshlets),
// which is what these arrays are sized for and what one workgroup emits at most.
struct MeshletOutput {
    @builtin(vertex_count) vertex_count: u32,
    @builtin(vertices) vertices: array<VertexOut, 64>,
    @builtin(primitive_count) primitive_count: u32,
    @builtin(primitives) primitives: array<MeshletPrimitive, 124>,
};

var<workgroup> mesh_out: MeshletOutput;

@mesh(mesh_out) @workgroup_size(64)
fn ms_meshlet(
    @builtin(workgroup_id) group: vec3<u32>,
    // Not `@builtin(local_invocation_index)`: naga 30's HLSL writer wraps a mesh entry point in
    // an outer function and passes that builtin to it twice when the entry point takes it by
    // name, and DXC refuses the redefinition. In a one-dimensional workgroup `.x` is the same
    // value. `tests/shaders.rs` checks the HLSL for this.
    @builtin(local_invocation_id) local_id: vec3<u32>,
) {
    let lane = local_id.x;
    let slot = meshlet_slot(group);
    let pair = meshlet_visible[meshlet_draw.base.x + slot.x];
    let instance = meshlet_instances[pair.x];
    let at = instance.data.z + pair.y;
    let meshlet = meshlet_table[at];
    // Every lane writes the same counts, so the control flow that sets them is uniform. A
    // workgroup past the bucket's end, in the last row's tail, emits nothing.
    let vertices = select(0u, meshlet.vertex_count, slot.y == 1u);
    let triangles = select(0u, meshlet.triangle_count, slot.y == 1u);
    mesh_out.vertex_count = vertices;
    mesh_out.primitive_count = triangles;

    let object = objects[instance.data.x];
    if lane < vertices {
        let v = vertex_at(meshlet_vertex_table[meshlet.vertex_offset + lane]);
        let world = object.model * vec4<f32>(v.position, 1.0);
        var out: VertexOut;
        out.clip_position = frame.view_proj * world;
        out.world_position = world.xyz;
        out.world_normal = (object.normal_matrix * vec4<f32>(v.normal, 0.0)).xyz;
        out.uv = v.uv;
        out.world_tangent =
            vec4<f32>((object.model * vec4<f32>(v.tangent.xyz, 0.0)).xyz, v.tangent.w);
        out.uv1 = v.uv1;
        // The meshlet's place in the arena, which is stable for as long as the mesh is loaded,
        // so the Meshlets debug view gives a cluster the same colour from frame to frame.
        out.meshlet = at;
        out.fade = object_fade(object);
        mesh_out.vertices[lane] = out;
    }
    // 124 triangles over 64 lanes: two rounds, the second of which is half empty.
    for (var t = lane; t < triangles; t += 64u) {
        let corner = meshlet.triangle_offset + t * 3u;
        mesh_out.primitives[t].indices = vec3<u32>(
            local_index(corner),
            local_index(corner + 1u),
            local_index(corner + 2u),
        );
    }
}

// Which slot of the bucket's block a mesh workgroup draws (x), and 1 in y when that is inside
// the block: the cull lays a bucket's meshlets out in rows of `tasks.x` workgroups, because one
// dimension of a dispatch counts only so many, and the last row's tail is past the end.
fn meshlet_slot(group: vec3<u32>) -> vec2<u32> {
    let slot = group.y * meshlet_draw.tasks.x + group.x;
    return vec2<u32>(select(0u, slot, slot < meshlet_draw.tasks.w), u32(slot < meshlet_draw.tasks.w));
}

fn local_index(at: u32) -> u32 {
    return meshlet_local_index(meshlet_triangle_table[at / 4u], at);
}

// The arena vertex `index` holds, in the layout `Vertex` in renderer.rs writes.
fn vertex_at(index: u32) -> MeshletVertex {
    let at = index * MESHLET_VERTEX_FLOATS;
    var v: MeshletVertex;
    v.position = vec3<f32>(
        meshlet_vertices[at],
        meshlet_vertices[at + 1u],
        meshlet_vertices[at + 2u],
    );
    v.normal = vec3<f32>(
        meshlet_vertices[at + 3u],
        meshlet_vertices[at + 4u],
        meshlet_vertices[at + 5u],
    );
    v.uv = vec2<f32>(meshlet_vertices[at + 6u], meshlet_vertices[at + 7u]);
    v.tangent = vec4<f32>(
        meshlet_vertices[at + 8u],
        meshlet_vertices[at + 9u],
        meshlet_vertices[at + 10u],
        meshlet_vertices[at + 11u],
    );
    v.uv1 = vec2<f32>(meshlet_vertices[at + 12u], meshlet_vertices[at + 13u]);
    return v;
}
