// Post-processing: bloom (bright-pass downsample chain + tent upsample) and
// the final composite with exposure and ACES filmic tonemapping.

struct Params {
    // Texel size of the source texture.
    texel_size: vec2<f32>,
    // Downsample: brightness threshold. Upsample: filter radius (in source texels).
    value: f32,
    // Composite: bloom intensity.
    intensity: f32,
    // Composite: exposure multiplier.
    exposure: f32,
    // Composite: 1 = ACES tonemapping, 0 = clamp (exact colors, for 2D).
    tonemap: f32,
    // Composite: 1 = the exposure comes from the metered 1 x 1 texture, not `exposure`.
    metered: f32,
    // Composite: 1 = the exposure debug view.
    debug_exposure: f32,
};

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// A single triangle covering the screen.
@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> VertexOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VertexOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var<uniform> params: Params;

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// 13-tap downsample (Jimenez, "Next Generation Post Processing in Call of Duty").
fn downsample13(uv: vec2<f32>) -> vec3<f32> {
    let t = params.texel_size;
    let a = textureSample(source, linear_sampler, uv + t * vec2<f32>(-2.0, -2.0)).rgb;
    let b = textureSample(source, linear_sampler, uv + t * vec2<f32>(0.0, -2.0)).rgb;
    let c = textureSample(source, linear_sampler, uv + t * vec2<f32>(2.0, -2.0)).rgb;
    let d = textureSample(source, linear_sampler, uv + t * vec2<f32>(-2.0, 0.0)).rgb;
    let e = textureSample(source, linear_sampler, uv).rgb;
    let f = textureSample(source, linear_sampler, uv + t * vec2<f32>(2.0, 0.0)).rgb;
    let g = textureSample(source, linear_sampler, uv + t * vec2<f32>(-2.0, 2.0)).rgb;
    let h = textureSample(source, linear_sampler, uv + t * vec2<f32>(0.0, 2.0)).rgb;
    let i = textureSample(source, linear_sampler, uv + t * vec2<f32>(2.0, 2.0)).rgb;
    let j = textureSample(source, linear_sampler, uv + t * vec2<f32>(-1.0, -1.0)).rgb;
    let k = textureSample(source, linear_sampler, uv + t * vec2<f32>(1.0, -1.0)).rgb;
    let l = textureSample(source, linear_sampler, uv + t * vec2<f32>(-1.0, 1.0)).rgb;
    let m = textureSample(source, linear_sampler, uv + t * vec2<f32>(1.0, 1.0)).rgb;
    return e * 0.125 + (a + c + g + i) * 0.03125 + (b + d + f + h) * 0.0625 + (j + k + l + m) * 0.125;
}

// First downsample: keep only what is brighter than the threshold (soft knee).
@fragment
fn fs_bright(in: VertexOut) -> @location(0) vec4<f32> {
    let color = downsample13(in.uv);
    let brightness = luminance(color);
    let knee = params.value * 0.5;
    let soft = clamp(brightness - params.value + knee, 0.0, 2.0 * knee);
    let contribution = max(soft * soft / (4.0 * knee + 1e-4), brightness - params.value) / max(brightness, 1e-4);
    return vec4<f32>(color * max(contribution, 0.0), 1.0);
}

@fragment
fn fs_downsample(in: VertexOut) -> @location(0) vec4<f32> {
    return vec4<f32>(downsample13(in.uv), 1.0);
}

// 9-tap tent upsample, blended additively onto the next larger mip.
@fragment
fn fs_upsample(in: VertexOut) -> @location(0) vec4<f32> {
    let t = params.texel_size * params.value;
    var sum = textureSample(source, linear_sampler, in.uv).rgb * 4.0;
    sum += (textureSample(source, linear_sampler, in.uv + vec2<f32>(-t.x, 0.0)).rgb
        + textureSample(source, linear_sampler, in.uv + vec2<f32>(t.x, 0.0)).rgb
        + textureSample(source, linear_sampler, in.uv + vec2<f32>(0.0, -t.y)).rgb
        + textureSample(source, linear_sampler, in.uv + vec2<f32>(0.0, t.y)).rgb) * 2.0;
    sum += textureSample(source, linear_sampler, in.uv + vec2<f32>(-t.x, -t.y)).rgb
        + textureSample(source, linear_sampler, in.uv + vec2<f32>(t.x, -t.y)).rgb
        + textureSample(source, linear_sampler, in.uv + vec2<f32>(-t.x, t.y)).rgb
        + textureSample(source, linear_sampler, in.uv + vec2<f32>(t.x, t.y)).rgb;
    return vec4<f32>(sum / 16.0, 1.0);
}

@group(1) @binding(0) var bloom: texture_2d<f32>;
// 1 x 1: red is log2 of the metered exposure, green the luminance the meter read.
@group(1) @binding(1) var metered_exposure: texture_2d<f32>;

// This frame's exposure multiplier: the metered one where the scene is metered, else the
// number the settings gave.
fn composite_exposure() -> f32 {
    if params.metered > 0.5 {
        return exp2(textureLoad(metered_exposure, vec2<i32>(0, 0), 0).r);
    }
    return params.exposure;
}

// The exposure debug view: how far each pixel is from the exposure, in stops. Middle grey is
// grey, each stop over is warmer and each stop under cooler, and anything past four stops
// either way -- clipped highlights, crushed shadows -- is white or black.
fn exposure_ramp(exposed: vec3<f32>) -> vec3<f32> {
    let stops = log2(max(luminance(exposed), 1e-6) / 0.18);
    if stops > 4.0 {
        return vec3<f32>(1.0);
    }
    if stops < -4.0 {
        return vec3<f32>(0.0);
    }
    let t = clamp(stops / 4.0, -1.0, 1.0);
    let warm = vec3<f32>(0.95, 0.55, 0.2);
    let cool = vec3<f32>(0.2, 0.45, 0.95);
    let grey = vec3<f32>(0.45);
    return mix(grey, select(cool, warm, t > 0.0), abs(t));
}

// Narkowicz's ACES filmic curve fit.
fn tonemap_aces(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Final image: scene + bloom, exposure, tonemap. The output target is sRGB, so the
// GPU applies the gamma encoding.
@fragment
fn fs_composite(in: VertexOut) -> @location(0) vec4<f32> {
    let scene = textureSample(source, linear_sampler, in.uv).rgb;
    let glow = textureSample(bloom, linear_sampler, in.uv).rgb;
    let color = (scene + glow * params.intensity) * composite_exposure();
    if params.debug_exposure > 0.5 {
        return vec4<f32>(exposure_ramp(color), 1.0);
    }
    if params.tonemap > 0.5 {
        return vec4<f32>(tonemap_aces(color), 1.0);
    }
    return vec4<f32>(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

// FXAA (after Timothy Lottes' FXAA 3.11, quality variant) on the tonemapped image. Luma is
// taken in a perceptual space (the square root of linear luminance).
fn fxaa_luma(uv: vec2<f32>) -> f32 {
    return sqrt(luminance(textureSampleLevel(source, linear_sampler, uv, 0.0).rgb));
}

const FXAA_STEPS: array<f32, 8> = array<f32, 8>(1.0, 1.0, 1.0, 1.5, 2.0, 2.0, 4.0, 8.0);

@fragment
fn fs_fxaa(in: VertexOut) -> @location(0) vec4<f32> {
    let t = params.texel_size;
    let uv = in.uv;
    let center = textureSampleLevel(source, linear_sampler, uv, 0.0).rgb;
    let m = sqrt(luminance(center));
    let n = fxaa_luma(uv + vec2<f32>(0.0, -t.y));
    let s = fxaa_luma(uv + vec2<f32>(0.0, t.y));
    let e = fxaa_luma(uv + vec2<f32>(t.x, 0.0));
    let w = fxaa_luma(uv + vec2<f32>(-t.x, 0.0));
    let highest = max(m, max(max(n, s), max(e, w)));
    let lowest = min(m, min(min(n, s), min(e, w)));
    let range = highest - lowest;
    if range < max(0.0312, highest * 0.125) {
        return vec4<f32>(center, 1.0);
    }
    let nw = fxaa_luma(uv + vec2<f32>(-t.x, -t.y));
    let ne = fxaa_luma(uv + vec2<f32>(t.x, -t.y));
    let sw = fxaa_luma(uv + vec2<f32>(-t.x, t.y));
    let se = fxaa_luma(uv + vec2<f32>(t.x, t.y));

    // Is the edge horizontal (luma changes vertically) or vertical?
    let horizontal_change = abs(n + s - 2.0 * m) * 2.0 + abs(ne + se - 2.0 * e) + abs(nw + sw - 2.0 * w);
    let vertical_change = abs(e + w - 2.0 * m) * 2.0 + abs(ne + nw - 2.0 * n) + abs(se + sw - 2.0 * s);
    let horizontal = horizontal_change >= vertical_change;
    let positive = select(e, s, horizontal);
    let negative = select(w, n, horizontal);
    let gradient_positive = abs(positive - m);
    let gradient_negative = abs(negative - m);
    // Step across the edge toward the side with the larger change.
    var step = select(t.x, t.y, horizontal);
    var edge_luma = 0.5 * (positive + m);
    var gradient = gradient_positive;
    if gradient_negative > gradient_positive {
        step = -step;
        edge_luma = 0.5 * (negative + m);
        gradient = gradient_negative;
    }
    let across = select(vec2<f32>(step, 0.0), vec2<f32>(0.0, step), horizontal);
    let along = select(vec2<f32>(0.0, t.y), vec2<f32>(t.x, 0.0), horizontal);
    let edge_uv = uv + across * 0.5;

    // Walk along the edge both ways until the luma leaves it.
    let threshold = gradient * 0.25;
    var uv_positive = edge_uv + along;
    var uv_negative = edge_uv - along;
    var delta_positive = fxaa_luma(uv_positive) - edge_luma;
    var delta_negative = fxaa_luma(uv_negative) - edge_luma;
    var done_positive = abs(delta_positive) >= threshold;
    var done_negative = abs(delta_negative) >= threshold;
    for (var i = 0; i < 8; i++) {
        if !done_positive {
            uv_positive += along * FXAA_STEPS[i];
            delta_positive = fxaa_luma(uv_positive) - edge_luma;
            done_positive = abs(delta_positive) >= threshold;
        }
        if !done_negative {
            uv_negative -= along * FXAA_STEPS[i];
            delta_negative = fxaa_luma(uv_negative) - edge_luma;
            done_negative = abs(delta_negative) >= threshold;
        }
    }
    let distance_positive = select(uv_positive.y - uv.y, uv_positive.x - uv.x, horizontal);
    let distance_negative = select(uv.y - uv_negative.y, uv.x - uv_negative.x, horizontal);
    let nearer_positive = distance_positive < distance_negative;
    let nearest = min(distance_positive, distance_negative);
    let edge_length = distance_positive + distance_negative;
    // Only move toward the edge end whose luma is on the other side of the edge from the pixel.
    let end_delta = select(delta_negative, delta_positive, nearer_positive);
    let edge_offset = select(0.0, 0.5 - nearest / edge_length, (end_delta < 0.0) != (m < edge_luma));

    // Sub-pixel aliasing: thin features blend with their surroundings.
    let average = (2.0 * (n + s + e + w) + nw + ne + sw + se) / 12.0;
    let subpixel = clamp(abs(average - m) / range, 0.0, 1.0);
    let smooth_subpixel = (-2.0 * subpixel + 3.0) * subpixel * subpixel;
    let offset = max(edge_offset, smooth_subpixel * smooth_subpixel * 0.75);
    let final_uv = uv + across * offset;
    return vec4<f32>(textureSampleLevel(source, linear_sampler, final_uv, 0.0).rgb, 1.0);
}
