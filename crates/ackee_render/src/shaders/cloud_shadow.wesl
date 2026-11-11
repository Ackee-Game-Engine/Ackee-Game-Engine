// The cloud shadow map (clouds.rs): what the deck leaves of the sun over each square of
// ground around the camera, as one `R8Unorm` texel per eight metres.
//
// A texel is a *column*, not a point: the fragment stands at the middle of its square on the
// ground and asks `cloud_sun_transmittance` how much of the sun reaches it through the slab.
// Six steps of the weather map up the sun ray, and nothing of the shape or detail volumes --
// a cloud's billows are half a kilometre above the ground they shade, and the edges they would
// put in the shadow have been carried away by that distance long before it arrives.
//
// **Both tiers render it, with this shader.** That is what makes "the two tiers' shadow maps
// agree" a fact about arithmetic rather than a hope about two models: the map is the same
// field, sampled the same way, and the only thing a tier changes is what is drawn in the sky
// above it. The Downlevel tier has no sampled-texture slot left in the forward pass to read
// the map back with (`tests/binding_budget.rs`), so its shading calls the same function this
// pass calls, per pixel, and gets the same answer without the map in between.

import package::common::clouds::{cloud_field, cloud_sun_transmittance, has_clouds};

struct ShadowUniform {
    // x: the deck's bottom in metres, y: its top, z: how dense it is, w: 1 while there is a
    // deck at all
    slab: vec4<f32>,
    // xy: how far the weather map has scrolled, z: how wide a cloud feature is, w: coverage
    weather: vec4<f32>,
    // z: how hard it is raining (x and y are the shape frequencies, which this pass has no
    // volume to apply them to), w: the seconds on the weather's clock
    detail: vec4<f32>,
    // xyz: the direction towards the sun
    sun: vec4<f32>,
    // xy: the map's (-X, -Z) corner in world space, z: how wide it is in metres, w: its size
    // in texels
    window: vec4<f32>,
};

@group(0) @binding(0) var<uniform> shadow: ShadowUniform;

struct FullscreenOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> FullscreenOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: FullscreenOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_cloud_shadow(in: FullscreenOut) -> @location(0) vec4<f32> {
    if !has_clouds(shadow.slab) {
        return vec4<f32>(1.0);
    }
    let field = cloud_field(shadow.slab, shadow.weather, shadow.detail);
    // Where this texel stands on the ground. The map looks straight down, so u runs east and
    // v runs south, which is the same way round the rain occlusion map is drawn.
    let world = shadow.window.xy + in.uv * shadow.window.z;
    let ground = vec3<f32>(world.x, field.bottom, world.y);
    return vec4<f32>(cloud_sun_transmittance(field, ground, shadow.sun.xyz));
}
