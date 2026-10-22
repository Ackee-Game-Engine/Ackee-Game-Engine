// In-game UI: screen-space quads (positions already in clip space) for rectangles, text
// glyphs from the font atlas, and images. Drawn over the final, tonemapped image.
//
// A depth-tested world canvas (Phase 59c) carries its depth, and is hidden where the scene's
// depth buffer is nearer: the buffer is read at the pixel's place, scaled from the target's
// size to the depth buffer's, so an upscaled frame reads the right texel.

@group(0) @binding(0) var color_texture: texture_2d<f32>;
@group(0) @binding(1) var color_sampler: sampler;

// Bound as an unfilterable float texture rather than a depth texture: wgpu's GL backend cannot
// load from a depth texture.
@group(1) @binding(0) var scene_depth: texture_2d<f32>;
// x, y: the depth buffer's texels per target pixel.
@group(1) @binding(1) var<uniform> depth_params: vec4<f32>;

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    // x: the canvas's depth, y: 1 to test it
    @location(2) depth: vec2<f32>,
};

@vertex
fn vs_ui(
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) depth: vec2<f32>,
) -> VertexOut {
    var out: VertexOut;
    out.clip_position = vec4<f32>(position, 0.0, 1.0);
    out.uv = uv;
    out.color = color;
    out.depth = depth;
    return out;
}

@fragment
fn fs_ui(in: VertexOut) -> @location(0) vec4<f32> {
    let colour = textureSample(color_texture, color_sampler, in.uv) * in.color;
    if in.depth.y > 0.5 {
        let size = vec2<i32>(textureDimensions(scene_depth));
        let texel = clamp(
            vec2<i32>(in.clip_position.xy * depth_params.xy),
            vec2<i32>(0),
            size - vec2<i32>(1),
        );
        // The scene's depth is smaller nearer the camera; a hair of slack lets a canvas on a
        // surface show.
        if in.depth.x > textureLoad(scene_depth, texel, 0).r + 1e-5 {
            discard;
        }
    }
    return colour;
}
