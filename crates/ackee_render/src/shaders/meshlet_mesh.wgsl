// The GPU-driven meshlet path drawn with task and mesh shaders (meshlets.rs), where the GPU
// has them.
//
// The compute path (`meshlet_cull.wgsl` and `meshlet_draw.wgsl`) tests meshlets in a compute
// pass, writes the survivors to a list, and draws that list as instances of a fixed 124
// triangles — folding away the triangles a meshlet has not got. This path does the same work
// without the list and without the padding:
//
//   ts_meshlet  one workgroup per 32 meshlets of a surviving draw, a thread each, testing the
//               frustum and the normal cone and launching a mesh workgroup per survivor
//   ms_meshlet  one workgroup per surviving meshlet, emitting its vertices and triangles
//               exactly, as the same `VertexOut` the forward shader shades
//
// Because both emit that struct, the fragment stages are forward.wgsl's, unchanged, and the
// two paths are the same picture drawn two ways — which is what the tests compare.
//
// The depth pyramid is read here as well, and a meshlet it rejects goes on the deferred list
// for `cs_meshlet_deferred` to look at again once the pyramid holds this frame's own depth.
// That pass appends to the bucket's second block, which the compute path's pipeline draws: the
// two paths share the recovery, because a task shader cannot be re-run half way through a
// frame.

enable wgpu_mesh_shader;

#include "common/material.wgsl"
#include "common/lighting.wgsl"
#include "common/forward_shading.wgsl"
#include "common/meshlet.wgsl"

struct MeshletObject {
    model: mat4x4<f32>,
    normal_matrix: mat4x4<f32>,
};

// Which bucket this draw is, bound with a dynamic offset.
struct MeshletDrawInfo {
    // x: the bucket's first entry in the visible list (the compute path's), y: its first
    // surviving draw in the scratch buffer, zw: unused
    base: vec4<u32>,
};

// The same uniform the culling passes read; see `MeshletCull` in `meshlet_cull.wgsl`.
struct MeshletCull {
    planes: array<vec4<f32>, 6>,
    camera: vec4<f32>,
    counts: vec4<u32>,
    pyramid: vec4<f32>,
    flags: vec4<u32>,
    offsets: vec4<u32>,
    pyramid_view_proj: mat4x4<f32>,
};

@group(3) @binding(0) var<uniform> meshlet_draw: MeshletDrawInfo;
@group(3) @binding(1) var<uniform> cull: MeshletCull;
@group(3) @binding(2) var<storage, read> meshlet_instances: array<MeshletInstance>;
@group(3) @binding(3) var<storage, read> meshlet_table: array<Meshlet>;
@group(3) @binding(4) var<storage, read> meshlet_vertex_table: array<u32>;
@group(3) @binding(5) var<storage, read> meshlet_triangle_table: array<u32>;
@group(3) @binding(6) var<storage, read> meshlet_vertices: array<f32>;
@group(3) @binding(7) var<storage, read> objects: array<MeshletObject>;
@group(3) @binding(8) var<storage, read_write> scratch: array<VisibleMeshlet>;
@group(3) @binding(9) var<storage, read_write> control: array<atomic<u32>>;
@group(3) @binding(10) var depth_pyramid: texture_2d<f32>;

// Words of the control buffer the task shader touches; see `meshlet_cull.wgsl`.
const CONTROL_DEFERRED_DISPATCH: u32 = 3u;
const CONTROL_DEFERRED: u32 = 6u;
const CONTROL_VISIBLE: u32 = 7u;

// Meshlets one task workgroup looks at, which is also its thread count.
const TASK_GROUP: u32 = 32u;

// What a task workgroup hands its mesh workgroups: the draw they all belong to, and which of
// its meshlets survived, packed to the front.
struct MeshletPayload {
    instance: u32,
    meshlets: array<u32, 32>,
};

var<task_payload> payload: MeshletPayload;
var<workgroup> kept: atomic<u32>;

@task @workgroup_size(32) @payload(payload)
fn ts_meshlet(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) -> @builtin(mesh_task_size) vec3<u32> {
    if lane == 0u {
        atomicStore(&kept, 0u);
    }
    workgroupBarrier();

    let index = scratch[meshlet_draw.base.y + group.x].x;
    let instance = meshlet_instances[index];
    payload.instance = index;
    let model = objects[instance.data.x].model;
    let scale = meshlet_model_scale(model);
    let cone_test = cull.counts.y == 1u && (instance.extra.y & MESHLET_NO_CONE_CULL) == 0u;

    let m = group.y * TASK_GROUP + lane;
    if m < instance.data.w {
        let meshlet = meshlet_table[instance.data.z + m];
        let center = (model * vec4<f32>(meshlet.center, 1.0)).xyz;
        let radius = meshlet.radius * scale;
        var keep = meshlet_in_frustum(cull.planes, vec4<f32>(center, radius));
        if keep && cone_test {
            keep = !meshlet_cone_culled(
                normalize((model * vec4<f32>(meshlet.cone_axis, 0.0)).xyz),
                meshlet.cone_cutoff,
                center,
                radius,
                cull.camera.xyz,
            );
        }
        if keep && cull.counts.w == 1u && occluded(center, radius) {
            keep = false;
            // Hidden as far as the previous frame's depth knows. `cs_meshlet_deferred` tests
            // it again against this frame's, and draws it through the compute path if it was
            // wrong.
            let slot = atomicAdd(&control[cull.offsets.y + CONTROL_DEFERRED], 1u);
            if cull.counts.z + slot < arrayLength(&scratch) {
                scratch[cull.counts.z + slot] = VisibleMeshlet(index, m);
            }
            if slot % 64u == 0u {
                atomicAdd(&control[cull.offsets.y + CONTROL_DEFERRED_DISPATCH], 1u);
            }
        }
        if keep {
            let slot = atomicAdd(&kept, 1u);
            payload.meshlets[slot] = m;
            atomicAdd(&control[cull.offsets.y + CONTROL_VISIBLE], 1u);
        }
    }
    workgroupBarrier();
    return vec3<u32>(atomicLoad(&kept), 1u, 1u);
}

struct MeshletPrimitive {
    @builtin(triangle_indices) indices: vec3<u32>,
};

struct MeshletOutput {
    @builtin(vertex_count) vertex_count: u32,
    @builtin(vertices) vertices: array<VertexOut, 64>,
    @builtin(primitive_count) primitive_count: u32,
    @builtin(primitives) primitives: array<MeshletPrimitive, 124>,
};

var<workgroup> mesh_out: MeshletOutput;

@mesh(mesh_out) @workgroup_size(64) @payload(payload)
fn ms_meshlet(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let index = payload.instance;
    let instance = meshlet_instances[index];
    let at = instance.data.z + payload.meshlets[group.x];
    let meshlet = meshlet_table[at];
    // Every lane writes the same counts, so the control flow that sets them is uniform.
    mesh_out.vertex_count = meshlet.vertex_count;
    mesh_out.primitive_count = meshlet.triangle_count;

    let object = objects[instance.data.x];
    if lane < meshlet.vertex_count {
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
        mesh_out.vertices[lane] = out;
    }
    // 124 triangles over 64 lanes: two rounds, the second of which is half empty.
    for (var t = lane; t < meshlet.triangle_count; t += 64u) {
        let corner = meshlet.triangle_offset + t * 3u;
        mesh_out.primitives[t].indices = vec3<u32>(
            local_index(corner),
            local_index(corner + 1u),
            local_index(corner + 2u),
        );
    }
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

// Whether the depth pyramid says nothing of a world-space sphere can be seen. The same test
// `meshlet_cull.wgsl` makes; see the comment there for why it errs the way it does.
fn occluded(center: vec3<f32>, radius: f32) -> bool {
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
