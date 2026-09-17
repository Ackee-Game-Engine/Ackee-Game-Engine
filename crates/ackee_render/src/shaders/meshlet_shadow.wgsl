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

#include "common/object.wgsl"
#include "common/material.wgsl"
#include "common/meshlet.wgsl"

struct Light {
    view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> light: Light;

// Which bucket this draw is; see `MeshletDrawInfo` in meshlet_draw.wgsl.
struct MeshletDrawInfo {
    base: vec4<u32>,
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
    let index = meshlet_vertex_table[meshlet.vertex_offset + local] * MESHLET_VERTEX_FLOATS;
    let position = vec3<f32>(
        meshlet_vertices[index],
        meshlet_vertices[index + 1u],
        meshlet_vertices[index + 2u],
    );
    let object = objects[instance.data.x];
    out.clip_position = light.view_proj * object.model * vec4<f32>(position, 1.0);
    out.uv = vec2<f32>(meshlet_vertices[index + 6u], meshlet_vertices[index + 7u]);
    out.uv1 = vec2<f32>(meshlet_vertices[index + 12u], meshlet_vertices[index + 13u]);
    return out;
}

@fragment
fn fs_meshlet_shadow_masked(in: ShadowOut) {
    if material_albedo(in.uv, in.uv1).a < material.alpha.x {
        discard;
    }
}
