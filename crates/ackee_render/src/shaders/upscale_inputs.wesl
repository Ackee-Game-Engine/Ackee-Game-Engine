// What the renderer hands a temporal upscaler besides the frame itself (upscaling.rs): the
// camera's motion where the pre-pass wrote none, the reactive and transparency masks, and the
// two debug views that show them. All of it at the render size, and all of it read with
// textureLoad, pixel for pixel.

import package::common::depth::unpack_depth;

struct Params {
    // Last frame's view-projection times the inverse of this frame's, neither jittered: moves
    // a point on the far plane to where it was (the same matrix TAA reprojects the sky with).
    reprojection: mat4x4<f32>,
    // x: the debug view (0 the motion vectors, 1 the reactive mask, 2 nothing: black)
    settings: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
// The pre-pass depth (common/depth.wgsl).
@group(0) @binding(1) var depth_texture: texture_2d<f32>;
// What the other two are depends on the pass: the finished and the opaque colour for the
// masks, the motion vectors for their debug view, the two masks for theirs.
@group(0) @binding(2) var first_texture: texture_2d<f32>;
@group(0) @binding(3) var second_texture: texture_2d<f32>;


// Below this relative difference a pixel is taken to be the opaque scene: the transparent
// passes blend in half-float and a difference this small is rounding, not a particle.
const REACTIVE_THRESHOLD: f32 = 0.05;
// How strongly a difference makes a pixel reactive, and the most it ever is. FSR 2's own
// generator stops at 0.9 as well: a pixel that trusted the current frame entirely would shimmer
// with the jitter wherever a particle sat still.
const REACTIVE_SCALE: f32 = 1.0;
const REACTIVE_MAX: f32 = 0.9;
// The transparency mask's ramp: from where a difference is barely there to where it is plainly
// a surface in front of the scene.
const TRANSPARENCY_LOW: f32 = 0.01;
const TRANSPARENCY_HIGH: f32 = 0.25;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> VertexOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VertexOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

// Where the camera alone moved a point on the far plane: current minus previous, in normalized
// device coordinates, which is the pre-pass's convention.
fn camera_motion(uv: vec2<f32>) -> vec2<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 1.0, 1.0);
    let previous = params.reprojection * ndc;
    return ndc.xy - previous.xy / previous.w;
}

fn max_channel(c: vec3<f32>) -> f32 {
    return max(c.r, max(c.g, c.b));
}

// The sky's motion, into the motion vectors where nothing was drawn: the pre-pass clears them
// to zero and only geometry writes them, so without this the sky would be a still picture
// glued to the screen while the camera turned.
@fragment
fn fs_sky_motion(in: VertexOut) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.position.xy);
    if unpack_depth(textureLoad(depth_texture, pixel, 0)) < 1.0 {
        discard;
    }
    return vec4<f32>(camera_motion(in.uv), 0.0, 0.0);
}

struct Masks {
    @location(0) reactive: vec4<f32>,
    @location(1) transparency: vec4<f32>,
};

// The reactive and transparency masks, FSR 2's "generate reactive" way: by how much what was
// drawn over the opaque scene (particles, precipitation, hair strands, transparent materials,
// sprites) changed each pixel. `first_texture` is the finished colour and `second_texture` the
// opaque scene with its sky, kept before the first transparent draw.
//
// The difference is relative, the largest channel of |finished - opaque| over the largest
// channel of either, so a spark over a night sky and a pane over a lit wall count by how much of
// the pixel they are rather than by their brightness:
//
//   d = max3(|finished - opaque|) / max(max3(finished), max3(opaque), 1e-4)
//   reactive = d < 0.05 ? 0 : min(d * 1.0, 0.9)
//   transparency = smoothstep(0.01, 0.25, d)
//
// The transparency mask is the softer of the two: it has no threshold, and it reaches one where
// the reactive mask is still climbing, because it says where something lies over the scene
// rather than how little of the history to keep.
@fragment
fn fs_masks(in: VertexOut) -> Masks {
    let pixel = vec2<i32>(in.position.xy);
    let finished = max(textureLoad(first_texture, pixel, 0).rgb, vec3<f32>(0.0));
    let opaque = max(textureLoad(second_texture, pixel, 0).rgb, vec3<f32>(0.0));
    let largest = max(max(max_channel(finished), max_channel(opaque)), 1e-4);
    let d = max_channel(abs(finished - opaque)) / largest;
    var reactive = 0.0;
    if d >= REACTIVE_THRESHOLD {
        reactive = min(d * REACTIVE_SCALE, REACTIVE_MAX);
    }
    let transparency = smoothstep(TRANSPARENCY_LOW, TRANSPARENCY_HIGH, d);
    var out: Masks;
    out.reactive = vec4<f32>(reactive, 0.0, 0.0, 1.0);
    out.transparency = vec4<f32>(transparency, 0.0, 0.0, 1.0);
    return out;
}

// The two debug views, over the frame before it is upscaled.
//
// Motion vectors: the direction in red (right) and green (down the screen), brightness by
// length, full at eight render pixels a frame; black where nothing moved. The sky shows the
// camera's motion, which is what the upscaler and TAA both reproject it by.
//
// Reactive mask: the reactive mask in grey, with the transparency mask in blue where it
// reaches past it. Black whenever no upscaler is drawing, since there is no mask then.
@fragment
fn fs_debug(in: VertexOut) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.position.xy);
    let view = u32(params.settings.x + 0.5);
    if view == 0u {
        var motion = textureLoad(first_texture, pixel, 0).xy;
        if unpack_depth(textureLoad(depth_texture, pixel, 0)) >= 1.0 {
            motion = camera_motion(in.uv);
        }
        let size = vec2<f32>(textureDimensions(depth_texture));
        // Normalized device coordinates to pixels, with y turned to run down the screen.
        let pixels = motion * vec2<f32>(0.5, -0.5) * size;
        let length_pixels = length(pixels);
        if length_pixels < 1e-4 {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
        let direction = pixels / length_pixels;
        let brightness = clamp(length_pixels / 8.0, 0.0, 1.0);
        let colour = vec3<f32>(0.5 + 0.5 * direction.x, 0.5 + 0.5 * direction.y, 0.5);
        return vec4<f32>(colour * brightness, 1.0);
    }
    if view == 1u {
        let reactive = textureLoad(first_texture, pixel, 0).r;
        let transparency = textureLoad(second_texture, pixel, 0).r;
        return vec4<f32>(reactive, reactive, max(reactive, transparency), 1.0);
    }
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}

// Ray Reconstruction's guide buffers in quadrants, each the whole frame at half size: the
// diffuse albedo (`first_texture`) top left, the specular albedo (`second_texture`) top right,
// and the reflection rays' hit distance (`depth_texture`) bottom left, white at the surface and
// fading to black by 50 metres, black where nothing was traced. The bottom right is black.
@fragment
fn fs_guides(in: VertexOut) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(first_texture));
    let half = max(size / 2, vec2<i32>(1));
    let pixel = vec2<i32>(in.position.xy);
    let quadrant = min(pixel / half, vec2<i32>(1));
    let source = min((pixel - quadrant * half) * 2, size - 1);
    if quadrant.y == 0 {
        if quadrant.x == 0 {
            return vec4<f32>(textureLoad(first_texture, source, 0).rgb, 1.0);
        }
        return vec4<f32>(textureLoad(second_texture, source, 0).rgb, 1.0);
    }
    if quadrant.x == 0 {
        let distance = textureLoad(depth_texture, source, 0).r;
        if distance <= 0.0 {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
        let near = 1.0 - clamp(distance / 50.0, 0.0, 1.0);
        return vec4<f32>(near, near, near, 1.0);
    }
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}
