// Lens flares (flares.rs, Phase 63a): each element a quad on the line from its light through
// the centre of the screen, added to the lit frame. Hidden is read per pixel from depth round
// the light, and a sun's flare fades through the cloud deck.

import package::common::clouds::{cloud_field, cloud_sun_transmittance, has_clouds};

struct Flares {
    // x: width over height; y: 1 to read the pyramid; z: 1 for a metered exposure; w: the
    // manual exposure
    params: vec4<f32>,
    camera: vec4<f32>,
    cloud_slab: vec4<f32>,
    cloud_weather: vec4<f32>,
    cloud_detail: vec4<f32>,
};

@group(0) @binding(0) var<uniform> flares: Flares;
// The depth target, bound as an unfilterable float texture rather than a depth texture: wgpu's
// GL backend can neither load from a depth texture nor sample one without a comparison.
@group(0) @binding(1) var scene_depth: texture_2d<f32>;
// Each level the furthest depth of its cells (hzb.wgsl).
@group(0) @binding(2) var depth_pyramid: texture_2d<f32>;
// 1 x 1: red is log2 of the metered exposure.
@group(0) @binding(3) var metered_exposure: texture_2d<f32>;

struct Element {
    // xy: centre (NDC); z: radius as a share of the screen's height; w: softness
    @location(0) shape: vec4<f32>,
    // rgb: colour; w: a ring's width over its radius, 0 for a disc
    @location(1) color: vec4<f32>,
    // xy: the light (NDC); z: its depth; w: 1 where clouds fade it
    @location(2) source: vec4<f32>,
    // xyz: towards a directional light
    @location(3) towards: vec4<f32>,
};

struct FlareOut {
    @builtin(position) clip: vec4<f32>,
    // From -1 to 1 across the quad.
    @location(0) corner: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) source: vec4<f32>,
    @location(3) @interpolate(flat) softness: f32,
};

@vertex
fn vs_flare(@builtin(vertex_index) index: u32, element: Element) -> FlareOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let corner = corners[index];
    // A share of the screen's height is twice that in NDC, and narrower across.
    let radius = element.shape.z * 2.0;
    let offset = corner * vec2<f32>(radius / flares.params.x, radius);
    var out: FlareOut;
    out.clip = vec4<f32>(element.shape.xy + offset, 0.0, 1.0);
    out.corner = corner;
    var color = element.color;
    if element.source.w > 0.5 {
        let field = cloud_field(flares.cloud_slab, flares.cloud_weather, flares.cloud_detail);
        if has_clouds(flares.cloud_slab) {
            let transmittance = cloud_sun_transmittance(field, flares.camera.xyz, element.towards.xyz);
            color = vec4<f32>(color.rgb * transmittance, color.w);
        }
    }
    out.color = color;
    out.source = element.source;
    out.softness = element.shape.w;
    return out;
}

// How much of the light is in sight: sixteen taps round it, each where the scene is no nearer.
fn flare_visibility(source: vec4<f32>) -> f32 {
    let size = vec2<f32>(textureDimensions(scene_depth));
    let centre = (source.xy * vec2<f32>(0.5, -0.5) + 0.5) * size;
    // The taps reach a hundredth of the screen's height either side.
    let reach = max(size.y * 0.01, 2.0);
    let use_pyramid = flares.params.y > 0.5;
    let levels = textureNumLevels(depth_pyramid);
    // Signed, which GLSL's texture queries want.
    let level = i32(clamp(floor(log2(reach / 1.5)), 0.0, f32(levels - 1u)));
    let pyramid_size = vec2<f32>(textureDimensions(depth_pyramid, 0));
    // A directional light is at the far plane, which only sky reaches.
    let needed = select(source.z, 1.0, source.z >= 1.0) - 1.0e-6;
    var seen = 0.0;
    for (var j = 0; j < 4; j += 1) {
        for (var i = 0; i < 4; i += 1) {
            let offset = (vec2<f32>(f32(i), f32(j)) - 1.5) / 1.5 * reach;
            let p = clamp(centre + offset, vec2<f32>(0.0), size - 1.0);
            var depth: f32;
            if use_pyramid {
                let q = vec2<i32>(p / size * pyramid_size) >> vec2<u32>(u32(level));
                let cells = vec2<i32>(textureDimensions(depth_pyramid, level)) - 1;
                depth = textureLoad(depth_pyramid, clamp(q, vec2<i32>(0), cells), level).r;
            } else {
                depth = textureLoad(scene_depth, vec2<i32>(p), 0).r;
            }
            seen += select(0.0, 1.0, depth >= needed);
        }
    }
    return seen / 16.0;
}

fn flare_exposure() -> f32 {
    if flares.params.z > 0.5 {
        return exp2(textureLoad(metered_exposure, vec2<i32>(0, 0), 0).r);
    }
    return flares.params.w;
}

@fragment
fn fs_flare(in: FlareOut) -> @location(0) vec4<f32> {
    let d = length(in.corner);
    if d >= 1.0 {
        discard;
    }
    var shape: f32;
    if in.color.w > 0.0 {
        // A ring at the rim, as wide as asked, soft on both sides.
        let width = max(in.color.w, 0.01);
        shape = 1.0 - smoothstep(0.0, width, abs(d - (1.0 - width)));
    } else if in.softness >= 0.999 {
        // Soft to the centre: a glow.
        shape = (1.0 - d) * (1.0 - d);
    } else {
        shape = 1.0 - smoothstep(1.0 - in.softness, 1.0, d);
    }
    let visible = flare_visibility(in.source);
    if visible <= 0.0 {
        discard;
    }
    let light = in.color.rgb * shape * visible / max(flare_exposure(), 1.0e-6);
    return vec4<f32>(light, 0.0);
}
