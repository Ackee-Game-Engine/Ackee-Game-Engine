// The vertex stage of the GPU-driven meshlet path (meshlets.rs).
//
// One draw covers a whole bucket — everything in the frame sharing a pipeline and a material,
// whatever mesh it came from — and the cull decided its contents after the frame was recorded.
// So there is no vertex buffer to bind and no index buffer to walk: `instance_index` picks a
// visible (draw, meshlet) pair out of the list the cull appended, `vertex_index` picks a corner
// of a triangle within that meshlet, and everything else is read out of the geometry arena.
//
// A draw asks for `MESHLET_MAX_TRIANGLES` triangles per meshlet however many it has; the
// corners of a triangle past the end are all placed at one point, so the triangle has no area
// and the rasterizer drops it. That is the price of one indirect draw per bucket instead of one
// per meshlet, and it is paid in vertex invocations that touch no memory.
//
// The fragment stages are forward.wgsl's, unchanged: the point of emitting the same `VertexOut`
// is that shading does not know or care which path put the triangle there.

import package::common::object::{object_fade, objects};
import package::common::material;
import package::common::lighting;
import package::common::forward_shading::{MESHLET_NONE, VertexOut};
import package::common::meshlet::{
    MESHLET_VERTEX_FLOATS, Meshlet, MeshletInstance, MeshletVertex, VisibleMeshlet,
    meshlet_local_index
};
import package::common::frame::frame;

// Which bucket this draw is, bound with a dynamic offset. The cull wrote the bucket's block
// start into its indirect draw; the same number is here, where a vertex shader can reach it.
struct MeshletDrawInfo {
    // x: the bucket's first entry in the visible list, yzw: unused
    base: vec4<u32>,
    // The mesh-shader path's draw, as the cull wrote it: xyz the workgroup grid, w the
    // meshlets kept. A workgroup's meshlet is `meshlet_slot`'s.
    tasks: vec4<u32>,
};

@group(3) @binding(0) var<uniform> meshlet_draw: MeshletDrawInfo;
@group(3) @binding(1) var<storage, read> meshlet_visible: array<VisibleMeshlet>;
@group(3) @binding(2) var<storage, read> meshlet_instances: array<MeshletInstance>;
@group(3) @binding(3) var<storage, read> meshlet_table: array<Meshlet>;
@group(3) @binding(4) var<storage, read> meshlet_vertex_table: array<u32>;
@group(3) @binding(5) var<storage, read> meshlet_triangle_table: array<u32>;
@group(3) @binding(6) var<storage, read> meshlet_vertices: array<f32>;

// The arena vertex `index` holds, in the layout `Vertex` in renderer.rs writes.
fn meshlet_vertex_at(index: u32) -> MeshletVertex {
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

// A triangle the meshlet has not got: three corners at one point, so it covers no pixels.
fn meshlet_degenerate() -> VertexOut {
    var out: VertexOut;
    out.clip_position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    out.world_position = vec3<f32>(0.0);
    out.world_normal = vec3<f32>(0.0, 1.0, 0.0);
    out.uv = vec2<f32>(0.0);
    out.world_tangent = vec4<f32>(1.0, 0.0, 0.0, 1.0);
    out.uv1 = vec2<f32>(0.0);
    out.meshlet = MESHLET_NONE;
    out.fade = 1.0;
    return out;
}

@vertex
fn vs_meshlet(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) slot: u32,
) -> VertexOut {
    let pair = meshlet_visible[meshlet_draw.base.x + slot];
    let instance = meshlet_instances[pair.x];
    let meshlet = meshlet_table[instance.data.z + pair.y];
    let triangle = vertex / 3u;
    if triangle >= meshlet.triangle_count {
        return meshlet_degenerate();
    }
    let at = meshlet.triangle_offset + vertex;
    let local = meshlet_local_index(meshlet_triangle_table[at / 4u], at);
    let v = meshlet_vertex_at(meshlet_vertex_table[meshlet.vertex_offset + local]);

    let object = objects[instance.data.x];
    let world = object.model * vec4<f32>(v.position, 1.0);
    var out: VertexOut;
    out.clip_position = frame.view_proj * world;
    out.world_position = world.xyz;
    out.world_normal = (object.normal_matrix * vec4<f32>(v.normal, 0.0)).xyz;
    out.uv = v.uv;
    out.world_tangent = vec4<f32>((object.model * vec4<f32>(v.tangent.xyz, 0.0)).xyz, v.tangent.w);
    out.uv1 = v.uv1;
    // The meshlet's place in the arena, which is stable for as long as the mesh is loaded, so
    // the Meshlets debug view gives a cluster the same colour from frame to frame.
    out.meshlet = instance.data.z + pair.y;
    out.fade = object_fade(object);
    return out;
}
