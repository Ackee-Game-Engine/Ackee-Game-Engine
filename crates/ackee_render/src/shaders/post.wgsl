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
    _pad1: f32,
    _pad2: f32,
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
    let color = (scene + glow * params.intensity) * params.exposure;
    if params.tonemap > 0.5 {
        return vec4<f32>(tonemap_aces(color), 1.0);
    }
    return vec4<f32>(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
