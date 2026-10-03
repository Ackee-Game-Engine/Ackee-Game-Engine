// A shadow cascade drawn from the meshlets the GPU kept for that cascade's own view
// (meshlets.rs), instead of from a mesh bound per caster.
//
// Depth only, like shadow.wgsl, and masked materials are cut out here too — so the material is
// bound for every draw, which the meshlet path does anyway: a bucket is a pipeline *and* a
// material, and the material is what picks the bucket.
//
// Cones are not tested for a shadow view. Shadow casters are drawn from both sides, so a
// cluster whose triangles all face away from the light still writes the depth the other side
// of the object would have; dropping it would let light through a wall.

#ifdef MESH_SHADERS
enable wgpu_mesh_shader;
#endif

#include "common/object.wgsl"
// A shadow map is not drawn at the render size, so an upscaler's mip bias is not for it.
#define NO_MIP_BIAS
#include "common/material.wgsl"
#include "common/meshlet.wgsl"

struct Light {
    view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> light: Light;

// Which bucket this draw is; see `MeshletDrawInfo` in meshlet_draw.wgsl.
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

struct ShadowOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) uv1: vec2<f32>,
};

@vertex
fn vs_meshlet_shadow(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) slot: u32,
) -> ShadowOut {
    var out: ShadowOut;
    let pair = meshlet_visible[meshlet_draw.base.x + slot];
    let instance = meshlet_instances[pair.x];
    let meshlet = meshlet_table[instance.data.z + pair.y];
    let triangle = vertex / 3u;
    if triangle >= meshlet.triangle_count {
        // A triangle the meshlet has not got: three corners at one point, covering no pixels.
        out.clip_position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        out.uv = vec2<f32>(0.0);
        out.uv1 = vec2<f32>(0.0);
        return out;
    }
    let at = meshlet.triangle_offset + vertex;
    let local = meshlet_local_index(meshlet_triangle_table[at / 4u], at);
    let index = meshlet_vertex_table[meshlet.vertex_offset + local] * SHADOW_VERTEX_FLOATS;
    let object = objects[instance.data.x];
    out.clip_position = light.view_proj * object.model * vec4<f32>(position_at(index), 1.0);
    out.uv = uv_at(index);
    out.uv1 = uv1_at(index);
    return out;
}

#ifdef SHADOW_STREAM
// EXPERIMENT 33d: positions and UVs in a stream of their own, eight floats a vertex.
const SHADOW_VERTEX_FLOATS: u32 = 8u;
fn uv_at(index: u32) -> vec2<f32> {
    return vec2<f32>(meshlet_vertices[index + 3u], meshlet_vertices[index + 4u]);
}
fn uv1_at(index: u32) -> vec2<f32> {
    return vec2<f32>(meshlet_vertices[index + 5u], meshlet_vertices[index + 6u]);
}
#else
const SHADOW_VERTEX_FLOATS: u32 = MESHLET_VERTEX_FLOATS;
fn uv_at(index: u32) -> vec2<f32> {
    return vec2<f32>(meshlet_vertices[index + 6u], meshlet_vertices[index + 7u]);
}
fn uv1_at(index: u32) -> vec2<f32> {
    return vec2<f32>(meshlet_vertices[index + 12u], meshlet_vertices[index + 13u]);
}
#endif

// The position of an arena vertex, `index` floats in. A depth-only pass wants nothing else.
fn position_at(index: u32) -> vec3<f32> {
    return vec3<f32>(
        meshlet_vertices[index],
        meshlet_vertices[index + 1u],
        meshlet_vertices[index + 2u],
    );
}

@fragment
fn fs_meshlet_shadow_masked(in: ShadowOut) {
    material_screen_gradients(in.uv, in.uv1);
    if material_albedo(in.uv, in.uv1).a < material.alpha.x {
        discard;
    }
}

#ifdef MESH_SHADERS
// The same casters through a mesh shader, where the adapter has one: one workgroup per visible
// meshlet, emitting its vertices and triangles exactly rather than a fixed 124 triangles of
// which most are folded away. A cascade is vertex-bound, so this is where it matters most.
struct ShadowPrimitive {
    @builtin(triangle_indices) indices: vec3<u32>,
};

struct ShadowMeshOutput {
    @builtin(vertex_count) vertex_count: u32,
    @builtin(vertices) vertices: array<ShadowOut, 64>,
    @builtin(primitive_count) primitive_count: u32,
    @builtin(primitives) primitives: array<ShadowPrimitive, 124>,
};

var<workgroup> shadow_mesh_out: ShadowMeshOutput;

// Which slot of the bucket's block a mesh workgroup draws (x), and 1 in y when that is inside
// the block: the cull lays a bucket's meshlets out in rows of `tasks.x` workgroups, because one
// dimension of a dispatch counts only so many, and the last row's tail is past the end.
fn meshlet_slot(group: vec3<u32>) -> vec2<u32> {
    let slot = group.y * meshlet_draw.tasks.x + group.x;
    return vec2<u32>(select(0u, slot, slot < meshlet_draw.tasks.w), u32(slot < meshlet_draw.tasks.w));
}

@mesh(shadow_mesh_out) @workgroup_size(64)
fn ms_meshlet_shadow(
    @builtin(workgroup_id) group: vec3<u32>,
    // `local_invocation_id.x` rather than `local_invocation_index`, which naga 30 declares
    // twice in the HLSL it gives DXC: see `ms_meshlet` in `meshlet_mesh.wgsl`.
    @builtin(local_invocation_id) local_id: vec3<u32>,
) {
    let lane = local_id.x;
    let slot = meshlet_slot(group);
    let pair = meshlet_visible[meshlet_draw.base.x + slot.x];
    let instance = meshlet_instances[pair.x];
    let meshlet = meshlet_table[instance.data.z + pair.y];
    // Every lane writes the same counts, so the control flow that sets them is uniform.
    let vertices = select(0u, meshlet.vertex_count, slot.y == 1u);
    let triangles = select(0u, meshlet.triangle_count, slot.y == 1u);
    shadow_mesh_out.vertex_count = vertices;
    shadow_mesh_out.primitive_count = triangles;

    if lane < vertices {
        let index = meshlet_vertex_table[meshlet.vertex_offset + lane] * SHADOW_VERTEX_FLOATS;
        let object = objects[instance.data.x];
        var out: ShadowOut;
        out.clip_position = light.view_proj * object.model * vec4<f32>(position_at(index), 1.0);
        out.uv = uv_at(index);
        out.uv1 = uv1_at(index);
        shadow_mesh_out.vertices[lane] = out;
    }
    for (var t = lane; t < triangles; t += 64u) {
        let corner = meshlet.triangle_offset + t * 3u;
        shadow_mesh_out.primitives[t].indices = vec3<u32>(
            meshlet_local_index(meshlet_triangle_table[corner / 4u], corner),
            meshlet_local_index(meshlet_triangle_table[(corner + 1u) / 4u], corner + 1u),
            meshlet_local_index(meshlet_triangle_table[(corner + 2u) / 4u], corner + 2u),
        );
    }
}
#endif
