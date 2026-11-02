// In-game UI: screen-space quads (positions already in clip space) for rectangles, text
// glyphs from the font atlas, and images. Drawn over the final, tonemapped image.
//
// Styled text may draw its glyphs from multi-channel signed distance fields (Phase 70c):
// `fs_ui_field` finds the edge as the median of the three channels at a screen-space range
// taken from the texture coordinates' derivatives, so it is a pixel wide at any scale, and
// moves it out for an outline or softens it (reading the true distance in alpha) for a shadow.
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

struct FieldOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) depth: vec2<f32>,
    // x: the field's range in texels; y: how far the edge moves out, as a share of the range;
    // z: how soft the edge is, in the same units; w: 1 to read the true distance in alpha.
    @location(3) field: vec4<f32>,
};

@vertex
fn vs_ui_field(
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) depth: vec2<f32>,
    @location(4) field: vec4<f32>,
) -> FieldOut {
    var out: FieldOut;
    out.clip_position = vec4<f32>(position, 0.0, 1.0);
    out.uv = uv;
    out.color = color;
    out.depth = depth;
    out.field = field;
    return out;
}

@fragment
fn fs_ui_field(in: FieldOut) -> @location(0) vec4<f32> {
    let texel = textureSample(color_texture, color_sampler, in.uv);
    // How many screen pixels the field's range covers here (msdfgen's screenPxRange).
    let unit_range = vec2<f32>(in.field.x) / vec2<f32>(textureDimensions(color_texture));
    let screen_size = vec2<f32>(1.0) / max(fwidth(in.uv), vec2<f32>(1e-6));
    let screen_range = max(0.5 * dot(unit_range, screen_size), 1.0);
    let median = max(min(texel.r, texel.g), min(max(texel.r, texel.g), texel.b));
    let field = select(median, texel.a, in.field.w > 0.5);
    let distance = field - 0.5 + in.field.y;
    var alpha = clamp(distance * screen_range + 0.5, 0.0, 1.0);
    if in.field.z > 0.0 {
        alpha = smoothstep(-in.field.z, in.field.z, distance);
    }
    if in.depth.y > 0.5 {
        let size = vec2<i32>(textureDimensions(scene_depth));
        let at = clamp(
            vec2<i32>(in.clip_position.xy * depth_params.xy),
            vec2<i32>(0),
            size - vec2<i32>(1),
        );
        if in.depth.x > textureLoad(scene_depth, at, 0).r + 1e-5 {
            discard;
        }
    }
    return vec4<f32>(in.color.rgb, in.color.a * alpha);
}
