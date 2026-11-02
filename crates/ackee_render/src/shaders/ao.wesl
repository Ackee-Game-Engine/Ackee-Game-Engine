// Screen-space ambient occlusion at half resolution (screen_space.rs), from the depth pre-pass.
// Full tier: ground-truth ambient occlusion (GTAO), which integrates the visible part of the
// hemisphere between two horizons in a few slices. Downlevel tier: a reduced SSAO with a few
// disk samples. A depth-aware blur removes the noise of either. 1 is unoccluded.

import package::common::depth::unpack_depth;

struct AoParams {
    inverse_projection: mat4x4<f32>,
    // x: pixels of the AO target per unit of view-space size at 1 m, y: radius in meters,
    // z: intensity, w: unused
    settings: vec4<f32>,
    // xy: size of an AO target texel in UV, zw: depth texture size in pixels
    texel: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: AoParams;
// The pre-pass depth (common/depth.wgsl): the depth buffer's value, 1 where nothing was drawn.
@group(0) @binding(1) var depth_texture: texture_2d<f32>;


fn depth_texel(pixel: vec2<i32>) -> f32 {
    return unpack_depth(textureLoad(depth_texture, pixel, 0));
}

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

const PI: f32 = 3.14159265;

fn clamp_pixel(pixel: vec2<i32>) -> vec2<i32> {
    return clamp(pixel, vec2<i32>(0), vec2<i32>(params.texel.zw) - vec2<i32>(1));
}

// The depth texel an AO target pixel starts at.
fn depth_pixel_of(frag_coord: vec4<f32>) -> vec2<i32> {
    return clamp_pixel(vec2<i32>(frag_coord.xy) * 2);
}

fn pixel_uv(pixel: vec2<i32>) -> vec2<f32> {
    return (vec2<f32>(pixel) + 0.5) / params.texel.zw;
}

// View-space position of the surface in a depth texel (the camera looks down -Z), at the
// texel's center, where its depth was rasterized, so sloped surfaces reconstruct flat.
fn position_at(pixel: vec2<i32>) -> vec3<f32> {
    let texel = clamp_pixel(pixel);
    let uv = pixel_uv(texel);
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth_texel(texel), 1.0);
    let position = params.inverse_projection * ndc;
    return position.xyz / position.w;
}

fn view_position(uv: vec2<f32>) -> vec3<f32> {
    return position_at(vec2<i32>(floor(uv * params.texel.zw)));
}

fn on_screen(uv: vec2<f32>) -> bool {
    return all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0));
}

// The view-space normal from neighboring depths, using the neighbor on the flatter side so
// edges don't bend it.
fn view_normal(pixel: vec2<i32>, center: vec3<f32>) -> vec3<f32> {
    let right = position_at(pixel + vec2<i32>(1, 0)) - center;
    let left = center - position_at(pixel - vec2<i32>(1, 0));
    let down = position_at(pixel + vec2<i32>(0, 1)) - center;
    let up = center - position_at(pixel - vec2<i32>(0, 1));
    // At the screen's edges only the inner neighbor exists.
    let last = vec2<i32>(params.texel.zw) - vec2<i32>(1);
    let use_right = pixel.x <= 0 || (pixel.x < last.x && abs(right.z) < abs(left.z));
    let use_down = pixel.y <= 0 || (pixel.y < last.y && abs(down.z) < abs(up.z));
    let horizontal = select(left, right, use_right);
    let vertical = select(up, down, use_down);
    let n = normalize(cross(vertical, horizontal));
    return select(-n, n, dot(n, -center) > 0.0);
}

// Interleaved gradient noise: a fixed pattern, so frames are deterministic.
fn noise(pixel: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(pixel, vec2<f32>(0.06711056, 0.00583715))));
}

// How far `sample_position` rises above the surface along the view direction, faded out
// beyond the radius: the cosine of the horizon angle. A sample in the center's own depth texel
// says nothing, so it counts as no horizon (-1). Samples snap to depth texels, so the offset is
// projected back onto the slice plane (whose normal is `axis`).
fn horizon_cos(center: vec3<f32>, view: vec3<f32>, axis: vec3<f32>, sample_position: vec3<f32>) -> f32 {
    let offset = sample_position - center;
    let delta = offset - axis * dot(offset, axis);
    let distance_squared = dot(delta, delta);
    if distance_squared < 1e-10 {
        return -1.0;
    }
    let radius = params.settings.y;
    let falloff = clamp(1.0 - distance_squared / (radius * radius), 0.0, 1.0);
    return mix(-1.0, dot(delta, view) * inverseSqrt(max(distance_squared, 1e-8)), falloff);
}

@if(TIER_FULL)
const SLICES: i32 = 2;
@if(TIER_FULL)
const STEPS: i32 = 4;

@if(TIER_FULL)
@fragment
fn fs_ao(in: VertexOut) -> @location(0) vec4<f32> {
    let pixel = depth_pixel_of(in.position);
    if depth_texel(pixel) >= 1.0 {
        return vec4<f32>(1.0);
    }
    let uv = pixel_uv(pixel);
    let center = position_at(pixel);
    let view = normalize(-center);
    let normal = view_normal(pixel, center);
    // The radius on screen, in UV.
    let screen_radius = params.settings.x * params.settings.y / max(-center.z, 1e-3) * params.texel.xy;
    let jitter = noise(in.position.xy);
    var visibility = 0.0;
    for (var slice = 0; slice < SLICES; slice++) {
        let phi = (f32(slice) + jitter) * PI / f32(SLICES);
        let direction = vec2<f32>(cos(phi), sin(phi));
        // The slice plane contains the view direction and the screen direction (Y flips
        // between UV and view space).
        let direction_view = vec3<f32>(direction.x, -direction.y, 0.0);
        let orthogonal = direction_view - view * dot(direction_view, view);
        let axis = normalize(cross(orthogonal, view));
        let projected_normal = normal - axis * dot(normal, axis);
        let projected_length = length(projected_normal);
        let cos_n = clamp(dot(projected_normal / max(projected_length, 1e-4), view), -1.0, 1.0);
        let n = sign(dot(projected_normal, orthogonal)) * acos(cos_n);

        var max_cos_positive = -1.0;
        var max_cos_negative = -1.0;
        for (var step = 1; step <= STEPS; step++) {
            let t = (f32(step) - 0.5 + fract(jitter * 7.0)) / f32(STEPS);
            let offset = direction * screen_radius * t;
            // Off-screen samples have no depth: no horizon there.
            if on_screen(uv + offset) {
                max_cos_positive = max(max_cos_positive, horizon_cos(center, view, axis, view_position(uv + offset)));
            }
            if on_screen(uv - offset) {
                max_cos_negative = max(max_cos_negative, horizon_cos(center, view, axis, view_position(uv - offset)));
            }
        }
        let h0 = n + max(-acos(max_cos_negative) - n, -PI / 2.0);
        let h1 = n + min(acos(max_cos_positive) - n, PI / 2.0);
        let arc0 = -cos(2.0 * h0 - n) + cos_n + 2.0 * h0 * sin(n);
        let arc1 = -cos(2.0 * h1 - n) + cos_n + 2.0 * h1 * sin(n);
        visibility += projected_length * 0.25 * (arc0 + arc1);
    }
    let ao = clamp(visibility / f32(SLICES), 0.0, 1.0);
    return vec4<f32>(pow(ao, params.settings.z));
}
@if(!TIER_FULL)
const SAMPLES: i32 = 6;

@if(!TIER_FULL)
@fragment
fn fs_ao(in: VertexOut) -> @location(0) vec4<f32> {
    let pixel = depth_pixel_of(in.position);
    if depth_texel(pixel) >= 1.0 {
        return vec4<f32>(1.0);
    }
    let uv = pixel_uv(pixel);
    let center = position_at(pixel);
    let normal = view_normal(pixel, center);
    let screen_radius = params.settings.x * params.settings.y / max(-center.z, 1e-3) * params.texel.xy;
    let radius = params.settings.y;
    let jitter = noise(in.position.xy);
    var occlusion = 0.0;
    for (var i = 0; i < SAMPLES; i++) {
        // A spiral over the disk.
        let t = (f32(i) + 0.5) / f32(SAMPLES);
        let angle = (f32(i) * 2.4 + jitter * 6.28318);
        let offset = vec2<f32>(cos(angle), sin(angle)) * t * screen_radius;
        if !on_screen(uv + offset) {
            continue;
        }
        let delta = view_position(uv + offset) - center;
        let distance_squared = dot(delta, delta);
        let falloff = clamp(1.0 - distance_squared / (radius * radius), 0.0, 1.0);
        occlusion += max(dot(delta, normal) - 0.02 * radius, 0.0) / (distance_squared + 0.01 * radius * radius) * falloff;
    }
    let ao = clamp(1.0 - occlusion * radius / f32(SAMPLES), 0.0, 1.0);
    return vec4<f32>(pow(ao, params.settings.z));
}

// The depth-aware blur reads the noisy AO.
@group(0) @binding(2) var ao_texture: texture_2d<f32>;

@fragment
fn fs_blur(in: VertexOut) -> @location(0) vec4<f32> {
    let center = vec2<i32>(in.position.xy);
    let center_depth = position_at(center * 2).z;
    let size = vec2<i32>(textureDimensions(ao_texture));
    var sum = 0.0;
    var total = 0.0;
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let pixel = clamp(center + vec2<i32>(x, y), vec2<i32>(0), size - vec2<i32>(1));
            let difference = abs(position_at(pixel * 2).z - center_depth);
            let weight = 1.0 / (1.0 + difference * 20.0);
            sum += textureLoad(ao_texture, pixel, 0).r * weight;
            total += weight;
        }
    }
    return vec4<f32>(sum / total);
}
