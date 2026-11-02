// The frame's one skinning pass (skinning.rs): blendshapes, then skinning, into the geometry
// arena.
//
// A vertex shader can skin a mesh, and did, but it skins it once per pass: the forward draw,
// each shadow cascade, the depth pre-pass and the spot lights all pay for the same deformation.
// A ray pays differently and worse -- it has no vertex shader at all, so Phase 16 gave a traced
// character a posed copy in the arena and a compute pass of its own. This is that pass
// generalised: every skinned draw is posed once, here, and what comes out is an ordinary
// unskinned mesh that the raster passes draw, the cascades draw again and the acceleration
// structure is refitted over. Skinning costs one pass over the vertices instead of one per
// view.
//
// The palette holds model-space matrices, the same ones the vertex shader blends, so the
// vertices written here are in the object's space and the draw still carries the model matrix.
// Normals and tangents go through the deformation without being normalized, exactly as the
// vertex path leaves them: everything downstream normalizes after interpolating, and a
// normalize here would be a difference between the two paths for nothing.
//
// One dispatch covers every instance of one mesh (a crowd is one dispatch, not a hundred),
// which is why the per-instance numbers are a table rather than a uniform: the invocation
// works out which copy it belongs to from its own index.
//
// Alongside the copy, the positions alone are written to one of two small buffers the pass
// alternates between. The one it did not write this frame holds last frame's pose, which is
// where a character's own motion vectors come from: the model matrix says only where it stood.
// Three floats a vertex rather than a second whole copy, because that is all the pre-pass asks
// for, and a second whole copy of a crowd is a hundred megabytes of arena.

// The dispatch: one group of instances sharing a mesh.
struct SkinGroup {
    // x: the group's first instance in the table, y: vertices in one copy, z: instances in the
    // group, w: unused.
    range: vec4<u32>,
};

// One posed copy: where it comes from, where it goes, and what it is posed by.
struct SkinInstance {
    // The mesh's first vertex in the arena, and this copy's.
    source: u32,
    destination: u32,
    // The first matrix of this instance's palette, counted in matrices, and the first of its
    // morph weights, counted in floats.
    palette: u32,
    weights: u32,
    // FLAG_SKIN, FLAG_DUAL_QUATERNION and FLAG_MORPH below.
    flags: u32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
};

@group(0) @binding(0) var<uniform> group: SkinGroup;
@group(0) @binding(1) var<storage, read_write> vertices: array<f32>;
@group(0) @binding(2) var<storage, read> instances: array<SkinInstance>;
// Every character's palette in the frame, as one array of matrices.
@group(0) @binding(3) var<storage, read> palettes: array<mat4x4<f32>>;
// Every morphing entity's weights, indexed the way the model's morph names are.
@group(0) @binding(4) var<storage, read> morph_weights: array<f32>;
// The mesh's joint indices and weights: eighteen words a vertex, the first four influences, the
// second four and the third (two packed `u16x4` and four floats each; SkinVertex in
// renderer.rs). The third set is zeros for every mesh bound to eight joints or fewer.
@group(0) @binding(5) var<storage, read> skin: array<u32>;
// The mesh's morph records, sorted by vertex: RECORD_FLOATS floats each.
@group(0) @binding(6) var<storage, read> morph_records: array<f32>;
// Two words a vertex: where that vertex's records start and how many it has.
@group(0) @binding(7) var<storage, read> morph_ranges: array<u32>;
// This frame's posed positions on their own, three floats a vertex, at the same index the copy
// has in the arena. The pre-pass reads the other one of these next frame: motion vectors are
// the only thing that wants last frame's pose, and they want only where it was.
@group(0) @binding(8) var<storage, read_write> positions: array<f32>;

// ARENA_VERTEX_FLOATS in geometry.rs.
const FLOATS: u32 = 14u;
// Words of `skin` a vertex takes.
const SKIN_WORDS: u32 = 18u;
// Floats a morph record takes: the weight slot, then the position, normal and tangent deltas.
const RECORD_FLOATS: u32 = 10u;

const FLAG_SKIN: u32 = 1u;
const FLAG_DUAL_QUATERNION: u32 = 2u;
const FLAG_MORPH: u32 = 4u;

// One set of four influences as a blended matrix.
fn influence(at: u32, palette: u32) -> mat4x4<f32> {
    let packed = vec2<u32>(skin[at], skin[at + 1u]);
    let index = vec4<u32>(
        packed.x & 0xffffu,
        packed.x >> 16u,
        packed.y & 0xffffu,
        packed.y >> 16u,
    ) + vec4<u32>(palette);
    let weight = vec4<f32>(
        bitcast<f32>(skin[at + 2u]),
        bitcast<f32>(skin[at + 3u]),
        bitcast<f32>(skin[at + 4u]),
        bitcast<f32>(skin[at + 5u]),
    );
    return palettes[index.x] * weight.x
        + palettes[index.y] * weight.y
        + palettes[index.z] * weight.z
        + palettes[index.w] * weight.w;
}

// The rotation of a joint matrix as a quaternion (x, y, z, w).
//
// The columns are normalized first, so a joint carrying scale still yields a rotation rather
// than something that is not one: dual quaternions have no room for scale, which is the price
// of what they buy.
fn matrix_quaternion(m: mat4x4<f32>) -> vec4<f32> {
    let x = normalize(m[0].xyz);
    let y = normalize(m[1].xyz);
    let z = normalize(m[2].xyz);
    let trace = x.x + y.y + z.z;
    if trace > 0.0 {
        let s = sqrt(trace + 1.0) * 2.0;
        return vec4<f32>((y.z - z.y) / s, (z.x - x.z) / s, (x.y - y.x) / s, 0.25 * s);
    }
    if x.x > y.y && x.x > z.z {
        let s = sqrt(1.0 + x.x - y.y - z.z) * 2.0;
        return vec4<f32>(0.25 * s, (y.x + x.y) / s, (z.x + x.z) / s, (y.z - z.y) / s);
    }
    if y.y > z.z {
        let s = sqrt(1.0 + y.y - x.x - z.z) * 2.0;
        return vec4<f32>((y.x + x.y) / s, 0.25 * s, (z.y + y.z) / s, (z.x - x.z) / s);
    }
    let s = sqrt(1.0 + z.z - x.x - y.y) * 2.0;
    return vec4<f32>((z.x + x.z) / s, (z.y + y.z) / s, 0.25 * s, (x.y - y.x) / s);
}

fn quaternion_multiply(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(
        a.w * b.xyz + b.w * a.xyz + cross(a.xyz, b.xyz),
        a.w * b.w - dot(a.xyz, b.xyz),
    );
}

fn quaternion_rotate(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}

// A joint matrix as a unit dual quaternion: the rotation, and half the translation carried
// through it.
fn matrix_dual_quaternion(m: mat4x4<f32>) -> mat2x4<f32> {
    let real = matrix_quaternion(m);
    let dual = 0.5 * quaternion_multiply(vec4<f32>(m[3].xyz, 0.0), real);
    return mat2x4<f32>(real, dual);
}

// One set of four influences blended as dual quaternions. `pivot` is the hemisphere every
// quaternion is brought into: two unit quaternions a shoulder apart can be each other's
// negatives, and averaging those cancels the rotation instead of blending it.
fn blend_influence(at: u32, palette: u32, pivot: vec4<f32>) -> mat2x4<f32> {
    let packed = vec2<u32>(skin[at], skin[at + 1u]);
    let index = vec4<u32>(
        packed.x & 0xffffu,
        packed.x >> 16u,
        packed.y & 0xffffu,
        packed.y >> 16u,
    ) + vec4<u32>(palette);
    let weight = vec4<f32>(
        bitcast<f32>(skin[at + 2u]),
        bitcast<f32>(skin[at + 3u]),
        bitcast<f32>(skin[at + 4u]),
        bitcast<f32>(skin[at + 5u]),
    );
    var total = mat2x4<f32>(vec4<f32>(0.0), vec4<f32>(0.0));
    for (var i = 0u; i < 4u; i = i + 1u) {
        let w = weight[i];
        if w == 0.0 {
            continue;
        }
        let dq = matrix_dual_quaternion(palettes[index[i]]);
        let signed = select(-w, w, dot(dq[0], pivot) >= 0.0);
        total[0] = total[0] + dq[0] * signed;
        total[1] = total[1] + dq[1] * signed;
    }
    return total;
}

// Whether a set of four influences carries any weight. The third set is added only where it
// does, so that a vertex bound to eight joints or fewer is exactly the sum it always was.
fn weighted(at: u32) -> bool {
    return skin[at + 2u] != 0u || skin[at + 3u] != 0u || skin[at + 4u] != 0u
        || skin[at + 5u] != 0u;
}

// The joint the hemisphere is chosen from: the first influence with a weight, which is the
// same joint for every vertex of a run and so keeps the blend stable across a surface.
fn pivot_quaternion(at: u32, palette: u32) -> vec4<f32> {
    for (var half = 0u; half < 3u; half = half + 1u) {
        let base = at + half * 6u;
        let packed = vec2<u32>(skin[base], skin[base + 1u]);
        let index = array<u32, 4>(
            packed.x & 0xffffu,
            packed.x >> 16u,
            packed.y & 0xffffu,
            packed.y >> 16u,
        );
        for (var i = 0u; i < 4u; i = i + 1u) {
            if bitcast<f32>(skin[base + 2u + i]) != 0.0 {
                return matrix_quaternion(palettes[index[i] + palette]);
            }
        }
    }
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}

@compute @workgroup_size(64)
fn cs_skin(@builtin(global_invocation_id) id: vec3<u32>) {
    let count = group.range.y;
    let total = count * group.range.z;
    if id.x >= total {
        return;
    }
    // One flat index over (instance, vertex): every copy in a group holds the same mesh, so
    // the division is exact and no instance reads another's vertices.
    let instance = instances[group.range.x + id.x / count];
    let vertex = id.x % count;

    let source = (instance.source + vertex) * FLOATS;
    let destination = (instance.destination + vertex) * FLOATS;

    var position = vec3<f32>(vertices[source], vertices[source + 1u], vertices[source + 2u]);
    var normal = vec3<f32>(vertices[source + 3u], vertices[source + 4u], vertices[source + 5u]);
    var tangent = vec3<f32>(vertices[source + 8u], vertices[source + 9u], vertices[source + 10u]);

    // Blendshapes first: a face is shaped, and then the jaw that shaped it is posed. The other
    // order would pose the neutral face and add the open mouth in the neutral head's space.
    if (instance.flags & FLAG_MORPH) != 0u {
        let first = morph_ranges[vertex * 2u];
        let records = morph_ranges[vertex * 2u + 1u];
        for (var i = 0u; i < records; i = i + 1u) {
            let at = (first + i) * RECORD_FLOATS;
            let slot = bitcast<u32>(morph_records[at]);
            let weight = morph_weights[instance.weights + slot];
            if weight == 0.0 {
                continue;
            }
            position += vec3<f32>(
                morph_records[at + 1u],
                morph_records[at + 2u],
                morph_records[at + 3u],
            ) * weight;
            normal += vec3<f32>(
                morph_records[at + 4u],
                morph_records[at + 5u],
                morph_records[at + 6u],
            ) * weight;
            tangent += vec3<f32>(
                morph_records[at + 7u],
                morph_records[at + 8u],
                morph_records[at + 9u],
            ) * weight;
        }
    }

    if (instance.flags & FLAG_SKIN) != 0u {
        let at = vertex * SKIN_WORDS;
        if (instance.flags & FLAG_DUAL_QUATERNION) != 0u {
            // A forearm twisted a half turn loses its volume under a matrix blend -- the two
            // matrices average through the middle of the arm rather than round it. Dual
            // quaternions blend the screw motion instead, so the arm keeps its section.
            let pivot = pivot_quaternion(at, instance.palette);
            let first = blend_influence(at, instance.palette, pivot);
            let second = blend_influence(at + 6u, instance.palette, pivot);
            var blend = mat2x4<f32>(first[0] + second[0], first[1] + second[1]);
            if weighted(at + 12u) {
                let third = blend_influence(at + 12u, instance.palette, pivot);
                blend = mat2x4<f32>(blend[0] + third[0], blend[1] + third[1]);
            }
            let scale = length(blend[0]);
            if scale > 1e-6 {
                let real = blend[0] / scale;
                let dual = blend[1] / scale;
                let translation = 2.0 * (real.w * dual.xyz - dual.w * real.xyz
                    + cross(real.xyz, dual.xyz));
                position = quaternion_rotate(real, position) + translation;
                normal = quaternion_rotate(real, normal);
                tangent = quaternion_rotate(real, tangent);
            }
        } else {
            var deform = influence(at, instance.palette)
                + influence(at + 6u, instance.palette);
            if weighted(at + 12u) {
                deform = deform + influence(at + 12u, instance.palette);
            }
            position = (deform * vec4<f32>(position, 1.0)).xyz;
            normal = (deform * vec4<f32>(normal, 0.0)).xyz;
            tangent = (deform * vec4<f32>(tangent, 0.0)).xyz;
        }
    }

    let kept = (instance.destination + vertex) * 3u;
    positions[kept] = position.x;
    positions[kept + 1u] = position.y;
    positions[kept + 2u] = position.z;

    vertices[destination] = position.x;
    vertices[destination + 1u] = position.y;
    vertices[destination + 2u] = position.z;
    vertices[destination + 3u] = normal.x;
    vertices[destination + 4u] = normal.y;
    vertices[destination + 5u] = normal.z;
    // The UVs, the bitangent sign and the second UV set ride along unchanged.
    vertices[destination + 6u] = vertices[source + 6u];
    vertices[destination + 7u] = vertices[source + 7u];
    vertices[destination + 8u] = tangent.x;
    vertices[destination + 9u] = tangent.y;
    vertices[destination + 10u] = tangent.z;
    vertices[destination + 11u] = vertices[source + 11u];
    vertices[destination + 12u] = vertices[source + 12u];
    vertices[destination + 13u] = vertices[source + 13u];
}
