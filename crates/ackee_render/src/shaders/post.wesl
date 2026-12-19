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
    // Composite: a thermal imager's picture (thermal_view.rs). x: 1 for white hot, -1 for black hot, 0
    // for none; y: gain; z: noise; w: the sensor's pixels as a share of the source's.
    thermal: vec4<f32>,
    // Composite: what the sensor's noise varies with from frame to frame.
    thermal_seed: vec4<f32>,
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

// ----- tonemapping, grading and the film effects ---------------------------------------
//
// The order is the one a colourist expects: tonemap the exposed scene, grade the display
// values that come out, add the lens and film effects, then dither and quantize. A lookup
// table is last of all, because a table is written against display values.
//
// Every curve and every dial here has a twin in grading.rs, which is what the tests check
// against.

struct Grading {
    // rgb: white balance multipliers, w: the tonemapper (Tonemapper in grading.rs)
    balance: vec4<f32>,
    // rgb: lift, w: saturation
    lift: vec4<f32>,
    // rgb: 1 / gamma, w: contrast
    gamma: vec4<f32>,
    // rgb: gain, w: 1 when a lookup table is bound
    gain: vec4<f32>,
    shadows: vec4<f32>,
    midtones: vec4<f32>,
    // rgb: highlights, w: where the shadows end
    highlights: vec4<f32>,
    // x: vignette, y: vignette roundness, z: chromatic aberration, w: where highlights begin
    film: vec4<f32>,
    // x: grain, y: grain size, z: the frame's seed, w: 1 to dither before quantizing
    grain: vec4<f32>,
    // x: the display encoding (DisplayOutput in grading.rs), y: SDR white in nits, z: the
    // headroom the tonemapper is driven over, w: 1 when a colour-vision matrix applies
    display: vec4<f32>,
    // The colour-vision matrix's rows (color_vision.rs), applied last.
    vision0: vec4<f32>,
    vision1: vec4<f32>,
    vision2: vec4<f32>,
};

@group(1) @binding(2) var<uniform> grading: Grading;
@group(1) @binding(3) var grade_lut: texture_3d<f32>;
@group(1) @binding(4) var grade_lut_sampler: sampler;

// Narkowicz's ACES filmic curve fit.
fn tonemap_aces(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

// AgX (Troy Sobotka): into a log space over its dynamic range, through a sigmoid, back out.
// The inset matrix is what desaturates a clipping colour rather than hue-shifting it, and the
// outset (its inverse) undoes it after the curve. The range, the inset matrix and the
// sigmoid's polynomial fit are Benjamin Wrensch's "Minimal AgX", under the MIT licence; the
// CPU reference in grading.rs uses the same numbers. The original notice:
//
// MIT License
//
// Copyright (c) 2024 Missing Deadlines (Benjamin Wrensch)
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
fn tonemap_agx(color: vec3<f32>) -> vec3<f32> {
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    let inset = mat3x3<f32>(
        vec3<f32>(0.842479, 0.0423282, 0.0423756),
        vec3<f32>(0.0784336, 0.878468, 0.0784336),
        vec3<f32>(0.0792237, 0.0791661, 0.879142),
    );
    let outset = mat3x3<f32>(
        vec3<f32>(1.19687, -0.0528968, -0.0529716),
        vec3<f32>(-0.0980209, 1.15190, -0.0980435),
        vec3<f32>(-0.0990297, -0.0989612, 1.15107),
    );
    let mixed = inset * max(color, vec3<f32>(0.0));
    let span = max_ev - min_ev;
    let logged = (clamp(log2(max(mixed, vec3<f32>(1e-10))), vec3<f32>(min_ev), vec3<f32>(max_ev))
        - min_ev) / span;
    let x = clamp(logged, vec3<f32>(0.0), vec3<f32>(1.0));
    let x2 = x * x;
    let x4 = x2 * x2;
    let curved = clamp(
        15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2
            + 0.1191 * x - 0.00232,
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    // The curve answers in display code values, and the surface encodes what it is given: without
    // this the picture would be encoded twice, and its shadows grey.
    return pow(clamp(outset * curved, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(2.2));
}

// The Khronos PBR neutral curve: in-gamut colours stay put, and only what would clip is
// compressed.
fn tonemap_neutral(input: vec3<f32>) -> vec3<f32> {
    let start_compression = 0.8 - 0.04;
    let desaturation = 0.15;
    var color = max(input, vec3<f32>(0.0));
    let darkest = min(color.r, min(color.g, color.b));
    var offset = 0.04;
    if darkest < 0.08 {
        offset = darkest - 6.25 * darkest * darkest;
    }
    color -= offset;
    let peak = max(color.r, max(color.g, color.b));
    if peak < start_compression {
        return clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    let d = 1.0 - start_compression;
    let new_peak = 1.0 - d * d / (peak + d - start_compression);
    color *= new_peak / max(peak, 1e-6);
    let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
    return clamp(mix(color, vec3<f32>(new_peak), g), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn tonemap_curve(color: vec3<f32>) -> vec3<f32> {
    let curve = u32(grading.balance.w + 0.5);
    switch curve {
        case 1u: { return tonemap_agx(color); }
        case 2u: { return tonemap_neutral(color); }
        case 3u: { return clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)); }
        default: { return tonemap_aces(color); }
    }
}

// The curve, driven over the display's headroom.
//
// Every curve above lands in 0 to 1, which is a sheet of paper. A display with headroom is
// asked for the same picture with its highlights let out: the scene is divided by the
// headroom before the curve and multiplied by it after, so the midtones come out where they
// were and what would have clipped at white goes on up to the display's peak. An SDR display
// has a headroom of one and this is exactly the curve.
fn tonemap(color: vec3<f32>) -> vec3<f32> {
    let headroom = max(grading.display.z, 1.0);
    if headroom <= 1.0 {
        return tonemap_curve(color);
    }
    return tonemap_curve(color / headroom) * headroom;
}

// Rec.709 to Rec.2020, for the PQ encoding.
fn rec2020_from_rec709(color: vec3<f32>) -> vec3<f32> {
    let m = mat3x3<f32>(
        vec3<f32>(0.627404, 0.069097, 0.016391),
        vec3<f32>(0.329283, 0.919540, 0.088013),
        vec3<f32>(0.043313, 0.011362, 0.895595),
    );
    return max(m * color, vec3<f32>(0.0));
}

// SMPTE ST 2084, the inverse EOTF: nits in, a code value out.
fn pq_encode(nits: vec3<f32>) -> vec3<f32> {
    let m1 = 0.1593017578125;
    let m2 = 78.84375;
    let c1 = 0.8359375;
    let c2 = 18.8515625;
    let c3 = 18.6875;
    let y = pow(clamp(nits / 10000.0, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(m1));
    return pow((c1 + c2 * y) / (1.0 + c3 * y), vec3<f32>(m2));
}

// The display values, in whatever the surface takes.
//
// An sRGB surface takes them as they are and the GPU encodes them. The two HDR encodings are
// written in real units: scRGB is linear Rec.709 where 1.0 is 80 nits, and PQ is Rec.2020
// through ST 2084. Both start from the same picture, scaled so that display white -- 1.0 out
// of the grade -- is SDR white on the display.
fn encode_display(color: vec3<f32>) -> vec3<f32> {
    let encoding = u32(grading.display.x + 0.5);
    let paper_white = max(grading.display.y, 1.0);
    switch encoding {
        case 1u: { return color * (paper_white / 80.0); }
        case 2u: { return pq_encode(rec2020_from_rec709(color) * paper_white); }
        default: { return color; }
    }
}

// The grade, on display values: lift, gamma and gain, then the tint wheels, then contrast and
// saturation about middle grey, then the lookup table.
fn grade(input: vec3<f32>) -> vec3<f32> {
    var color = clamp(input, vec3<f32>(0.0), vec3<f32>(1.0));
    // Lift raises the floor, gain scales the ceiling, gamma bends between them.
    color = color * (grading.gain.rgb - grading.lift.rgb) + grading.lift.rgb;
    color = pow(max(color, vec3<f32>(0.0)), grading.gamma.rgb);

    // The three wheels, weighted by where the pixel sits.
    let l = luminance(color);
    let shadow_end = grading.highlights.w;
    let highlight_start = grading.film.w;
    let shadow_weight = 1.0 - smoothstep(0.0, shadow_end, l);
    let highlight_weight = smoothstep(highlight_start, 1.0, l);
    let midtone_weight = max(1.0 - shadow_weight - highlight_weight, 0.0);
    color *= grading.shadows.rgb * shadow_weight
        + grading.midtones.rgb * midtone_weight
        + grading.highlights.rgb * highlight_weight;

    // Contrast about middle grey, then saturation about the pixel's own luminance.
    color = (color - 0.18) * grading.gamma.w + 0.18;
    color = mix(vec3<f32>(luminance(max(color, vec3<f32>(0.0)))), color, grading.lift.w);
    color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));

    if grading.gain.w > 0.5 {
        // Half a texel in from each face, so the sampler interpolates inside the cube rather
        // than clamping at its edge. LUT_SIZE in lut.rs.
        let size = 32.0;
        let uvw = color * ((size - 1.0) / size) + 0.5 / size;
        color = textureSampleLevel(grade_lut, grade_lut_sampler, uvw, 0.0).rgb;
    }
    if grading.display.w > 0.5 {
        color = clamp(
            vec3<f32>(
                dot(grading.vision0.xyz, color),
                dot(grading.vision1.xyz, color),
                dot(grading.vision2.xyz, color),
            ),
            vec3<f32>(0.0),
            vec3<f32>(1.0),
        );
    }
    return color;
}

// A hash for the grain and the dither: one float from two, repeatable for a given seed.
fn grade_hash(p: vec2<f32>) -> f32 {
    let h = dot(p, vec2<f32>(127.1, 311.7));
    return fract(sin(h) * 43758.5453);
}

// The pixel this fragment is, in whole pixels.
fn grade_pixel(uv: vec2<f32>) -> vec2<f32> {
    return floor(uv / max(params.texel_size, vec2<f32>(1e-6)));
}

// Triangular probability density dither: the difference of two uniform samples, which spreads
// quantization error evenly instead of leaving the banding a single uniform sample does.
//
// It does not move with the frame, unlike the grain. A dither that changed every frame would
// be a shimmer on every flat surface, and it would mean two captures of the same frame were
// different files -- which is what a parity run compares.
fn dither(uv: vec2<f32>) -> f32 {
    if grading.grain.w < 0.5 {
        return 0.0;
    }
    let p = grade_pixel(uv);
    let a = grade_hash(p);
    let b = grade_hash(p + 17.0);
    return (a - b) / 255.0;
}

// Vignette, grain and the quantization dither, in screen space.
fn film_effects(input: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    var color = input;
    if grading.film.x > 0.0 {
        let d = (uv - 0.5) * 2.0;
        let r = pow(length(d) * 0.70710678, max(grading.film.y, 0.1) * 2.0);
        color *= clamp(1.0 - grading.film.x * r, 0.0, 1.0);
    }
    if grading.grain.x > 0.0 {
        let p = floor(grade_pixel(uv) / max(grading.grain.y, 0.5));
        let n = grade_hash(p + grading.grain.z) - 0.5;
        // Grain is strongest in the midtones, as film is: it has nothing to modulate in the
        // black and nothing left in the white.
        let l = luminance(color);
        color += n * grading.grain.x * 0.2 * (1.0 - abs(l * 2.0 - 1.0));
    }
    // The ceiling is display white on an SDR display and the display's peak on an HDR one.
    let ceiling = max(grading.display.z, 1.0);
    return clamp(color + dither(uv), vec3<f32>(0.0), vec3<f32>(ceiling));
}

// The grade, with the headroom an HDR display has.
//
// A grade is written against display values: its wheels, its contrast and above all its
// lookup table are defined on 0 to 1, and there is no entry in a cube for "twice white". So
// the picture is split -- what fits on a sheet of paper is graded, and the headroom above it
// carries through with the gain and nothing else.
fn grade_display(color: vec3<f32>) -> vec3<f32> {
    let ceiling = max(grading.display.z, 1.0);
    if ceiling <= 1.0 {
        return grade(color);
    }
    let sdr = min(color, vec3<f32>(1.0));
    let over = max(color - vec3<f32>(1.0), vec3<f32>(0.0));
    return grade(sdr) + over * grading.gain.rgb;
}

// Chromatic aberration: the channels sampled at slightly different distances from the centre,
// further apart towards the edge of the frame, as a lens does it.
fn scene_with_aberration(uv: vec2<f32>) -> vec3<f32> {
    let amount = grading.film.z;
    if amount <= 0.0 {
        return textureSample(source, linear_sampler, uv).rgb;
    }
    // Written in pixels at 1080p, so a frame of another height gets the same picture.
    let offset = (uv - 0.5) * amount * params.texel_size.y * 1.08;
    return vec3<f32>(
        textureSample(source, linear_sampler, uv + offset).r,
        textureSample(source, linear_sampler, uv).g,
        textureSample(source, linear_sampler, uv - offset).b,
    );
}

fn sensor_noise(cell: vec2<f32>, seed: f32) -> f32 {
    return fract(sin(dot(cell, vec2<f32>(12.9898, 78.233)) + seed * 37.719) * 43758.5453) - 0.5;
}

// The picture a thermal imager makes of the signal in `source` (common/thermal.wesl: hundredths of
// a kelvin over the air's, plus one): read by the sensor's own pixels, spread by its gain round
// the air's temperature with room left for what is far hotter, and noisy.
fn thermal_picture(uv: vec2<f32>) -> vec3<f32> {
    let size = vec2<f32>(textureDimensions(source));
    let cells = max(floor(size * params.thermal.w), vec2<f32>(1.0));
    let cell = floor(uv * cells);
    let at = (cell + 0.5) / cells;
    // What falls on one sensor pixel, from four places on it.
    let o = vec2<f32>(0.25, -0.25) / cells;
    let signal = 0.25 * (textureSampleLevel(source, linear_sampler, at + o.xx, 0.0).r
        + textureSampleLevel(source, linear_sampler, at + o.xy, 0.0).r
        + textureSampleLevel(source, linear_sampler, at + o.yx, 0.0).r
        + textureSampleLevel(source, linear_sampler, at + o.yy, 0.0).r);
    let kelvin = (signal - 1.0) * 100.0 * params.thermal.y;
    let middle = 0.4;
    // The two halves meet at the air's temperature with one slope, and neither ever clips.
    var value = middle + (1.0 - middle) * (1.0 - exp(-max(kelvin, 0.0) * 0.032));
    if kelvin < 0.0 {
        value = middle * exp(kelvin * 0.048);
    }
    if params.thermal.x < 0.0 {
        value = 1.0 - value;
    }
    // Noise of its own in every pixel of every frame, and a little that stays with its column and
    // with the line being read out.
    let seed = params.thermal_seed.x;
    let noise = 0.09 * sensor_noise(cell, seed)
        + 0.02 * sensor_noise(vec2<f32>(cell.x, 0.0), 0.0)
        + 0.03 * sensor_noise(vec2<f32>(0.0, cell.y), seed);
    value = clamp(value + noise * params.thermal.z, 0.0, 1.0);
    // `value` is how bright the picture looks; the target takes light.
    return vec3<f32>(pow(value, 2.2));
}

// Final image: scene + bloom, exposure, white balance, tonemap, grade, film. The output
// target is sRGB, so the GPU applies the gamma encoding.
@fragment
fn fs_composite(in: VertexOut) -> @location(0) vec4<f32> {
    if params.thermal.x != 0.0 {
        return vec4<f32>(encode_display(thermal_picture(in.uv)), 1.0);
    }
    let scene = scene_with_aberration(in.uv);
    let glow = textureSample(bloom, linear_sampler, in.uv).rgb;
    var color = (scene + glow * params.intensity) * composite_exposure();
    if params.debug_exposure > 0.5 {
        return vec4<f32>(exposure_ramp(color), 1.0);
    }
    // White balance is scene-referred: it is about the light, not about the picture.
    color *= grading.balance.rgb;
    if params.tonemap > 0.5 {
        color = tonemap(color);
    } else {
        color = clamp(color, vec3<f32>(0.0), vec3<f32>(max(grading.display.z, 1.0)));
    }
    let graded = film_effects(grade_display(color), in.uv);
    return vec4<f32>(encode_display(graded), 1.0);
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
