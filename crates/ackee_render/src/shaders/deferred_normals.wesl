// deferred_normals: the G-buffer's shading normal and roughness into the pre-pass's normal
// target (Phase 72 D5, ADR 0069), after the decals and the weather, so the screen-space and
// traced reflections, which read that target, see what the lighting pass lights: decals,
// puddle ripples, snow and detail normals included, which the pre-pass never had.
//
// A fullscreen triangle writing red, green and blue only: the alpha is the diffusion profile's
// code, which the subsurface blur reads and which this leaves alone. A pixel with no deferred
// surface (the background, or a surface the forward pass draws after the lighting) keeps what
// the pre-pass wrote.

import package::common::gbuffer::{MODEL_NONE, MODEL_UNLIT, gb_unpack_normal, gb_unpack_unorm};
import package::common::octahedral::octahedral_encode;

@group(0) @binding(0) var gbuffer_1: texture_2d<u32>;
@group(0) @binding(1) var gbuffer_4: texture_2d<u32>;

struct FullscreenOut {
    @builtin(position) position: vec4<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> FullscreenOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: FullscreenOut;
    out.position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    return out;
}

@fragment
fn fs_normals(in: FullscreenOut) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(in.position.xy);
    let w4 = textureLoad(gbuffer_4, texel, 0).r;
    let model = w4 & 15u;
    if model == MODEL_NONE || model == MODEL_UNLIT {
        discard;
    }
    let w1 = textureLoad(gbuffer_1, texel, 0).r;
    let normal = gb_unpack_normal(w1, 12u);
    let roughness = gb_unpack_unorm(w1, 24u, 8u);
    return vec4<f32>(octahedral_encode(normal), roughness, 0.0);
}
