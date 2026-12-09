// A scope's lens (scope.rs, ADR 0154): the lens's own picture of the scene laid into the lit
// frame as a circle, before the exposure, the bloom and the tonemapping, which then develop
// the lens and the frame round it alike.
//
// The lens's target is square and as many pixels across as the lens is on the frame, so a
// pixel of the frame takes the lens's texel under it nearly one for one. The edge is a ramp
// over the feather's share of the radius, or, with no feather, over the one pixel the edge
// crosses, so a hard edge is not a jagged one.

struct Lens {
    // xy: the lens's centre in the frame's pixels, z: its radius in pixels, w: the feather's
    // share of the radius, 0 to 1
    placement: vec4<f32>,
};

@group(0) @binding(0) var<uniform> lens: Lens;
@group(0) @binding(1) var lens_picture: texture_2d<f32>;
@group(0) @binding(2) var lens_sampler: sampler;

struct LensOut {
    @builtin(position) position: vec4<f32>,
};

@vertex
fn vs_lens(@builtin(vertex_index) index: u32) -> LensOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: LensOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    return out;
}

@fragment
fn fs_lens(in: LensOut) -> @location(0) vec4<f32> {
    let radius = max(lens.placement.z, 1e-3);
    // Across the lens, -1 to 1 from its left and top.
    let across = (in.position.xy - lens.placement.xy) / radius;
    let reach = length(across);
    let feather = lens.placement.w;
    var cover = clamp((1.0 - reach) * radius + 0.5, 0.0, 1.0);
    if feather > 0.0 {
        cover = 1.0 - smoothstep(1.0 - feather, 1.0, reach);
    }
    if cover <= 0.0 {
        discard;
    }
    let uv = across * 0.5 + vec2<f32>(0.5);
    let colour = textureSampleLevel(lens_picture, lens_sampler, uv, 0.0).rgb;
    return vec4<f32>(colour, cover);
}
