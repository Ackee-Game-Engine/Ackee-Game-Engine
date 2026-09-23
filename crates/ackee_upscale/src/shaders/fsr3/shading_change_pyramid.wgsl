// FSR 3.1 upscaler, WGSL port for Ackee: the shading change pyramid pass (SPD over the signed
// luma difference between this frame and the reprojected last one).
// Ported from ffx_fsr3upscaler_shading_change_pyramid.h and
// ffx_fsr3upscaler_shading_change_pyramid_pass.hlsl from the AMD FidelityFX SDK v1.1.4. See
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
// #include spd.wgsl

@group(0) @binding(1) var r_current_luma: texture_2d<f32>;
@group(0) @binding(2) var r_previous_luma: texture_2d<f32>;
@group(0) @binding(3) var r_dilated_motion_vectors: texture_2d<f32>;
// Mips 0 to 2 of the SDK's SPD_MIPS: the only ones the shading change pass reads. The SDK also
// writes mips 3 to 5 and runs the last workgroup, whose results nothing reads, so this pass
// stops the pyramid at mip 2 (SHADING_CHANGE_PYRAMID_MIPS).
@group(0) @binding(4) var rw_spd_mip0: texture_storage_2d<rgba16float, write>;
@group(0) @binding(5) var rw_spd_mip1: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var rw_spd_mip2: texture_storage_2d<rgba16float, write>;

const SHADING_CHANGE_PYRAMID_MIPS: u32 = 3u;

fn LoadCurrentLuma(iPxPos: vec2<i32>) -> f32 {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_current_luma)))) {
        return textureLoad(r_current_luma, iPxPos, 0).x;
    }
    return 0.0;
}

fn LoadPreviousLuma(iPxPos: vec2<i32>) -> f32 {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_previous_luma)))) {
        return textureLoad(r_previous_luma, iPxPos, 0).x;
    }
    return 0.0;
}

fn LoadDilatedMotionVector(iPxInput: vec2<i32>) -> vec2<f32> {
    if (InBounds(iPxInput, TextureSize(textureDimensions(r_dilated_motion_vectors)))) {
        return textureLoad(r_dilated_motion_vectors, iPxInput, 0).xy;
    }
    return vec2<f32>(0.0);
}

fn StorePyramid(iPxPos: vec2<i32>, outValue: vec2<f32>, index: u32) {
    let value = vec4<f32>(outValue, 0.0, 0.0);
    if (index == 0u) {
        if (InBounds(iPxPos, TextureSize(textureDimensions(rw_spd_mip0)))) {
            textureStore(rw_spd_mip0, iPxPos, value);
        }
    } else if (index == 1u) {
        if (InBounds(iPxPos, TextureSize(textureDimensions(rw_spd_mip1)))) {
            textureStore(rw_spd_mip1, iPxPos, value);
        }
    } else if (index == 2u) {
        if (InBounds(iPxPos, TextureSize(textureDimensions(rw_spd_mip2)))) {
            textureStore(rw_spd_mip2, iPxPos, value);
        }
    }
}

const DIFFERENCE: i32 = 0;
const SIGN_SUM: i32 = 1;
const MIP0_INDICATOR: i32 = 2;

struct SampleSet {
    fSamples: array<f32, 5>,
}

fn CompareSwap(fSet: ptr<function, SampleSet>, i: i32, j: i32) {
    let fTmp = min((*fSet).fSamples[i], (*fSet).fSamples[j]);
    (*fSet).fSamples[j] = max((*fSet).fSamples[i], (*fSet).fSamples[j]);
    (*fSet).fSamples[i] = fTmp;
}

fn SortSet(fSet: ptr<function, SampleSet>) {
    CompareSwap(fSet, 0, 3);
    CompareSwap(fSet, 1, 4);
    CompareSwap(fSet, 0, 2);
    CompareSwap(fSet, 1, 3);
    CompareSwap(fSet, 0, 1);
    CompareSwap(fSet, 2, 4);
    CompareSwap(fSet, 1, 2);
    CompareSwap(fSet, 3, 4);
    CompareSwap(fSet, 2, 3);
}

fn ComputeMinimumDifference(iPxPos: vec2<i32>, fSet0In: SampleSet, fSet1In: SampleSet) -> f32 {
    var fMinDiff = FSR3UPSCALER_FP16_MAX - 1.0;
    var a = 0;
    var b = 0;

    var fSet0 = fSet0In;
    var fSet1 = fSet1In;
    SortSet(&fSet0);
    SortSet(&fSet1);

    let fMax = min(fSet0.fSamples[SHADING_CHANGE_SET_SIZE - 1], fSet1.fSamples[SHADING_CHANGE_SET_SIZE - 1]);

    if (fMax > FSR3UPSCALER_FP32_MIN) {

        for (var i = 0; i < SHADING_CHANGE_SET_SIZE && (fMinDiff < FSR3UPSCALER_FP16_MAX); i++) {

            var fDiff = fSet0.fSamples[a] - fSet1.fSamples[b];

            if (abs(fDiff) > FSR3UPSCALER_FP16_MIN) {

                fDiff = sign(fDiff) * (1.0 - MinDividedByMax(fSet0.fSamples[a], fSet1.fSamples[b]));

                fMinDiff = select(fMinDiff, fDiff, abs(fDiff) < abs(fMinDiff));

                a += select(0, 1, fSet0.fSamples[a] < fSet1.fSamples[b]);
                // a has at most reached 5 here on the last iteration, and b is not read
                // again after it; the SDK's out-of-range read there is clamped.
                b += select(0, 1, fSet0.fSamples[min(a, SHADING_CHANGE_SET_SIZE - 1)] >= fSet1.fSamples[b]);
            } else {
                fMinDiff = FSR3UPSCALER_FP16_MAX;
            }
        }
    }

    return fMinDiff * f32(fMinDiff < (FSR3UPSCALER_FP16_MAX - 1.0));
}

fn GetCurrentLumaBilinearSamples(fUv: vec2<f32>) -> SampleSet {
    let fUvJittered = fUv + Jitter() / vec2<f32>(RenderSize());
    let iBasePos = vec2<i32>(floor(fUvJittered * vec2<f32>(RenderSize())));

    var iSampleOffsets = array<vec2<i32>, 5>(vec2<i32>(0, 0), vec2<i32>(-1, 0), vec2<i32>(1, 0), vec2<i32>(0, -1), vec2<i32>(0, 1));

    var fSet: SampleSet;

    for (var iSampleIndex = 0; iSampleIndex < SHADING_CHANGE_SET_SIZE; iSampleIndex++) {
        let iSamplePos = ClampLoad(iBasePos, iSampleOffsets[iSampleIndex], RenderSize());
        fSet.fSamples[iSampleIndex] = LoadCurrentLuma(iSamplePos) * Exposure();
        fSet.fSamples[iSampleIndex] = PowNonNegative(fSet.fSamples[iSampleIndex], fShadingChangeSamplePow);
        fSet.fSamples[iSampleIndex] = max(fSet.fSamples[iSampleIndex], FSR3UPSCALER_EPSILON);
    }

    return fSet;
}

struct PreviousLumaBilinearSamplesData {
    fSet: SampleSet,
    bIsExistingSample: bool,
}

fn GetPreviousLumaBilinearSamples(fUv: vec2<f32>, fMotionVector: vec2<f32>) -> PreviousLumaBilinearSamplesData {
    var data: PreviousLumaBilinearSamplesData;

    var iSampleOffsets = array<vec2<i32>, 5>(vec2<i32>(0, 0), vec2<i32>(-1, 0), vec2<i32>(1, 0), vec2<i32>(0, -1), vec2<i32>(0, 1));

    // HasPreviousFrame: see common.wgsl.
    data.bIsExistingSample = false;
    if (HasPreviousFrame()) {
        let fUvJittered = fUv + PreviousFrameJitter() / vec2<f32>(PreviousFrameRenderSize());
        let fReprojectedUv = fUvJittered + fMotionVector;

        data.bIsExistingSample = IsUvInside(fReprojectedUv);

        if (data.bIsExistingSample) {

            let iBasePos = vec2<i32>(floor(fReprojectedUv * vec2<f32>(PreviousFrameRenderSize())));

            for (var iSampleIndex = 0; iSampleIndex < SHADING_CHANGE_SET_SIZE; iSampleIndex++) {

                let iSamplePos = ClampLoad(iBasePos, iSampleOffsets[iSampleIndex], PreviousFrameRenderSize());
                data.fSet.fSamples[iSampleIndex] = LoadPreviousLuma(iSamplePos) * DeltaPreExposure() * Exposure();
                data.fSet.fSamples[iSampleIndex] = PowNonNegative(data.fSet.fSamples[iSampleIndex], fShadingChangeSamplePow);
                data.fSet.fSamples[iSampleIndex] = max(data.fSet.fSamples[iSampleIndex], FSR3UPSCALER_EPSILON);
            }
        }
    }

    return data;
}

fn ComputeDiff(iPxPos: vec2<i32>, fUv: vec2<f32>, fMotionVector: vec2<f32>) -> f32 {
    var fMinDiff = 0.0;

    let fCurrentSamples = GetCurrentLumaBilinearSamples(fUv);
    let previousData = GetPreviousLumaBilinearSamples(fUv, fMotionVector);

    if (previousData.bIsExistingSample) {
        fMinDiff = ComputeMinimumDifference(iPxPos, fCurrentSamples, previousData.fSet);
    }

    return fMinDiff;
}

fn SpdLoadSourceImage(iPxPos: vec2<i32>, slice: u32) -> vec4<f32> {
    let iPxSamplePos = ClampLoad(iPxPos, vec2<i32>(0, 0), RenderSize());
    let fDilatedMotionVector = LoadDilatedMotionVector(iPxSamplePos);
    let fUv = (vec2<f32>(iPxSamplePos) + 0.5) / vec2<f32>(RenderSize());

    let fScaledAndSignedLumaDiff = ComputeDiff(iPxSamplePos, fUv, fDilatedMotionVector);

    var fOutput = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    fOutput[DIFFERENCE] = fScaledAndSignedLumaDiff;
    fOutput[SIGN_SUM] = select(0.0, sign(fScaledAndSignedLumaDiff), fScaledAndSignedLumaDiff != 0.0);
    fOutput[MIP0_INDICATOR] = 1.0;

    return fOutput;
}

fn SpdLoad(tex: vec2<i32>, slice: u32) -> vec4<f32> {
    // Only the last workgroup reads mip 5, and this pass stops before it.
    return vec4<f32>(0.0);
}

fn SpdReduce4(v0: vec4<f32>, v1: vec4<f32>, v2: vec4<f32>, v3: vec4<f32>) -> vec4<f32> {
    return (v0 + v1 + v2 + v3) * 0.25;
}

fn SpdStore(pix: vec2<i32>, outValue: vec4<f32>, index: u32, slice: u32) {
    if (i32(index) >= iShadingChangeMipStart) {
        StorePyramid(pix, outValue.xy, index);
    }
}

@compute @workgroup_size(256, 1, 1)
fn cs_shading_change_pyramid(@builtin(workgroup_id) workGroupId: vec3<u32>, @builtin(local_invocation_index) localThreadIndex: u32) {
    SpdDownsampleTiles(workGroupId.xy + WorkGroupOffset(), localThreadIndex, min(MipCount(), SHADING_CHANGE_PYRAMID_MIPS), workGroupId.z);
}
