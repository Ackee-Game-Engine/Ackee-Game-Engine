// The depth and motion pre-pass drawn from the meshlets the GPU kept (meshlets.rs), instead of
// from a mesh bound per draw.
//
// The vertex stage is `meshlet_draw.wgsl`'s arithmetic — a visible (draw, meshlet) pair, a
// triangle within it, a corner within that — producing the `MotionOut` motion.wgsl's fragment
// stages already shade. So the pre-pass writes the same depth, motion vectors and normals it
// always did, for the same geometry, and everything downstream of it (ambient occlusion, the
// reflections, the temporal filter, and the depth pyramid the meshlet cull itself reads) is
// unchanged.
//
// Skinned meshes are not here: they stay on the vertex path, where their pose is applied.

#ifdef MESH_SHADERS
enable wgpu_mesh_shader;
#endif

#include "common/object.wgsl"
#include "common/material.wgsl"
#include "common/depth.wgsl"
#include "common/octahedral.wgsl"
#include "common/meshlet.wgsl"

struct MotionView {
    // This frame's view-projection with the TAA jitter (what the forward pass draws with).
    view_proj: mat4x4<f32>,
    // This frame's and last frame's view-projection without jitter.
    current: mat4x4<f32>,
    previous: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> view: MotionView;
@group(2) @binding(1) var<storage, read> previous_models: array<mat4x4<f32>>;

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

struct MotionOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) current: vec4<f32>,
    @location(1) previous: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) normal: vec3<f32>,
    @location(5) tangent: vec4<f32>,
    // How much of this draw's dither survives (common/object.wgsl): read only by the faded
    // fragment stages below.
    @location(6) @interpolate(flat) fade: f32,
};

// A triangle the meshlet has not got: three corners at one point, so it covers no pixels.
fn degenerate() -> MotionOut {
    var out: MotionOut;
    out.clip_position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    out.current = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    out.previous = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    out.uv = vec2<f32>(0.0);
    out.uv1 = vec2<f32>(0.0);
    out.normal = vec3<f32>(0.0, 1.0, 0.0);
    out.tangent = vec4<f32>(1.0, 0.0, 0.0, 1.0);
    out.fade = 1.0;
    return out;
}

@vertex
fn vs_meshlet_motion(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) slot: u32,
) -> MotionOut {
    let pair = meshlet_visible[meshlet_draw.base.x + slot];
    let instance = meshlet_instances[pair.x];
    let meshlet = meshlet_table[instance.data.z + pair.y];
    let triangle = vertex / 3u;
    if triangle >= meshlet.triangle_count {
        return degenerate();
    }
    let at = meshlet.triangle_offset + vertex;
    let local = meshlet_local_index(meshlet_triangle_table[at / 4u], at);
    let index = meshlet_vertex_table[meshlet.vertex_offset + local] * MESHLET_VERTEX_FLOATS;
    return motion_vertex(instance.data.x, index);
}

// One arena vertex of object `object`, at `index` floats into the arena, as the pre-pass
// shades it. Shared by the vertex entry above and the mesh one below.
fn motion_vertex(object_index: u32, index: u32) -> MotionOut {
    let position = vec3<f32>(
        meshlet_vertices[index],
        meshlet_vertices[index + 1u],
        meshlet_vertices[index + 2u],
    );
    let normal = vec3<f32>(
        meshlet_vertices[index + 3u],
        meshlet_vertices[index + 4u],
        meshlet_vertices[index + 5u],
    );
    let tangent = vec4<f32>(
        meshlet_vertices[index + 8u],
        meshlet_vertices[index + 9u],
        meshlet_vertices[index + 10u],
        meshlet_vertices[index + 11u],
    );

    let object = objects[object_index];
    let local_position = vec4<f32>(position, 1.0);
    let world = object.model * local_position;
    var out: MotionOut;
    out.clip_position = view.view_proj * world;
    out.current = view.current * world;
    out.previous = view.previous * (previous_models[object_index] * local_position);
    out.uv = vec2<f32>(meshlet_vertices[index + 6u], meshlet_vertices[index + 7u]);
    out.uv1 = vec2<f32>(meshlet_vertices[index + 12u], meshlet_vertices[index + 13u]);
    out.normal = (object.normal_matrix * vec4<f32>(normal, 0.0)).xyz;
    out.tangent = vec4<f32>((object.model * vec4<f32>(tangent.xyz, 0.0)).xyz, tangent.w);
    out.fade = object_fade(object);
    return out;
}

struct MotionTargets {
    @location(0) velocity: vec4<f32>,
    // The depth buffer's value.
    @location(1) depth: vec4<f32>,
    // rg: the octahedral shading normal, b: the roughness.
    @location(2) normal: vec4<f32>,
    // The root of the albedo a scattering surface was shaded with, for the subsurface blur.
    @location(3) scatter: vec4<f32>,
#ifdef RR_GUIDES
    // DLSS Ray Reconstruction's three, as `motion.wgsl` writes them: the diffuse albedo, the
    // reflectance at normal incidence and the depth again.
    @location(4) diffuse_albedo: vec4<f32>,
    @location(5) specular_f0: vec4<f32>,
    @location(6) guide_depth: vec4<f32>,
#endif
};

// The shading normal, with the material's normal map applied the way the forward shader does.
fn motion_normal(in: MotionOut, front_facing: bool) -> vec3<f32> {
    var n = normalize(in.normal);
    if !front_facing {
        n = -n;
    }
    if material.maps.x != 0u {
        let sampled = material_map(normal_texture, MAP_NORMAL, in.uv, in.uv1).xy * 2.0
            - vec2<f32>(1.0);
        let scaled = sampled * material.params.z;
        let t = normalize(in.tangent.xyz - n * dot(n, in.tangent.xyz));
        let b = cross(n, t) * in.tangent.w;
        n = normalize(t * scaled.x + b * scaled.y + n * sqrt(max(1.0 - dot(scaled, scaled), 0.0)));
    }
    return n;
}

fn motion_targets(in: MotionOut, front_facing: bool) -> MotionTargets {
    material_screen_gradients(in.uv, in.uv1);
    var out: MotionTargets;
    let motion = in.current.xy / in.current.w - in.previous.xy / in.previous.w;
    out.velocity = vec4<f32>(motion, 0.0, 1.0);
    out.depth = pack_depth(in.clip_position.z);
    // The map is white where the material has none, so this is the factor either way.
    let roughness = material_roughness_factor()
        * material_map(metallic_roughness_texture, MAP_METALLIC_ROUGHNESS, in.uv, in.uv1).g;
    out.normal = vec4<f32>(
        octahedral_encode(motion_normal(in, front_facing)),
        clamp(roughness, 0.0, 1.0),
        // The alpha is the diffusion profile this surface scatters with, as index + 1: the
        // subsurface blur reads it to know which pixels share a profile. At a point, because
        // an eye's cornea scatters nothing and the rest of the eyeball does.
        material_subsurface_code_at(in.uv),
    );
    out.scatter = vec4<f32>(material_scatter_albedo(in.uv, in.uv1), 1.0);
#ifdef RR_GUIDES
    // As `motion.wgsl` does it: the surface before decals and the weather.
    let base = material_albedo(in.uv, in.uv1).rgb;
    var metallic = material.params.x
        * material_map(metallic_roughness_texture, MAP_METALLIC_ROUGHNESS, in.uv, in.uv1).b;
    if surface_kind() != SURFACE_STANDARD {
        metallic = 0.0;
    }
    out.diffuse_albedo = vec4<f32>(base * (1.0 - metallic), 1.0);
    out.specular_f0 = vec4<f32>(material_f0(base, metallic), 1.0);
    out.guide_depth = out.depth;
#endif
    return out;
}

#ifdef MESH_SHADERS
// The same geometry through a mesh shader, where the adapter has one; see meshlet_shadow.wgsl
// for why a depth-only pass is where that matters.
struct MotionPrimitive {
    @builtin(triangle_indices) indices: vec3<u32>,
};

struct MotionMeshOutput {
    @builtin(vertex_count) vertex_count: u32,
    @builtin(vertices) vertices: array<MotionOut, 64>,
    @builtin(primitive_count) primitive_count: u32,
    @builtin(primitives) primitives: array<MotionPrimitive, 124>,
};

var<workgroup> motion_mesh_out: MotionMeshOutput;

// Which slot of the bucket's block a mesh workgroup draws (x), and 1 in y when that is inside
// the block: the cull lays a bucket's meshlets out in rows of `tasks.x` workgroups, because one
// dimension of a dispatch counts only so many, and the last row's tail is past the end.
fn meshlet_slot(group: vec3<u32>) -> vec2<u32> {
    let slot = group.y * meshlet_draw.tasks.x + group.x;
    return vec2<u32>(select(0u, slot, slot < meshlet_draw.tasks.w), u32(slot < meshlet_draw.tasks.w));
}

@mesh(motion_mesh_out) @workgroup_size(64)
fn ms_meshlet_motion(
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
    motion_mesh_out.vertex_count = vertices;
    motion_mesh_out.primitive_count = triangles;

    if lane < vertices {
        let index = meshlet_vertex_table[meshlet.vertex_offset + lane] * MESHLET_VERTEX_FLOATS;
        motion_mesh_out.vertices[lane] = motion_vertex(instance.data.x, index);
    }
    for (var t = lane; t < triangles; t += 64u) {
        let corner = meshlet.triangle_offset + t * 3u;
        motion_mesh_out.primitives[t].indices = vec3<u32>(
            meshlet_local_index(meshlet_triangle_table[corner / 4u], corner),
            meshlet_local_index(meshlet_triangle_table[(corner + 1u) / 4u], corner + 1u),
            meshlet_local_index(meshlet_triangle_table[(corner + 2u) / 4u], corner + 2u),
        );
    }
}
#endif

@fragment
fn fs_meshlet_motion(in: MotionOut, @builtin(front_facing) front_facing: bool) -> MotionTargets {
    return motion_targets(in, front_facing);
}

@fragment
fn fs_meshlet_motion_masked(
    in: MotionOut,
    @builtin(front_facing) front_facing: bool,
) -> MotionTargets {
    material_screen_gradients(in.uv, in.uv1);
    if material_albedo(in.uv, in.uv1).a < material.alpha.x {
        discard;
    }
    return motion_targets(in, front_facing);
}

// The forward pass's level-of-detail test (`lod_keeps` in common/forward_shading.wgsl, on the
// same 4x4 ordered dither): a meshlet draw carries no appearance override, so the crossfade's
// `fade` is all of it.
fn meshlet_lod_keeps(in: MotionOut) -> bool {
    if in.fade >= 1.0 {
        return true;
    }
    return coverage_keeps(ordered_dither(in.clip_position.xy), in.fade, vec2<f32>(0.0), 0.0);
}

// The pre-pass of a frame whose forward pass tests against its depth rather than drawing its
// own (`Renderer::set_depth_reuse`): each level of a model crossing between two keeps exactly
// the pixels the forward pass shades it at, so the depth there is the level drawn there.
// Without that the two levels both write their whole silhouette, which is what the other
// entries above still do.
@fragment
fn fs_meshlet_motion_faded(in: MotionOut, @builtin(front_facing) front_facing: bool) -> MotionTargets {
    if !meshlet_lod_keeps(in) {
        discard;
    }
    return motion_targets(in, front_facing);
}

@fragment
fn fs_meshlet_motion_masked_faded(
    in: MotionOut,
    @builtin(front_facing) front_facing: bool,
) -> MotionTargets {
    material_screen_gradients(in.uv, in.uv1);
    if material_albedo(in.uv, in.uv1).a < material.alpha.x || !meshlet_lod_keeps(in) {
        discard;
    }
    return motion_targets(in, front_facing);
}
