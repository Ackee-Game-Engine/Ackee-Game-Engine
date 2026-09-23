// FSR 3.1 upscaler, WGSL port for Ackee: the RCAS sharpening pass (FSR 1's robust contrast
// adaptive sharpening with its noise removal, on the exposed upscaled colour).
// Ported from ffx_fsr3upscaler_rcas.h, ffx_fsr3upscaler_rcas_pass.hlsl and the 32-bit FsrRcasF
// in ffx_fsr1.h from the AMD FidelityFX SDK v1.1.4. See crates/ackee_upscale/LICENSES.md. The
// original notice:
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

// #include common.wgsl

@group(0) @binding(1) var r_rcas_input: texture_2d<f32>;
@group(0) @binding(2) var rw_upscaled_output: texture_storage_2d<rgba16float, write>;

fn LoadRCAS_Input(iPxPos: vec2<i32>) -> vec4<f32> {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_rcas_input)))) {
        return textureLoad(r_rcas_input, iPxPos, 0);
    }
    return vec4<f32>(0.0);
}

fn StoreUpscaledOutput(iPxPos: vec2<i32>, fColor: vec3<f32>) {
    // The output texture may be larger than the output size; nothing outside it is written.
    if (InBounds(iPxPos, min(UpscaleSize(), TextureSize(textureDimensions(rw_upscaled_output))))) {
        textureStore(rw_upscaled_output, iPxPos, vec4<f32>(fColor, 1.0));
    }
}

fn WriteUpscaledOutput(iPxHrPos: vec2<u32>, fUpscaledColor: vec3<f32>) {
    StoreUpscaledOutput(vec2<i32>(iPxHrPos), fUpscaledColor);
}

fn FsrRcasLoadF(p: vec2<i32>) -> vec4<f32> {
    var fColor = LoadRCAS_Input(p);

    fColor = vec4<f32>(fColor.rgb * Exposure(), fColor.a);

    return fColor;
}

// ffx_fsr1.h
const FSR_RCAS_LIMIT: f32 = 0.25 - (1.0 / 16.0);

// max(-hitMin, hitMax) for one channel with D3D's arithmetic where it matters: rcp(0) is +inf,
// 0 * inf is NaN, and max() returns the other operand when one is NaN. WGSL defines none of
// those, and a black or saturated ring reaches them.
fn FsrRcasLobe(mn4: f32, mx4: f32) -> f32 {
    let peakC = vec2<f32>(1.0, -1.0 * 4.0);
    let fMinDenominator = 4.0 * mx4;
    let fMaxDenominator = 4.0 * mn4 + peakC.y;

    // hitMin = mn4 * rcp(4 * mx4): with mx4 == 0 it is NaN (mn4 == 0) or -inf (mn4 < 0).
    var bHitMinValid = fMinDenominator != 0.0;
    var fNegHitMin = 0.0;
    if (bHitMinValid) {
        fNegHitMin = -(mn4 * (1.0 / fMinDenominator));
    } else if (mn4 < 0.0) {
        bHitMinValid = true;
        fNegHitMin = FSR3UPSCALER_FP32_MAX; // -(-inf); the lobe is clamped to at most 0 anyway
    }

    // hitMax = (1 - mx4) * rcp(4 * mn4 - 4): with mn4 == 1 it is NaN (mx4 == 1) or -inf.
    var bHitMaxValid = fMaxDenominator != 0.0;
    var fHitMax = 0.0;
    if (bHitMaxValid) {
        fHitMax = (peakC.x - mx4) * (1.0 / fMaxDenominator);
    } else if (mx4 < 1.0) {
        bHitMaxValid = true;
        fHitMax = FSR3UPSCALER_FP32_MAX;
    } else if (mx4 > 1.0) {
        bHitMaxValid = true;
        fHitMax = -FSR3UPSCALER_FP32_MAX;
    }

    if (bHitMinValid && bHitMaxValid) {
        return max(fNegHitMin, fHitMax);
    }
    if (bHitMinValid) {
        return fNegHitMin;
    }
    // hitMin is NaN only when mx4 == 0, and then mn4 <= 0 and hitMax is finite.
    return fHitMax;
}

fn FsrRcasF(ip: vec2<u32>, con: vec4<u32>) -> vec3<f32> {
    // Algorithm uses minimal 3x3 pixel neighborhood.
    //    b
    //  d e f
    //    h
    let sp = vec2<i32>(ip);
    let b = FsrRcasLoadF(sp + vec2<i32>(0, -1)).rgb;
    let d = FsrRcasLoadF(sp + vec2<i32>(-1, 0)).rgb;
    let e = FsrRcasLoadF(sp).rgb;
    let f = FsrRcasLoadF(sp + vec2<i32>(1, 0)).rgb;
    let h = FsrRcasLoadF(sp + vec2<i32>(0, 1)).rgb;
    // Rename (32-bit) or regroup (16-bit).
    let bR = b.r;
    let bG = b.g;
    let bB = b.b;
    let dR = d.r;
    let dG = d.g;
    let dB = d.b;
    let eR = e.r;
    let eG = e.g;
    let eB = e.b;
    let fR = f.r;
    let fG = f.g;
    let fB = f.b;
    let hR = h.r;
    let hG = h.g;
    let hB = h.b;
    // Run optional input transform (FsrRcasInputF is empty in FSR 3).
    // Luma times 2.
    let bL = bB * 0.5 + (bR * 0.5 + bG);
    let dL = dB * 0.5 + (dR * 0.5 + dG);
    let eL = eB * 0.5 + (eR * 0.5 + eG);
    let fL = fB * 0.5 + (fR * 0.5 + fG);
    let hL = hB * 0.5 + (hR * 0.5 + hG);
    // Noise detection.
    var nz = 0.25 * bL + 0.25 * dL + 0.25 * fL + 0.25 * hL - eL;
    nz = ffxSaturate(abs(nz) * ffxApproximateReciprocalMedium(ffxMax3(ffxMax3(bL, dL, eL), fL, hL) - ffxMin3(ffxMin3(bL, dL, eL), fL, hL)));
    nz = -0.5 * nz + 1.0;
    // Min and max of ring.
    let mn4R = min(ffxMin3(bR, dR, fR), hR);
    let mn4G = min(ffxMin3(bG, dG, fG), hG);
    let mn4B = min(ffxMin3(bB, dB, fB), hB);
    let mx4R = max(ffxMax3(bR, dR, fR), hR);
    let mx4G = max(ffxMax3(bG, dG, fG), hG);
    let mx4B = max(ffxMax3(bB, dB, fB), hB);
    // Limiters, these need to be high precision RCPs.
    let lobeR = FsrRcasLobe(mn4R, mx4R);
    let lobeG = FsrRcasLobe(mn4G, mx4G);
    let lobeB = FsrRcasLobe(mn4B, mx4B);
    var lobe = max(-FSR_RCAS_LIMIT, min(ffxMax3(lobeR, lobeG, lobeB), 0.0)) * bitcast<f32>(con.x);
    // Apply noise removal (FSR_RCAS_DENOISE).
    lobe *= nz;
    // Resolve, which needs the medium precision rcp approximation to avoid visible tonality changes.
    let rcpL = ffxApproximateReciprocalMedium(4.0 * lobe + 1.0);
    let pixR = (lobe * bR + lobe * dR + lobe * hR + lobe * fR + eR) * rcpL;
    let pixG = (lobe * bG + lobe * dG + lobe * hG + lobe * fG + eG) * rcpL;
    let pixB = (lobe * bB + lobe * dB + lobe * hB + lobe * fB + eB) * rcpL;
    return vec3<f32>(pixR, pixG, pixB);
}

fn CurrFilter(pos: vec2<u32>) {
    var c = FsrRcasF(pos, RCASConfig());

    c /= Exposure();

    WriteUpscaledOutput(pos, c);
}

fn RCAS(LocalThreadId: vec3<u32>, WorkGroupId: vec3<u32>, Dtid: vec3<u32>) {
    // Do remapping of local xy in workgroup for a more PS-like swizzle pattern.
    var gxy = ffxRemapForQuad(LocalThreadId.x) + vec2<u32>(WorkGroupId.x << 4u, WorkGroupId.y << 4u);
    CurrFilter(gxy);
    gxy.x += 8u;
    CurrFilter(gxy);
    gxy.y += 8u;
    CurrFilter(gxy);
    gxy.x -= 8u;
    CurrFilter(gxy);
}

@compute @workgroup_size(64, 1, 1)
fn cs_rcas(@builtin(local_invocation_id) localThreadId: vec3<u32>, @builtin(workgroup_id) workGroupId: vec3<u32>, @builtin(global_invocation_id) dispatchThreadId: vec3<u32>) {
    RCAS(localThreadId, workGroupId, dispatchThreadId);
}
