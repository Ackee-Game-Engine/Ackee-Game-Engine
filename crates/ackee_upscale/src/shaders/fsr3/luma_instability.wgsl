// FSR 3.1 upscaler, WGSL port for Ackee: the luma instability pass (four frames of luma history
// and how much a pixel flickers between them).
// Ported from ffx_fsr3upscaler_luma_instability.h and
// ffx_fsr3upscaler_luma_instability_pass.hlsl from the AMD FidelityFX SDK v1.1.4. See
// crates/ackee_upscale/LICENSES.md. The original notice:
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

@group(0) @binding(1) var r_dilated_reactive_masks: texture_2d<f32>;
@group(0) @binding(2) var r_dilated_motion_vectors: texture_2d<f32>;
@group(0) @binding(3) var r_luma_history: texture_2d<f32>;
@group(0) @binding(4) var r_farthest_depth_mip1: texture_2d<f32>;
@group(0) @binding(5) var r_current_luma: texture_2d<f32>;
@group(0) @binding(6) var s_LinearClamp: sampler;
@group(0) @binding(7) var rw_luma_history: texture_storage_2d<rgba16float, write>;
@group(0) @binding(8) var rw_luma_instability: texture_storage_2d<rgba16float, write>;

fn SampleDilatedReactiveMasks(fUV: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(r_dilated_reactive_masks, s_LinearClamp, fUV, 0.0);
}

fn LoadDilatedMotionVector(iPxInput: vec2<i32>) -> vec2<f32> {
    if (InBounds(iPxInput, TextureSize(textureDimensions(r_dilated_motion_vectors)))) {
        return textureLoad(r_dilated_motion_vectors, iPxInput, 0).xy;
    }
    return vec2<f32>(0.0);
}

fn SampleLumaHistory(fUV: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(r_luma_history, s_LinearClamp, fUV, 0.0);
}

fn GetFarthestDepthMip1ResourceDimensions() -> vec2<i32> {
    return vec2<i32>(textureDimensions(r_farthest_depth_mip1));
}

fn SampleFarthestDepthMip1(fUV: vec2<f32>) -> f32 {
    return textureSampleLevel(r_farthest_depth_mip1, s_LinearClamp, fUV, 0.0).x;
}

fn SampleCurrentLuma(fUV: vec2<f32>) -> f32 {
    return textureSampleLevel(r_current_luma, s_LinearClamp, fUV, 0.0).x;
}

fn StoreLumaHistory(iPxPos: vec2<i32>, fLumaHistory: vec4<f32>) {
    if (InBounds(iPxPos, TextureSize(textureDimensions(rw_luma_history)))) {
        textureStore(rw_luma_history, iPxPos, fLumaHistory);
    }
}

fn StoreLumaInstability(iPxPos: vec2<i32>, fLumaInstability: f32) {
    if (InBounds(iPxPos, TextureSize(textureDimensions(rw_luma_instability)))) {
        textureStore(rw_luma_instability, iPxPos, vec4<f32>(fLumaInstability, 0.0, 0.0, 0.0));
    }
}

struct LumaInstabilityFactorData {
    fLumaHistory: vec4<f32>,
    fLumaInstabilityFactor: f32,
}

fn ComputeLumaInstabilityFactor(dataIn: LumaInstabilityFactorData, fCurrentFrameLuma: f32, fFarthestDepthInMeters: f32) -> LumaInstabilityFactorData {
    var data = dataIn;
    let N_MINUS_1 = 0;
    let N_MINUS_2 = 1;
    let N_MINUS_3 = 2;
    let N_MINUS_4 = 3;

    var fLumaInstability = 0.0;
    let fDiffs0 = (fCurrentFrameLuma - data.fLumaHistory[N_MINUS_1]);
    let fSimilarity0 = MinDividedByMaxOr(fCurrentFrameLuma, data.fLumaHistory[N_MINUS_1], 1.0);

    var fMaxSimilarity = fSimilarity0;

    if (fSimilarity0 < 1.0) {
        for (var i = N_MINUS_2; i <= N_MINUS_4; i++) {
            let fDiffs1 = (fCurrentFrameLuma - data.fLumaHistory[i]);
            let fSimilarity1 = MinDividedByMax(fCurrentFrameLuma, data.fLumaHistory[i]);

            if (sign(fDiffs0) == sign(fDiffs1)) {

                fMaxSimilarity = max(fMaxSimilarity, fSimilarity1);
            }
        }

        fLumaInstability = f32(fMaxSimilarity > fSimilarity0);
    }

    // Shift history
    data.fLumaHistory[N_MINUS_4] = data.fLumaHistory[N_MINUS_3];
    data.fLumaHistory[N_MINUS_3] = data.fLumaHistory[N_MINUS_2];
    data.fLumaHistory[N_MINUS_2] = data.fLumaHistory[N_MINUS_1];
    data.fLumaHistory[N_MINUS_1] = fCurrentFrameLuma;

    data.fLumaHistory /= Exposure();

    data.fLumaInstabilityFactor = fLumaInstability * f32(data.fLumaHistory[N_MINUS_4] != 0.0);

    return data;
}

fn LumaInstability(iPxPos: vec2<i32>) {
    var data: LumaInstabilityFactorData;
    data.fLumaInstabilityFactor = 0.0;
    data.fLumaHistory = vec4<f32>(0.0, 0.0, 0.0, 0.0);

    let fDilatedMotionVector = LoadDilatedMotionVector(iPxPos);
    let fUv = (vec2<f32>(iPxPos) + 0.5) / vec2<f32>(RenderSize());
    let fUvCurrFrameJittered = fUv + Jitter() / vec2<f32>(RenderSize());

    // HasPreviousFrame: see common.wgsl.
    var bReprojectedInside = false;
    var fReprojectedUv = vec2<f32>(0.0);
    if (HasPreviousFrame()) {
        let fUvPrevFrameJittered = fUv + PreviousFrameJitter() / vec2<f32>(PreviousFrameRenderSize());
        fReprojectedUv = fUvPrevFrameJittered + fDilatedMotionVector;
        bReprojectedInside = IsUvInside(fReprojectedUv);
    }

    if (bReprojectedInside) {
        let fUvReactive_HW = ClampUv(fUvCurrFrameJittered, RenderSize(), MaxRenderSize());

        let fDilatedReactiveMasks = SampleDilatedReactiveMasks(fUvReactive_HW);
        let fReactiveMask = ffxSaturate(fDilatedReactiveMasks[REACTIVE]);
        let fDisocclusion = ffxSaturate(fDilatedReactiveMasks[DISOCCLUSION]);
        let fShadingChange = ffxSaturate(fDilatedReactiveMasks[SHADING_CHANGE]);
        let fAccumulation = ffxSaturate(fDilatedReactiveMasks[ACCUMULAION]);

        let bAccumulationFactor = fAccumulation > 0.9;

        let bComputeInstability = bAccumulationFactor;

        if (bComputeInstability) {

            let fUv_HW = ClampUv(fUvCurrFrameJittered, RenderSize(), MaxRenderSize());
            let fCurrentFrameLuma = SampleCurrentLuma(fUv_HW) * Exposure();

            let fReprojectedUv_HW = ClampUv(fReprojectedUv, PreviousFrameRenderSize(), MaxRenderSize());
            data.fLumaHistory = SampleLumaHistory(fReprojectedUv_HW) * DeltaPreExposure() * Exposure();

            let fFarthestDepthUv_HW = ClampUv(fUvCurrFrameJittered, RenderSize() / 2, GetFarthestDepthMip1ResourceDimensions());
            let fFarthestDepthInMeters = SampleFarthestDepthMip1(fFarthestDepthUv_HW);

            data = ComputeLumaInstabilityFactor(data, fCurrentFrameLuma, fFarthestDepthInMeters);

            let fVelocityWeight = 1.0 - ffxSaturate(Get4KVelocity(fDilatedMotionVector) / 20.0);
            data.fLumaInstabilityFactor *= fVelocityWeight * (1.0 - fDisocclusion) * (1.0 - fReactiveMask) * (1.0 - fShadingChange);
        }
    }

    StoreLumaHistory(iPxPos, data.fLumaHistory);
    StoreLumaInstability(iPxPos, data.fLumaInstabilityFactor);
}

@compute @workgroup_size(8, 8, 1)
fn cs_luma_instability(@builtin(global_invocation_id) id: vec3<u32>) {
    LumaInstability(vec2<i32>(id.xy));
}
