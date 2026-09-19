// Skinning into the geometry arena (ray_scene.rs), so a character can be traced.
//
// The forward pass skins in the vertex shader and never keeps the result: there is nothing to
// keep it in, and nothing that would read it. A ray has no vertex shader. So a skinned mesh
// that joins the ray scene gets a second range in the arena of its own -- one per entity and
// primitive, since two characters in different poses are different geometry -- and this pass
// fills it each frame from the bind-pose vertices and the entity's joint palette. The BLAS
// over that range is then refitted rather than rebuilt, which is what makes it affordable.
//
// The palette holds model-space matrices, the same ones the vertex shader blends, so the
// vertices written here are in the object's space and the TLAS instance carries the model
// matrix. Positions go through the blended matrix; normals and tangents through its rotation.
// A non-uniformly scaled joint would want the inverse transpose, which a skinned character
// does not have and which would cost a matrix inverse a vertex.

struct SkinParams {
    // x: the mesh's first vertex in the arena, y: this instance's first, z: the vertex count
    range: vec4<u32>,
};

// MAX_JOINTS in components.rs. Tracing is a Full-tier feature, so the palette is the same
// storage block the vertex shaders read and there is no downlevel spelling of it.
struct Joints {
    matrices: array<mat4x4<f32>, 256>,
};

@group(0) @binding(0) var<uniform> params: SkinParams;
@group(0) @binding(1) var<storage, read_write> vertices: array<f32>;
// The mesh's joint indices and weights: twelve words a vertex, the four-influence set then the
// second one (two packed `u16x4` and four floats each; SkinVertex in renderer.rs).
@group(0) @binding(2) var<storage, read> skin: array<u32>;
@group(0) @binding(3) var<storage, read> joints: Joints;

// ARENA_VERTEX_FLOATS in ray_scene.rs.
const FLOATS: u32 = 14u;

// Words of `skin` a vertex takes.
const SKIN_WORDS: u32 = 12u;

// One set of four influences, unpacked from `skin` at `at`.
fn influence(at: u32) -> mat4x4<f32> {
    let packed = vec2<u32>(skin[at], skin[at + 1u]);
    let index = vec4<u32>(
        packed.x & 0xffffu,
        packed.x >> 16u,
        packed.y & 0xffffu,
        packed.y >> 16u,
    );
    let weight = vec4<f32>(
        bitcast<f32>(skin[at + 2u]),
        bitcast<f32>(skin[at + 3u]),
        bitcast<f32>(skin[at + 4u]),
        bitcast<f32>(skin[at + 5u]),
    );
    return joints.matrices[index.x] * weight.x
        + joints.matrices[index.y] * weight.y
        + joints.matrices[index.z] * weight.z
        + joints.matrices[index.w] * weight.w;
}

@compute @workgroup_size(64)
fn cs_skin(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.range.z {
        return;
    }
    let source = (params.range.x + id.x) * FLOATS;
    let destination = (params.range.y + id.x) * FLOATS;

    let at = id.x * SKIN_WORDS;
    let deform = influence(at) + influence(at + 6u);

    let position = vec3<f32>(vertices[source], vertices[source + 1u], vertices[source + 2u]);
    let normal = vec3<f32>(vertices[source + 3u], vertices[source + 4u], vertices[source + 5u]);
    let tangent = vec3<f32>(vertices[source + 8u], vertices[source + 9u], vertices[source + 10u]);

    let posed = (deform * vec4<f32>(position, 1.0)).xyz;
    let posed_normal = normalize((deform * vec4<f32>(normal, 0.0)).xyz);
    let posed_tangent = normalize((deform * vec4<f32>(tangent, 0.0)).xyz);

    vertices[destination] = posed.x;
    vertices[destination + 1u] = posed.y;
    vertices[destination + 2u] = posed.z;
    vertices[destination + 3u] = posed_normal.x;
    vertices[destination + 4u] = posed_normal.y;
    vertices[destination + 5u] = posed_normal.z;
    // The UVs, the bitangent sign and the second UV set ride along unchanged.
    vertices[destination + 6u] = vertices[source + 6u];
    vertices[destination + 7u] = vertices[source + 7u];
    vertices[destination + 8u] = posed_tangent.x;
    vertices[destination + 9u] = posed_tangent.y;
    vertices[destination + 10u] = posed_tangent.z;
    vertices[destination + 11u] = vertices[source + 11u];
    vertices[destination + 12u] = vertices[source + 12u];
    vertices[destination + 13u] = vertices[source + 13u];
}
