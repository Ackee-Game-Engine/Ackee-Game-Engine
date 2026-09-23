// FSR 1 for the Downlevel tier (see fsr1.rs): what the EASU and RCAS passes share. The
// approximations below are ported from the FidelityFX SDK v1.1.4 (gpu/ffx_core_gpu_common.h),
// under the licence that follows.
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

// A triangle that covers the viewport; draw it with `draw(0..3, 0..1)`.
@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// ffxApproximateReciprocal: a low-precision 1/x from the float's bits.
fn fsr_rcp_approx(value: f32) -> f32 {
    return bitcast<f32>(0x7ef07ebbu - bitcast<u32>(value));
}

// ffxApproximateReciprocalMedium: one Newton step on a better-seeded 1/x.
fn fsr_rcp_medium(value: f32) -> f32 {
    let b = bitcast<f32>(0x7ef19fffu - bitcast<u32>(value));
    return b * (-b * value + 2.0);
}

// ffxApproximateReciprocalSquareRoot: a low-precision 1/sqrt(x) from the float's bits.
fn fsr_rsqrt_approx(value: f32) -> f32 {
    return bitcast<f32>(0x5f347d74u - (bitcast<u32>(value) >> 1u));
}

// The SDK's "luma times two" in two multiply-adds: 0.5 b + (0.5 r + g).
fn fsr_luma2(colour: vec3<f32>) -> f32 {
    return colour.b * 0.5 + (colour.r * 0.5 + colour.g);
}

// The exact sRGB transfer function, linear to encoded. FSR 1 filters in the encoded
// (perceptual) space, so a source read through an sRGB view is re-encoded before filtering.
fn fsr_linear_to_srgb(linear: vec3<f32>) -> vec3<f32> {
    let c = clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = c * 12.92;
    let high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, c <= vec3<f32>(0.0031308));
}

// The exact sRGB transfer function, encoded to linear: the inverse of the above, so that a
// pass writing to an sRGB target stores the encoded value it computed once the hardware has
// encoded it again.
fn fsr_srgb_to_linear(encoded: vec3<f32>) -> vec3<f32> {
    let c = clamp(encoded, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = c / 12.92;
    let high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}
