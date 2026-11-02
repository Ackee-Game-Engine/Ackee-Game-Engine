// Temporal anti-aliasing resolve (screen_space.rs). The forward pass draws each frame with a
// different sub-pixel jitter; this blends the frame into the reprojected history. History is
// found through the motion vector of the nearest surface in the 3x3 neighborhood (or the
// camera's motion for the sky), clipped to the current neighborhood's color range in YCoCg to
// reject stale colors, and blended in a tonemapped space so bright pixels don't dominate.
//
// The range is the neighborhood's mean and spread, held inside its minimum and maximum. The
// minimum and maximum alone are as wide as the one brightest texel in nine makes them, and
// that texel comes and goes with the jitter: a history let through one frame and clipped the
// next is what shimmer is.
//
// A surface that shows a traced reflection has two histories, and they are in different
// places. The surface was where its motion vector says. The image in it was somewhere else:
// walk toward a lamp's reflection in a polished floor and the floor streams past underfoot
// while the lamp's image hardly moves. Reprojected as floor, the image is fetched from where it
// never was, fails the clip, and is thrown away every frame the eye is moving: a reflection
// that shreds at its edges for as long as the player walks. So where reflections were traced,
// the history is fetched both ways, and the one the clip had less to do to is kept.

import package::common::depth::unpack_depth;

struct TaaParams {
    // Last frame's view-projection times the inverse of this frame's (no jitter): moves a
    // point on the far plane to where it was.
    reprojection: mat4x4<f32>,
    // x: 1 when there is history, y: how much history is kept, z: the roughness under which a
    // surface shows a traced reflection (0 when none were traced)
    settings: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: TaaParams;
@group(0) @binding(1) var current_texture: texture_2d<f32>;
@group(0) @binding(2) var history_texture: texture_2d<f32>;
@group(0) @binding(3) var velocity_texture: texture_2d<f32>;
// The pre-pass depth (common/depth.wgsl).
@group(0) @binding(4) var depth_texture: texture_2d<f32>;

@group(0) @binding(5) var history_sampler: sampler;
// How the image in each traced reflection moved (ray_reflections.wgsl), in normalized device
// coordinates, at the traced resolution; blue is 1 where a ray was traced. 1x1 and black when
// nothing traced.
@group(0) @binding(6) var reflection_motion: texture_2d<f32>;
// The pre-pass normals, for the roughness in their blue channel.
@group(0) @binding(7) var normal_texture: texture_2d<f32>;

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
    var sum = vec3<f32>(0.0);
    var sum_square = vec3<f32>(0.0);
    var nearest = pixel;
    var nearest_depth = 2.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let neighbor = clamp(pixel + vec2<i32>(x, y), vec2<i32>(0), size - vec2<i32>(1));
            let color = to_ycocg(load_color(neighbor, size));
            low = min(low, color);
            high = max(high, color);
            sum += color;
            sum_square += color * color;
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
    // The mean and spread, inside the minimum and maximum: never wider than the neighborhood
    // really is, and not as wide as its one outlier would make it.
    let mean = sum / 9.0;
    let spread = sqrt(max(sum_square / 9.0 - mean * mean, vec3<f32>(0.0)));
    low = max(low, mean - spread * 1.5);
    high = min(high, mean + spread * 1.5);

    var motion = textureLoad(velocity_texture, nearest, 0).xy;
    if nearest_depth >= 1.0 {
        // Sky: only the camera moved it.
        let ndc = vec4<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0, 1.0, 1.0);
        let previous = params.reprojection * ndc;
        motion = ndc.xy - previous.xy / previous.w;
    }
    let previous_uv = in.uv - motion * vec2<f32>(0.5, -0.5);
    var resolved = current;
    var found = false;
    var least = 1e9;
    if all(previous_uv >= vec2<f32>(0.0)) && all(previous_uv <= vec2<f32>(1.0)) {
        let history = to_ycocg(compress(textureSampleLevel(history_texture, history_sampler, previous_uv, 0.0).rgb));
        let clipped = clip_to_box(history, low, high);
        least = length(clipped - history);
        resolved = mix(current, from_ycocg(clipped), params.settings.y);
        found = true;
    }

    // The other history: where the reflection in this surface was.
    let roughness = textureLoad(normal_texture, pixel, 0).b;
    if params.settings.z > 0.0 && roughness < params.settings.z && nearest_depth < 1.0 {
        // The image's motion, filtered over the traced texels round this pixel that traced
        // anything. One ray's motion is one ray's hit distance, and a wide lobe's rays end all
        // over the place; read raw, neighbouring pixels would fetch their histories from
        // different places and the reflection would come out as grain.
        let traced_size = vec2<i32>(textureDimensions(reflection_motion));
        let position = in.uv * vec2<f32>(traced_size) - vec2<f32>(0.5);
        let base = vec2<i32>(floor(position));
        let f = position - floor(position);
        var image = vec2<f32>(0.0);
        var image_weight = 0.0;
        for (var ty = 0; ty <= 1; ty++) {
            for (var tx = 0; tx <= 1; tx++) {
                let at = clamp(base + vec2<i32>(tx, ty), vec2<i32>(0), traced_size - vec2<i32>(1));
                let tap = textureLoad(reflection_motion, at, 0);
                let w = select(1.0 - f.x, f.x, tx == 1) * select(1.0 - f.y, f.y, ty == 1) * tap.b;
                image += tap.xy * w;
                image_weight += w;
            }
        }
        if image_weight > 0.25 {
            image /= image_weight;
            let image_uv = in.uv - image * vec2<f32>(0.5, -0.5);
            if all(image_uv >= vec2<f32>(0.0)) && all(image_uv <= vec2<f32>(1.0)) {
                let history = to_ycocg(compress(textureSampleLevel(history_texture, history_sampler, image_uv, 0.0).rgb));
                let clipped = clip_to_box(history, low, high);
                // Kept only where it fits much better. Where the two fit about as well, which
                // is everywhere the surface's own colour is what shows, choosing by which is a
                // hair closer would have neighbours disagree on noise alone.
                if !found || length(clipped - history) + 0.01 < least * 0.5 {
                    resolved = mix(current, from_ycocg(clipped), params.settings.y);
                }
            }
        }
    }
    return vec4<f32>(expand(resolved), 1.0);
}
