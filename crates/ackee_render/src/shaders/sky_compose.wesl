// A sky blend's specular cube, a face and a mip at a time (Phase 50d): the two skies'
// prefiltered cubes, each tinted, mixed by how far the blend has come.
//
// Prefiltering is linear, so the mix of two prefiltered cubes is the prefiltered mix of the two
// skies: this is the IBL of the sky half way between them, made in a few hundred microseconds
// rather than re-derived. Both tiers draw it the same way, with fragment passes into the
// target's faces and mips.

struct Compose {
    // x: the face, y: the target mip's size in texels, z: the first sky's mip for this
    // roughness, w: the second's
    face: vec4<f32>,
    // rgb: the first sky's tint, w: how much of the second there is, 0 to 1
    tint_a: vec4<f32>,
    // rgb: the second sky's tint
    tint_b: vec4<f32>,
};

@group(0) @binding(0) var<uniform> compose: Compose;
@group(0) @binding(1) var sky_a: texture_cube<f32>;
@group(0) @binding(2) var sky_b: texture_cube<f32>;
@group(0) @binding(3) var compose_sampler: sampler;

@vertex
fn vs_compose(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

// The direction through a face coordinate, u and v in -1..1 (v down): `face_direction` in
// `ackee_asset::environment`, which is how the GPU lays a cube map out.
fn face_direction(face: u32, u: f32, v: f32) -> vec3<f32> {
    switch face {
        case 0u: { return vec3<f32>(1.0, -v, -u); }
        case 1u: { return vec3<f32>(-1.0, -v, u); }
        case 2u: { return vec3<f32>(u, 1.0, v); }
        case 3u: { return vec3<f32>(u, -1.0, -v); }
        case 4u: { return vec3<f32>(u, -v, 1.0); }
        default: { return vec3<f32>(-u, -v, -1.0); }
    }
}

@fragment
fn fs_compose(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = position.xy / compose.face.y * 2.0 - 1.0;
    let d = normalize(face_direction(u32(compose.face.x), uv.x, uv.y));
    let a = textureSampleLevel(sky_a, compose_sampler, d, compose.face.z).rgb * compose.tint_a.rgb;
    let b = textureSampleLevel(sky_b, compose_sampler, d, compose.face.w).rgb * compose.tint_b.rgb;
    return vec4<f32>(mix(a, b, compose.tint_a.w), 1.0);
}
