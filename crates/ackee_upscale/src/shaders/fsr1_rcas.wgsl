// FSR 1 RCAS (Robust Contrast Adaptive Sharpening) as a fragment pass (see fsr1.rs). Ported
// from the 32-bit path of the FidelityFX SDK v1.1.4 (gpu/fsr1/ffx_fsr1.h, FsrRcasF, with
// FSR_RCAS_DENOISE defined as the SDK's own RCAS pass defines it) under the licence that
// follows. Appended to fsr1_common.wgsl.
//
// This file is part of the FidelityFX SDK.
//
// Copyright (C) 2024 Advanced Micro Devices, Inc.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files(the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and /or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions :
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//
// Deviations from the SDK:
//
// - Loads are clamped to the image, where the SDK's out-of-bounds Load returns zero (which
//   turns the sharpening off along the border).
// - The limiters divide by zero on a black ring (mx4 = 0) and on a white one (mn4 = 1). HLSL's
//   max() returns the operand that is not NaN; WGSL leaves that to the implementation (GLSL's
//   max returns the NaN), so the port picks the finite limiter explicitly, which is the D3D
//   result without the NaN.
// - The result is decoded to linear when the target is an sRGB format (the hardware encodes it
//   again).

// This is set at the limit of providing unnatural results for sharpening.
const FSR_RCAS_LIMIT: f32 = 0.25 - (1.0 / 16.0);

struct RcasParams {
    // FsrRcasCon's con.x: the sharpness as a linear amount, exp2(-stops).
    sharpness: f32,
    // Non-zero when the target is an sRGB format, so the pass must write linear values.
    target_srgb: u32,
    // The last texel of the image.
    source_max: vec2<i32>,
}

@group(0) @binding(0) var<uniform> rcas: RcasParams;
@group(0) @binding(1) var rcas_source: texture_2d<f32>;

fn rcas_load(p: vec2<i32>) -> vec3<f32> {
    return textureLoad(rcas_source, clamp(p, vec2<i32>(0), rcas.source_max), 0).rgb;
}

@fragment
fn fs_rcas(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    // The minimal 3x3 neighbourhood:
    //    b
    //  d e f
    //    h
    let sp = vec2<i32>(floor(position.xy));
    let b = rcas_load(sp + vec2<i32>(0, -1));
    let d = rcas_load(sp + vec2<i32>(-1, 0));
    let e = rcas_load(sp);
    let f = rcas_load(sp + vec2<i32>(1, 0));
    let h = rcas_load(sp + vec2<i32>(0, 1));

    // Luma times two.
    let b_l = fsr_luma2(b);
    let d_l = fsr_luma2(d);
    let e_l = fsr_luma2(e);
    let f_l = fsr_luma2(f);
    let h_l = fsr_luma2(h);

    // Noise detection.
    var nz = 0.25 * b_l + 0.25 * d_l + 0.25 * f_l + 0.25 * h_l - e_l;
    let luma_range = max(max(max(b_l, d_l), max(e_l, f_l)), h_l) - min(min(min(b_l, d_l), min(e_l, f_l)), h_l);
    nz = saturate(abs(nz) * fsr_rcp_medium(luma_range));
    nz = -0.5 * nz + 1.0;

    // The min and max of the ring.
    let mn4 = min(min(min(b, d), f), h);
    let mx4 = max(max(max(b, d), f), h);

    // The limiters, which need to be high-precision reciprocals.
    let peak = vec2<f32>(1.0, -1.0 * 4.0);
    let hit_min = mn4 * (vec3<f32>(1.0) / (4.0 * mx4));
    let hit_max = (peak.x - mx4) * (vec3<f32>(1.0) / (4.0 * mn4 + peak.y));
    // max(-hit_min, hit_max) with D3D's NaN rule: a black ring makes hit_min 0 * inf and a
    // white one makes hit_max 0 * inf, and the other operand is the answer.
    let lobe3 = select(
        select(max(-hit_min, hit_max), hit_max, mx4 <= vec3<f32>(0.0)),
        -hit_min,
        mn4 >= vec3<f32>(1.0),
    );
    var lobe = max(-FSR_RCAS_LIMIT, min(max(max(lobe3.r, lobe3.g), lobe3.b), 0.0)) * rcas.sharpness;

    // Apply the noise removal.
    lobe *= nz;

    // Resolve, which needs the medium-precision reciprocal to avoid visible tonality changes.
    let rcp_l = fsr_rcp_medium(4.0 * lobe + 1.0);
    var pix = (lobe * b + lobe * d + lobe * h + lobe * f + e) * rcp_l;
    if rcas.target_srgb != 0u {
        pix = fsr_srgb_to_linear(pix);
    }
    return vec4<f32>(pix, 1.0);
}
