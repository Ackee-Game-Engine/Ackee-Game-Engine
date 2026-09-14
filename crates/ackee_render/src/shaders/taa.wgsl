// Temporal anti-aliasing resolve (screen_space.rs). The forward pass draws each frame with a
// different sub-pixel jitter; this blends the frame into the reprojected history. History is
// found through the motion vector of the nearest surface in the 3x3 neighborhood (or the
// camera's motion for the sky), clipped to the current neighborhood's color range in YCoCg to
// reject stale colors, and blended in a tonemapped space so bright pixels don't dominate.

struct TaaParams {
    // Last frame's view-projection times the inverse of this frame's (no jitter): moves a
    // point on the far plane to where it was.
    reprojection: mat4x4<f32>,
    // x: 1 when there is history, y: how much history is kept
    settings: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: TaaParams;
@group(0) @binding(1) var current_texture: texture_2d<f32>;
@group(0) @binding(2) var history_texture: texture_2d<f32>;
@group(0) @binding(3) var velocity_texture: texture_2d<f32>;
// The pre-pass depth (common/depth.wgsl).
@group(0) @binding(4) var depth_texture: texture_2d<f32>;

#include "common/depth.wgsl"
@group(0) @binding(5) var history_sampler: sampler;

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

fn to_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        0.25 * c.r + 0.5 * c.g + 0.25 * c.b,
        0.5 * c.r - 0.5 * c.b,
        -0.25 * c.r + 0.5 * c.g - 0.25 * c.b,
    );
}

fn from_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z);
}

// Reinhard on luma, so fireflies don't dominate the neighborhood or the blend.
fn compress(c: vec3<f32>) -> vec3<f32> {
    return c / (1.0 + dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)));
}

fn expand(c: vec3<f32>) -> vec3<f32> {
    return c / max(1.0 - dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-4);
}

fn load_color(pixel: vec2<i32>, size: vec2<i32>) -> vec3<f32> {
    return compress(textureLoad(current_texture, clamp(pixel, vec2<i32>(0), size - vec2<i32>(1)), 0).rgb);
}

// Moves `history` toward the box center until it is inside the box.
fn clip_to_box(history: vec3<f32>, low: vec3<f32>, high: vec3<f32>) -> vec3<f32> {
    let center = 0.5 * (high + low);
    let extent = 0.5 * (high - low) + vec3<f32>(1e-5);
    let offset = history - center;
    let units = abs(offset / extent);
    let largest = max(units.x, max(units.y, units.z));
    return select(history, center + offset / largest, largest > 1.0);
}

@fragment
fn fs_resolve(in: VertexOut) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(current_texture));
    let pixel = vec2<i32>(in.position.xy);
    let current = load_color(pixel, size);

    // The neighborhood's color range, and its nearest surface.
    var low = vec3<f32>(1e9);
    var high = vec3<f32>(-1e9);
    var nearest = pixel;
    var nearest_depth = 2.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let neighbor = clamp(pixel + vec2<i32>(x, y), vec2<i32>(0), size - vec2<i32>(1));
            let color = to_ycocg(load_color(neighbor, size));
            low = min(low, color);
            high = max(high, color);
            let depth = unpack_depth(textureLoad(depth_texture, neighbor, 0));
            if depth < nearest_depth {
                nearest_depth = depth;
                nearest = neighbor;
            }
        }
    }
    if params.settings.x < 0.5 {
        return vec4<f32>(expand(current), 1.0);
    }

    var motion = textureLoad(velocity_texture, nearest, 0).xy;
    if nearest_depth >= 1.0 {
        // Sky: only the camera moved it.
        let ndc = vec4<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0, 1.0, 1.0);
        let previous = params.reprojection * ndc;
        motion = ndc.xy - previous.xy / previous.w;
    }
    let previous_uv = in.uv - motion * vec2<f32>(0.5, -0.5);
    if any(previous_uv < vec2<f32>(0.0)) || any(previous_uv > vec2<f32>(1.0)) {
        return vec4<f32>(expand(current), 1.0);
    }
    let history = compress(textureSampleLevel(history_texture, history_sampler, previous_uv, 0.0).rgb);
    let clipped = from_ycocg(clip_to_box(to_ycocg(history), low, high));
    let resolved = mix(current, clipped, params.settings.y);
    return vec4<f32>(expand(resolved), 1.0);
}
