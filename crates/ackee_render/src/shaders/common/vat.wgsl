// Vertex animation textures (vat.rs), shared by the VAT forward, shadow and motion shaders:
// the baked set (group 2) and where an instance's vertices land.

struct VatSet {
    // x: vertices a frame, y: the textures' width, z: frames in all
    info: vec4<u32>,
};

@group(2) @binding(0) var<uniform> vat: VatSet;
// Texel `frame * vertices + vertex`, row by row: xyz position (w 1) and normal (w 0), in the
// mesh's space.
@group(2) @binding(1) var vat_positions: texture_2d<f32>;
@group(2) @binding(2) var vat_normals: texture_2d<f32>;

struct VatVertex {
    @builtin(vertex_index) index: u32,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // xyz: tangent, w: bitangent sign
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
    // xyz: the instance's origin in world space, w: its scale
    @location(7) placement: vec4<f32>,
    // The instance's rotation, a unit quaternion (xyz, w)
    @location(8) rotation: vec4<f32>,
    // x: the frame before, y: the frame after, z: how far between them, w: how far it has
    // faded out towards its impostor (0 whole, Phase 67c)
    @location(9) frames: vec4<f32>,
    // The same two, last frame
    @location(10) previous_placement: vec4<f32>,
    @location(11) previous_frames: vec4<f32>,
};

fn rotate_by(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

fn vat_texel(frame: f32, vertex: u32) -> vec2<i32> {
    let last = max(vat.info.z, 1u) - 1u;
    let i = min(u32(frame), last) * vat.info.x + vertex;
    return vec2<i32>(i32(i % vat.info.y), i32(i / vat.info.y));
}

// The vertex's position in the mesh's space, between the instance's two frames.
fn vat_local_position(v: VatVertex, frames: vec4<f32>) -> vec3<f32> {
    let a = textureLoad(vat_positions, vat_texel(frames.x, v.index), 0).xyz;
    let b = textureLoad(vat_positions, vat_texel(frames.y, v.index), 0).xyz;
    return mix(a, b, frames.z);
}

fn vat_local_normal(v: VatVertex) -> vec3<f32> {
    let a = textureLoad(vat_normals, vat_texel(v.frames.x, v.index), 0).xyz;
    let b = textureLoad(vat_normals, vat_texel(v.frames.y, v.index), 0).xyz;
    let n = mix(a, b, v.frames.z);
    return select(vec3<f32>(0.0, 1.0, 0.0), normalize(n), dot(n, n) > 1e-12);
}

fn vat_place(placement: vec4<f32>, rotation: vec4<f32>, local: vec3<f32>) -> vec3<f32> {
    return placement.xyz + rotate_by(rotation, local * placement.w);
}

// Where the vertex is now, in world space.
fn vat_world(v: VatVertex) -> vec3<f32> {
    return vat_place(v.placement, v.rotation, vat_local_position(v, v.frames));
}

// Where it was last frame (the rotation is taken as unchanged).
fn vat_previous_world(v: VatVertex) -> vec3<f32> {
    return vat_place(v.previous_placement, v.rotation, vat_local_position(v, v.previous_frames));
}

// Whether a member fading out towards its impostor keeps this pixel: the cells below its fade
// of the 4x4 ordered dither every fade shares (`dither_threshold` in
// common/forward_shading.wgsl), so the impostor's complementary fade covers the rest.
fn vat_keeps(pixel: vec2<f32>, fade: f32) -> bool {
    if fade >= 1.0 {
        return true;
    }
    let x = u32(pixel.x) & 3u;
    let y = u32(pixel.y) & 3u;
    var bayer = array<f32, 16>(
        0.0, 8.0, 2.0, 10.0,
        12.0, 4.0, 14.0, 6.0,
        3.0, 11.0, 1.0, 9.0,
        15.0, 7.0, 13.0, 5.0,
    );
    return (bayer[y * 4u + x] + 0.5) / 16.0 < fade;
}

// The world normal now. Scaling is uniform, so turning it is enough.
fn vat_world_normal(v: VatVertex) -> vec3<f32> {
    return rotate_by(v.rotation, vat_local_normal(v));
}
