// The `RainOcclusion` debug view (precipitation.rs): the top-down depth map precipitation is
// kept out from under, drawn over the finished scene.
//
// North (-Z) is up, east (+X) is to the right and the camera is at the middle, so the square
// is the world the way a map of it would be drawn: white is high, black is low, and the deep
// blue is where the map found nothing at all, which is where a drop falls straight out of the
// bottom of the box. This is what the compute pass reads and nothing more, so what shows here
// is exactly what the simulation believes about the world above the rain.

import package::common::precipitation::PrecipitationField;

@group(0) @binding(0) var<uniform> field: PrecipitationField;
// The occlusion map as a plain float texture rather than as `texture_depth_2d`, although the
// texture behind it is `Depth32Float` either way.
//
// WebGPU lets a depth format be bound as `unfilterable-float`, and this view is the only one
// of the map that takes that option: naga's GLSL back end has no translation for a
// `textureLoad` from a depth image -- GLSL's `sampler2DShadow` is a compared sampler and has
// no `texelFetch` -- so the Downlevel tier could not create this pipeline at all, and every
// sample under `scripts/downlevel-gl.sh` panicked before it drew a frame. As `texture_2d<f32>`
// the same fetch is a `texelFetch` on a `sampler2D`, which every target has. The value read is
// the same depth; only the declaration changed, so the Full tier's picture is unmoved.
//
// The simulation's own read (`precipitation_sim.wgsl`) keeps the depth declaration: it is a
// compute pass, which is a thing the Downlevel tier does not have.
@group(0) @binding(1) var occlusion_map: texture_2d<f32>;

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_occlusion(@builtin(vertex_index) index: u32) -> VertexOut {
    // One triangle over the whole target.
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VertexOut;
    out.clip_position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
    return out;
}

@fragment
fn fs_occlusion(in: VertexOut) -> @location(0) vec4<f32> {
    // The map is square and the frame is not, so it is fitted to the shorter side and the rest
    // is left dark rather than stretched: a square map drawn as a rectangle lies about which
    // way the world runs.
    let aspect = field.depth.y / max(field.depth.z, 1.0);
    // The occlusion view looks straight down with +Z up, which puts +X to the left of it and
    // south at the top; both are turned here so the square reads as a map rather than as a
    // rubbing of one.
    var uv = vec2<f32>(1.0 - in.uv.x, 1.0 - in.uv.y);
    uv.x = (uv.x - 0.5) * aspect + 0.5;
    if uv.x < 0.0 || uv.x > 1.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let size = field.depth.w;
    let at = vec2<i32>(clamp(uv * size, vec2<f32>(0.0), vec2<f32>(size - 1.0)));
    let depth = textureLoad(occlusion_map, at, 0).x;
    if depth >= 1.0 {
        // Nothing was drawn here: no terrain, no roof, nothing to land on.
        return vec4<f32>(0.0, 0.05, 0.2, 1.0);
    }
    // The height, as a fraction of the box the drops fall through, so the shade is about the
    // world the rain is in rather than about the map's own far plane.
    let height = field.occlusion.y - depth * field.occlusion.x;
    let shade = clamp((height - field.origin.y) / max(field.extent.y, 1.0e-3), 0.0, 1.0);
    return vec4<f32>(vec3<f32>(shade), 1.0);
}
