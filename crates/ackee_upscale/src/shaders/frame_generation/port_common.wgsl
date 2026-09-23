// FSR 3 frame generation, WGSL port for Ackee: the helpers every pass shares that are not tied to
// one component's constants. Ported from the parts of ffx_core_gpu_common.h and ffx_core_hlsl.h
// the passes use, from the AMD FidelityFX SDK v1.1.4, plus the port's own helpers (marked).
// See crates/ackee_upscale/LICENSES.md and src/frame_generation/mod.rs for what differs from the
// HLSL and why. The original notice:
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

// ---------------------------------------------------------------------------------------------
// ffx_core helpers.
// ---------------------------------------------------------------------------------------------

fn ffxSaturate(x: f32) -> f32 {
    return clamp(x, 0.0, 1.0);
}

fn ffxSaturate2(x: vec2<f32>) -> vec2<f32> {
    return clamp(x, vec2<f32>(0.0), vec2<f32>(1.0));
}

fn ffxSaturate3(x: vec3<f32>) -> vec3<f32> {
    return clamp(x, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn ffxFract(x: vec2<f32>) -> vec2<f32> {
    return x - floor(x);
}

fn ffxBitfieldExtract(src: u32, off: u32, bits: u32) -> u32 {
    let mask = (1u << bits) - 1u;
    return (src >> off) & mask;
}

fn ffxBitfieldInsertMask(src: u32, ins: u32, bits: u32) -> u32 {
    let mask = (1u << bits) - 1u;
    return (ins & mask) | (src & (~mask));
}

// SPD's thread layout (spd.wgsl calls it).
fn ffxRemapForWaveReduction(a: u32) -> vec2<u32> {
    return vec2<u32>(
        ffxBitfieldInsertMask(ffxBitfieldExtract(a, 2u, 3u), a, 1u),
        ffxBitfieldInsertMask(ffxBitfieldExtract(a, 3u, 3u), ffxBitfieldExtract(a, 1u, 2u), 2u));
}

// ffxLinearFromPQ. The SDK's pow(0, y) is 0 on D3D; PQ codes are not negative.
fn ffxLinearFromPQ(value: vec3<f32>) -> vec3<f32> {
    let p = PowNonNegative3(value, 0.0126833);
    return PowNonNegative3(ffxSaturate3(p - vec3<f32>(0.835938)) / (vec3<f32>(18.8516) - vec3<f32>(18.6875) * p), 6.27739);
}

// ffxLinearFromSrgb: ffxZeroOneSelect(ffxZeroOneIsSigned(value - 0.04045), value / 12.92,
// pow(value / 1.055 + 0.055 / 1.055, 2.4)), the linear segment below 0.04045 (at 0.04045 itself
// the sign test reads 0 and picks the curve). Encoded values below -0.0521 make the SDK's
// unselected pow a NaN that poisons the select; here they take the linear segment.
fn ffxLinearFromSrgb(value: vec3<f32>) -> vec3<f32> {
    let j = vec3<f32>(0.04045, 1.0 / 12.92, 2.4);
    let k = vec2<f32>(1.0 / 1.055, 0.055 / 1.055);
    return select(PowNonNegative3(value * k.x + k.y, j.z), value * j.y, value < vec3<f32>(j.x));
}

// ---------------------------------------------------------------------------------------------
// Port helpers (not in the SDK).
// ---------------------------------------------------------------------------------------------

// D3D reads a texel outside a resource as zero and drops a write outside it. WGSL leaves both to
// the implementation, so every load and store goes through a bounds check.
fn InBounds(pos: vec2<i32>, size: vec2<i32>) -> bool {
    return all(bitcast<vec2<u32>>(pos) < bitcast<vec2<u32>>(size));
}

// For sampled textures only. A storage texture's bounds come from the constants (the maximum
// render size or the display size the resources were made for), never from textureDimensions:
// naga's HLSL backend wraps that query in one `NagaRWDimensions2D` function per storage format
// but types the parameter by the HLSL element type, so two formats sharing one (rg32float and
// rgba16float are both `RWTexture2D<float4>`) define the same function twice, which FXC and DXC
// both refuse.
fn TextureSize(dims: vec2<u32>) -> vec2<i32> {
    return vec2<i32>(dims);
}

// pow(x, y) for y > 0. D3D computes pow as exp2(y * log2(x)): 0 at x = 0, and NaN for x < 0,
// which every caller turns into 0 (a max with 0, or a conversion to an integer). WGSL leaves
// both to the implementation, so both are written out as 0.
fn PowNonNegative(x: f32, y: f32) -> f32 {
    if (x <= 0.0) {
        return 0.0;
    }
    return pow(x, y);
}

fn PowNonNegative3(x: vec3<f32>, y: f32) -> vec3<f32> {
    return vec3<f32>(PowNonNegative(x.x, y), PowNonNegative(x.y, y), PowNonNegative(x.z, y));
}

// The IEEE half-precision bits nearest to v (round to nearest, ties to even), as D3D's f32tof16
// and a store to a 16-bit float format produce them, with bit arithmetic rather than
// pack2x16float, whose rounding WGSL leaves to the implementation. Values beyond the half range
// saturate at +-65504.
fn F32ToF16Bits(v: f32) -> u32 {
    let x = clamp(v, -65504.0, 65504.0);
    let bits = bitcast<u32>(x);
    let sign = (bits >> 16u) & 0x8000u;
    let magnitude = bits & 0x7fffffffu;
    if (magnitude >= 0x38800000u) {
        // A normal half (2^-14 and up): keep ten mantissa bits and rebias the exponent.
        let rounded = magnitude + 0x0fffu + ((magnitude >> 13u) & 1u);
        return sign | ((rounded >> 13u) - (112u << 10u));
    }
    // A subnormal half: a whole number of 2^-24 steps. round() is to nearest even.
    let steps = u32(round(bitcast<f32>(magnitude) * 16777216.0));
    return sign | steps;
}

// The value of the half-precision bits in the low 16 bits of h (D3D's f16tof32), with bit
// arithmetic: unpack2x16float needs a capability not every WebGPU device has.
fn F16BitsToF32(h: u32) -> f32 {
    let sign = (h & 0x8000u) << 16u;
    let exponent = (h >> 10u) & 0x1fu;
    let mantissa = h & 0x3ffu;
    if (exponent == 0u) {
        // Zero or a subnormal half: a whole number of 2^-24 steps.
        return bitcast<f32>(sign | bitcast<u32>(f32(mantissa) * (1.0 / 16777216.0)));
    }
    if (exponent == 31u) {
        // Infinity or NaN, which F32ToF16Bits never produces.
        return bitcast<f32>(sign | 0x7f800000u | (mantissa << 13u));
    }
    return bitcast<f32>(sign | ((exponent + 112u) << 23u) | (mantissa << 13u));
}

// What a 16-bit float format holds for v.
fn QuantizeF16(v: f32) -> f32 {
    return F16BitsToF32(F32ToF16Bits(v));
}

fn QuantizeF16x2(v: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(QuantizeF16(v.x), QuantizeF16(v.y));
}

// An R16G16B16A16_FLOAT texel kept in a storage buffer: two words of two halves each.
fn PackF16x4(v: vec4<f32>) -> vec2<u32> {
    return vec2<u32>(F32ToF16Bits(v.x) | (F32ToF16Bits(v.y) << 16u), F32ToF16Bits(v.z) | (F32ToF16Bits(v.w) << 16u));
}

fn UnpackF16x4(p: vec2<u32>) -> vec4<f32> {
    return vec4<f32>(F16BitsToF32(p.x), F16BitsToF32(p.x >> 16u), F16BitsToF32(p.y), F16BitsToF32(p.y >> 16u));
}

// normalize(v), with D3D's NaN for a zero vector written as a zero vector. Every caller feeds the
// result to a max with 0 or a dot product that the NaN would turn into 0.
fn NormalizeOrZero(v: vec2<f32>) -> vec2<f32> {
    let l = length(v);
    if (l > 0.0) {
        return v / l;
    }
    return vec2<f32>(0.0);
}
