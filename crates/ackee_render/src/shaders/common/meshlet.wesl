// What the GPU-driven meshlet path shares between its culling passes and its draws
// (meshlets.rs): the arena tables, a meshlet's descriptor, and the vertex behind a
// (meshlet, triangle, corner) triple.
//
// The forward shader is handed a mesh: a vertex buffer is bound and `vertex_index` picks a
// vertex out of it. A meshlet draw is handed nothing. The GPU decided which meshlets survive
// after the frame was recorded, so a draw covers many meshes at once and every vertex has to
// be found by arithmetic:
//
//   instance_index -> a visible (instance, meshlet) pair the cull appended
//   pair -> the instance's object (its model matrix) and the meshlet's descriptor
//   vertex_index  -> the triangle within the meshlet and the corner within the triangle
//   corner -> a local index -> the mesh's vertex index -> the arena vertex
//
// Every table is the geometry arena's (geometry.rs), so one copy of a mesh serves this path
// and the ray scene both.

// Must match `MeshletGpu` in meshlets.rs.
struct Meshlet {
    center: vec3<f32>,
    radius: f32,
    cone_axis: vec3<f32>,
    // dot(axis, view direction) above this means every triangle faces away. 1 never culls.
    cone_cutoff: f32,
    // Into the meshlet vertex table.
    vertex_offset: u32,
    // Into the meshlet triangle table, counted in bytes.
    triangle_offset: u32,
    vertex_count: u32,
    triangle_count: u32,
};

// Must match `InstanceGpu` in meshlets.rs: one static draw the GPU may cull.
struct MeshletInstance {
    // xyz: the mesh's local bounds; w unused
    bounds_min: vec4<f32>,
    bounds_max: vec4<f32>,
    // x: the object index (its model matrix), y: the mesh's first arena vertex,
    // z: its first meshlet in the arena, w: how many meshlets it has
    data: vec4<u32>,
    // x: the bucket this draw belongs to, y: flags, zw: unused
    extra: vec4<u32>,
};

// A material that is alpha tested or drawn from both sides has triangles facing the viewer
// whatever its normals say, so the cone test is skipped for it.
const MESHLET_NO_CONE_CULL: u32 = 1u;
// A draw in a room the frame's rooms and portals culled (ADR 0064): the camera's view drops it
// before anything else, and the sun's cascades cull and draw it as any other.
const MESHLET_SUN_ONLY: u32 = 2u;

// A visible pair the meshlet cull appended: x is the instance, y is the meshlet within it.
alias VisibleMeshlet = vec2<u32>;

// Floats per arena vertex (ARENA_VERTEX_FLOATS in geometry.rs).
const MESHLET_VERTEX_FLOATS: u32 = 14u;
// Triangles a meshlet holds at most (MESHLET_MAX_TRIANGLES in ackee_asset::meshlets); a draw
// covers this many triangles per meshlet and folds away the ones a meshlet has not got.
const MESHLET_MAX_TRIANGLES: u32 = 124u;

struct MeshletVertex {
    position: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    tangent: vec4<f32>,
    uv1: vec2<f32>,
};

// One local index out of a triangle-table word, which packs four of them a byte each.
fn meshlet_local_index(word: u32, at: u32) -> u32 {
    return (word >> ((at % 4u) * 8u)) & 0xffu;
}

// The eight corners of a local box under a model matrix, as a world-space sphere. Conservative:
// the sphere is around the transformed corners, so a stretched or sheared box still fits.
fn meshlet_world_sphere(model: mat4x4<f32>, low: vec3<f32>, high: vec3<f32>) -> vec4<f32> {
    var least = vec3<f32>(1e30);
    var most = vec3<f32>(-1e30);
    for (var corner = 0u; corner < 8u; corner++) {
        let local = vec3<f32>(
            select(low.x, high.x, (corner & 1u) != 0u),
            select(low.y, high.y, (corner & 2u) != 0u),
            select(low.z, high.z, (corner & 4u) != 0u),
        );
        let world = (model * vec4<f32>(local, 1.0)).xyz;
        least = min(least, world);
        most = max(most, world);
    }
    let center = (least + most) * 0.5;
    return vec4<f32>(center, length(most - center));
}

// The largest the model matrix scales any axis, which is what a local radius becomes in the
// world. Taking the largest keeps a non-uniform scale conservative.
fn meshlet_model_scale(model: mat4x4<f32>) -> f32 {
    return sqrt(max(
        max(dot(model[0].xyz, model[0].xyz), dot(model[1].xyz, model[1].xyz)),
        dot(model[2].xyz, model[2].xyz),
    ));
}

// Whether a world-space sphere is inside, or crossing, all six planes. The planes' normals are
// unit length (`Frustum::sphere_planes`), which is what lets a radius be compared with them.
fn meshlet_in_frustum(planes: array<vec4<f32>, 6>, sphere: vec4<f32>) -> bool {
    var inside = true;
    for (var p = 0u; p < 6u; p++) {
        let plane = planes[p];
        inside = inside && dot(plane.xyz, sphere.xyz) + plane.w >= -sphere.w;
    }
    return inside;
}

// Whether every triangle of a meshlet faces away from `camera`.
//
// The cone is exact for a viewer at one point looking at one point. A cluster has extent, so
// the cutoff is widened by the angle its sphere subtends from the camera: a wider cutoff is
// harder to beat, so the test culls less and never culls a meshlet a viewer can see. Very
// close to the cluster the widening exceeds 1 and nothing is culled, which is correct — from
// inside a sphere every direction is possible.
//
// Everything here is in the mesh's own space: the axis, cutoff, centre and radius as they were
// cooked, and the camera brought into that space (`meshlet_local_camera`). A cone does not
// survive being carried into the world. A stretched model turns each normal by a different
// amount, so the axis the model matrix gives is not the one the normals have, and the cooked
// cutoff is no longer their spread. Which side of a triangle a point is on is the same in
// either space, so the test is made where the cone is still true.
fn meshlet_cone_culled(
    axis: vec3<f32>,
    cutoff: f32,
    center: vec3<f32>,
    radius: f32,
    camera: vec3<f32>,
) -> bool {
    let to_cluster = center - camera;
    let distance = length(to_cluster);
    if distance <= radius {
        return false;
    }
    return dot(to_cluster / distance, axis) > cutoff + radius / distance;
}

// A world-space point in the mesh's own space. `normal_matrix` is the inverse transpose of
// `model`, so its upper three by three, transposed, is the inverse the point needs; its fourth
// row and column carry other things and are not read (ObjectUniform in gpu_scene.rs).
fn meshlet_local_camera(
    model: mat4x4<f32>,
    normal_matrix: mat4x4<f32>,
    camera: vec3<f32>,
) -> vec3<f32> {
    let from_origin = camera - model[3].xyz;
    return vec3<f32>(
        dot(normal_matrix[0].xyz, from_origin),
        dot(normal_matrix[1].xyz, from_origin),
        dot(normal_matrix[2].xyz, from_origin),
    );
}

// Whether a model matrix mirrors what it places. A mirrored model takes the vertex path,
// through pipelines whose front face is clockwise (`PipelineKey::mirrored` in renderer.rs), so
// none of its meshlets reaches the cull; should one ever, its triangles wind the other way on
// screen, the faces its cones call hidden are the ones the rasterizer keeps, and the cone test
// is left out for it.
fn meshlet_mirrored(model: mat4x4<f32>) -> bool {
    return determinant(mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz)) < 0.0;
}
