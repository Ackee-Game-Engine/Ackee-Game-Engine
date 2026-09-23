// FSR 1 EASU (Edge Adaptive Spatial Upsampling) as a fragment pass (see fsr1.rs). Ported from
// the 32-bit path of the FidelityFX SDK v1.1.4 (gpu/fsr1/ffx_fsr1.h, ffxFsrEasuFloat and its
// helpers) under the licence that follows. Appended to fsr1_common.wgsl.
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
// - The SDK fetches its 12 taps with four gathers per channel. WGSL's textureGather becomes
//   GLSL's textureGather, which GLSL ES 3.00 (WebGL2) does not have, so this port reads the same
//   12 texels with textureLoad (texelFetch). It needs no sampler, and the gather centres of
//   con1 to con3 are not needed either: only con0 is uploaded.
// - The texel coordinates are clamped to the valid source rectangle rather than to the
//   texture's edge, so a source drawn into the corner of a larger pooled texture does not bleed
//   in what lies beyond it.
// - A source read through an sRGB view (the hardware decodes it to linear) is encoded again
//   and rounded back to its 8-bit value before filtering, and the result is decoded when the
//   target is an sRGB format (the hardware encodes it again), so the filter always runs on
//   encoded values as FSR 1 expects.

struct EasuParams {
    // ffxFsrPopulateEasuConstants' con0: the output pixel to source pixel scale (xy) and
    // offset (zw).
    con0: vec4<f32>,
    // The last texel of the valid source rectangle.
    source_max: vec2<i32>,
    // Non-zero when the source view decodes sRGB, so the loads return linear values.
    source_srgb: u32,
    // Non-zero when the target is an sRGB format, so the pass must write linear values.
    target_srgb: u32,
}

@group(0) @binding(0) var<uniform> easu: EasuParams;
@group(0) @binding(1) var easu_source: texture_2d<f32>;

fn easu_tap(f: vec2<i32>, offset: vec2<i32>) -> vec3<f32> {
    let p = clamp(f + offset, vec2<i32>(0), easu.source_max);
    let c = textureLoad(easu_source, p, 0).rgb;
    if easu.source_srgb != 0u {
        // Every sRGB format stores 8 bits a channel, so rounding the encoded value to the
        // nearest 1/255 recovers the stored byte exactly, whatever the decode and pow() lost.
        return round(fsr_linear_to_srgb(c) * 255.0) / 255.0;
    }
    return c;
}

// fsrEasuSetFloat: one bilinear quarter's contribution to the direction (xy) and the length
// (z), from the '+' of luma around 'c':
//    a
//  b c d
//    e
fn easu_set(weight: f32, l_a: f32, l_b: f32, l_c: f32, l_d: f32, l_e: f32) -> vec3<f32> {
    // Direction is the '+' diff. Length converts gradient reversal to 0, smoothly to
    // non-reversal at 1, shaped, then adds the horizontal and vertical terms.
    let dc = l_d - l_c;
    let cb = l_c - l_b;
    var length_x = max(abs(dc), abs(cb));
    length_x = fsr_rcp_approx(length_x);
    let direction_x = l_d - l_b;
    length_x = saturate(abs(direction_x) * length_x);
    length_x *= length_x;

    let ec = l_e - l_c;
    let ca = l_c - l_a;
    var length_y = max(abs(ec), abs(ca));
    length_y = fsr_rcp_approx(length_y);
    let direction_y = l_e - l_a;
    length_y = saturate(abs(direction_y) * length_y);
    length_y *= length_y;

    return vec3<f32>(direction_x * weight, direction_y * weight, length_x * weight + length_y * weight);
}

// fsrEasuTapFloat: one tap's weight in the approximate, anisotropic Lanczos 2 window.
fn easu_weight(
    offset: vec2<f32>,
    direction: vec2<f32>,
    anisotropy: vec2<f32>,
    lobe: f32,
    clip: f32,
) -> f32 {
    // Rotate the offset by the direction, then apply the anisotropy.
    var v = vec2<f32>(
        offset.x * direction.x + offset.y * direction.y,
        offset.x * -direction.y + offset.y * direction.x,
    );
    v *= anisotropy;
    // Limit to the window, as at a corner two taps can easily be outside.
    let d2 = min(v.x * v.x + v.y * v.y, clip);
    // Lanczos 2 without sin, rcp or sqrt:
    //  (25/16 * (2/5 * x^2 - 1)^2 - (25/16 - 1)) * (1/4 * x^2 - 1)^2
    // with the window's 1/4 replaced by `lobe`, which moves the negative lobe.
    var wb = (2.0 / 5.0) * d2 - 1.0;
    var wa = lobe * d2 - 1.0;
    wb *= wb;
    wa *= wa;
    wb = (25.0 / 16.0) * wb - (25.0 / 16.0 - 1.0);
    return wb * wa;
}

@fragment
fn fs_easu(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    // The position of 'f' and the fraction past it.
    let ip = floor(position.xy);
    var pp = ip * easu.con0.xy + easu.con0.zw;
    let fp = floor(pp);
    pp -= fp;
    let f0 = vec2<i32>(fp);

    // The 12-tap kernel.
    //    b c
    //  e f g h
    //  i j k l
    //    n o
    let b = easu_tap(f0, vec2<i32>(0, -1));
    let c = easu_tap(f0, vec2<i32>(1, -1));
    let e = easu_tap(f0, vec2<i32>(-1, 0));
    let f = easu_tap(f0, vec2<i32>(0, 0));
    let g = easu_tap(f0, vec2<i32>(1, 0));
    let h = easu_tap(f0, vec2<i32>(2, 0));
    let i = easu_tap(f0, vec2<i32>(-1, 1));
    let j = easu_tap(f0, vec2<i32>(0, 1));
    let k = easu_tap(f0, vec2<i32>(1, 1));
    let l = easu_tap(f0, vec2<i32>(2, 1));
    let n = easu_tap(f0, vec2<i32>(0, 2));
    let o = easu_tap(f0, vec2<i32>(1, 2));

    let b_l = fsr_luma2(b);
    let c_l = fsr_luma2(c);
    let e_l = fsr_luma2(e);
    let f_l = fsr_luma2(f);
    let g_l = fsr_luma2(g);
    let h_l = fsr_luma2(h);
    let i_l = fsr_luma2(i);
    let j_l = fsr_luma2(j);
    let k_l = fsr_luma2(k);
    let l_l = fsr_luma2(l);
    let n_l = fsr_luma2(n);
    let o_l = fsr_luma2(o);

    // Accumulate the direction and length over the four bilinear quarters:
    //  s t
    //  u v
    var acc = easu_set((1.0 - pp.x) * (1.0 - pp.y), b_l, e_l, f_l, g_l, j_l);
    acc += easu_set(pp.x * (1.0 - pp.y), c_l, f_l, g_l, h_l, k_l);
    acc += easu_set((1.0 - pp.x) * pp.y, f_l, i_l, j_l, k_l, n_l);
    acc += easu_set(pp.x * pp.y, g_l, j_l, k_l, l_l, o_l);
    var dir = acc.xy;
    var len = acc.z;

    // Normalise with the approximation, and clean up close to zero.
    let dir2 = dir * dir;
    var dir_r = dir2.x + dir2.y;
    let zero = dir_r < 1.0 / 32768.0;
    dir_r = fsr_rsqrt_approx(dir_r);
    dir_r = select(dir_r, 1.0, zero);
    dir.x = select(dir.x, 1.0, zero);
    dir *= dir_r;

    // Transform the length from {0 to 2} to {0 to 1}, and shape it with a square.
    len = len * 0.5;
    len *= len;

    // Stretch the kernel from 1.0 horizontally or vertically to sqrt(2.0) on a diagonal.
    let stretch = (dir.x * dir.x + dir.y * dir.y) * fsr_rcp_approx(max(abs(dir.x), abs(dir.y)));

    // The anisotropic length after rotation: x goes from 1.0 to 'stretch' on edges, y from
    // 1.0 to 0.5.
    let len2 = vec2<f32>(1.0 + (stretch - 1.0) * len, 1.0 - 0.5 * len);

    // With the amount of edge, the window shifts from +/- sqrt(2.0) to slightly beyond 2.0,
    // and the distance^2 clip sits at the end of the window.
    let lob = 0.5 + ((1.0 / 4.0 - 0.04) - 0.5) * len;
    let clp = fsr_rcp_approx(lob);

    // The min and max of the four nearest, for deringing.
    let min4 = min(min(min(f, g), j), k);
    let max4 = max(max(max(f, g), j), k);

    // Accumulate, in the SDK's order.
    var colour = vec3<f32>(0.0);
    var weight = 0.0;
    var w = easu_weight(vec2<f32>(0.0, -1.0) - pp, dir, len2, lob, clp);
    colour += b * w;
    weight += w;
    w = easu_weight(vec2<f32>(1.0, -1.0) - pp, dir, len2, lob, clp);
    colour += c * w;
    weight += w;
    w = easu_weight(vec2<f32>(-1.0, 1.0) - pp, dir, len2, lob, clp);
    colour += i * w;
    weight += w;
    w = easu_weight(vec2<f32>(0.0, 1.0) - pp, dir, len2, lob, clp);
    colour += j * w;
    weight += w;
    w = easu_weight(vec2<f32>(0.0, 0.0) - pp, dir, len2, lob, clp);
    colour += f * w;
    weight += w;
    w = easu_weight(vec2<f32>(-1.0, 0.0) - pp, dir, len2, lob, clp);
    colour += e * w;
    weight += w;
    w = easu_weight(vec2<f32>(1.0, 1.0) - pp, dir, len2, lob, clp);
    colour += k * w;
    weight += w;
    w = easu_weight(vec2<f32>(2.0, 1.0) - pp, dir, len2, lob, clp);
    colour += l * w;
    weight += w;
    w = easu_weight(vec2<f32>(2.0, 0.0) - pp, dir, len2, lob, clp);
    colour += h * w;
    weight += w;
    w = easu_weight(vec2<f32>(1.0, 0.0) - pp, dir, len2, lob, clp);
    colour += g * w;
    weight += w;
    w = easu_weight(vec2<f32>(1.0, 2.0) - pp, dir, len2, lob, clp);
    colour += o * w;
    weight += w;
    w = easu_weight(vec2<f32>(0.0, 2.0) - pp, dir, len2, lob, clp);
    colour += n * w;
    weight += w;

    // Normalise and dering.
    var pix = min(max4, max(min4, colour * (1.0 / weight)));
    if easu.target_srgb != 0u {
        pix = fsr_srgb_to_linear(pix);
    }
    return vec4<f32>(pix, 1.0);
}
