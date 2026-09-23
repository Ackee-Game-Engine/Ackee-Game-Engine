// FSR 3.1 upscaler, WGSL port for Ackee: the prepare-reactivity pass (disocclusion, shading
// change, motion divergence and the reactive masks dilated into one texture; the accumulation
// count; new locks on thin features).
// Ported from ffx_fsr3upscaler_prepare_reactivity.h and
// ffx_fsr3upscaler_prepare_reactivity_pass.hlsl from the AMD FidelityFX SDK v1.1.4. See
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

@group(0) @binding(1) var<storage, read> r_reconstructed_previous_nearest_depth: array<u32>;
@group(0) @binding(2) var r_dilated_motion_vectors: texture_2d<f32>;
@group(0) @binding(3) var r_dilated_depth: texture_2d<f32>;
@group(0) @binding(4) var r_reactive_mask: texture_2d<f32>;
@group(0) @binding(5) var r_transparency_and_composition_mask: texture_2d<f32>;
@group(0) @binding(6) var r_accumulation: texture_2d<f32>;
@group(0) @binding(7) var r_shading_change: texture_2d<f32>;
@group(0) @binding(8) var r_current_luma: texture_2d<f32>;
@group(0) @binding(9) var s_LinearClamp: sampler;
@group(0) @binding(10) var rw_dilated_reactive_masks: texture_storage_2d<rgba8unorm, write>;
// FSR3UPSCALER_NewLocks, an R8_UNORM texture at the upscale size in the SDK.
@group(0) @binding(11) var<storage, read_write> rw_new_locks: array<f32>;
@group(0) @binding(12) var rw_accumulation: texture_storage_2d<rgba8unorm, write>;

fn LoadReconstructedPrevDepth(iPxPos: vec2<i32>) -> f32 {
    return bitcast<f32>(RECONSTRUCTED_DEPTH_FAR_BITS - r_reconstructed_previous_nearest_depth[ReconstructedDepthIndex(iPxPos)]);
}

fn LoadDilatedMotionVector(iPxInput: vec2<i32>) -> vec2<f32> {
    if (InBounds(iPxInput, TextureSize(textureDimensions(r_dilated_motion_vectors)))) {
        return textureLoad(r_dilated_motion_vectors, iPxInput, 0).xy;
    }
    return vec2<f32>(0.0);
}

fn LoadDilatedDepth(iPxInput: vec2<i32>) -> f32 {
    if (InBounds(iPxInput, TextureSize(textureDimensions(r_dilated_depth)))) {
        return textureLoad(r_dilated_depth, iPxInput, 0).x;
    }
    return 0.0;
}

fn LoadReactiveMask(iPxPos: vec2<i32>) -> f32 {
    var fReactive = 0.0;
    if (InBounds(iPxPos, InputSize(textureDimensions(r_reactive_mask)))) {
        fReactive = textureLoad(r_reactive_mask, iPxPos, 0).x;
    }
    return fReactive * cb.fReactivenessScale;
}

fn GetTransparencyAndCompositionMaskResourceDimensions() -> vec2<i32> {
    return vec2<i32>(textureDimensions(r_transparency_and_composition_mask));
}

fn SampleTransparencyAndCompositionMask(fUV: vec2<f32>) -> f32 {
    return textureSampleLevel(r_transparency_and_composition_mask, s_LinearClamp, fUV, 0.0).x;
}

fn SampleAccumulation(fUV: vec2<f32>) -> f32 {
    return textureSampleLevel(r_accumulation, s_LinearClamp, fUV, 0.0).x;
}

fn SampleShadingChange(fUV: vec2<f32>) -> f32 {
    return textureSampleLevel(r_shading_change, s_LinearClamp, fUV, 0.0).x * cb.fShadingChangeScale;
}

fn LoadCurrentLuma(iPxPos: vec2<i32>) -> f32 {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_current_luma)))) {
        return textureLoad(r_current_luma, iPxPos, 0).x;
    }
    return 0.0;
}

fn StoreDilatedReactiveMasks(iPxPos: vec2<i32>, fDilatedReactiveMasks: vec4<f32>) {
    if (InBounds(iPxPos, TextureSize(textureDimensions(rw_dilated_reactive_masks)))) {
        textureStore(rw_dilated_reactive_masks, iPxPos, fDilatedReactiveMasks);
    }
}

fn StoreNewLocks(iPxPos: vec2<i32>, newLock: f32) {
    if (InBounds(iPxPos, MaxUpscaleSize())) {
        rw_new_locks[iPxPos.y * MaxUpscaleSize().x + iPxPos.x] = QuantizeUnorm8(newLock);
    }
}

fn StoreAccumulation(iPxPos: vec2<i32>, fAccumulation: f32) {
    if (InBounds(iPxPos, TextureSize(textureDimensions(rw_accumulation)))) {
        textureStore(rw_accumulation, iPxPos, vec4<f32>(fAccumulation, 0.0, 0.0, 0.0));
    }
}

fn ComputeDisocclusions(fUv: vec2<f32>, fMotionVectorIn: vec2<f32>, fCurrentDepthViewSpace: f32) -> f32 {
    let fNearestDepthInMeters = min(fCurrentDepthViewSpace * ViewSpaceToMetersFactor(), FSR3UPSCALER_FP16_MAX);
    let fReconstructedDeptMvThreshold = ReconstructedDepthMvPxThreshold(fNearestDepthInMeters);

    var fMotionVector = fMotionVectorIn;
    fMotionVector *= f32(Get4KVelocity(fMotionVector) > fReconstructedDeptMvThreshold);

    let fReprojectedUv = fUv + fMotionVector;
    let bilinearInfo = GetBilinearSamplingData(fReprojectedUv, RenderSize());

    var fDisocclusion = 0.0;
    var fWeightSum = 0.0;
    var bPotentialDisocclusion = true;

    for (var iSampleIndex = 0; iSampleIndex < 4 && bPotentialDisocclusion; iSampleIndex++) {

        let iOffset = bilinearInfo.iOffsets[iSampleIndex];
        let iSamplePos = ClampLoad(bilinearInfo.iBasePos, iOffset, RenderSize());

        if (IsOnScreen(iSamplePos, RenderSize())) {
            let fWeight = bilinearInfo.fWeights[iSampleIndex];
            if (fWeight > fReconstructedDepthBilinearWeightThreshold) {

                let fPrevNearestDepthViewSpace = GetViewSpaceDepth(LoadReconstructedPrevDepth(iSamplePos));
                let fDepthDifference = fCurrentDepthViewSpace - fPrevNearestDepthViewSpace;

                bPotentialDisocclusion = bPotentialDisocclusion && (fDepthDifference > FSR3UPSCALER_FP32_MIN);

                if (bPotentialDisocclusion) {
                    let fHalfViewportWidth = length(vec2<f32>(RenderSize()) * 0.5);
                    let fDepthThreshold = max(fCurrentDepthViewSpace, fPrevNearestDepthViewSpace);

                    let Ksep = 1.37e-05;
                    let fRequiredDepthSeparation = Ksep * fHalfViewportWidth * fDepthThreshold;

                    fDisocclusion += ffxSaturate(fRequiredDepthSeparation / fDepthDifference) * fWeight;
                    fWeightSum += fWeight;
                }
            }
        }
    }

    fDisocclusion = select(0.0, ffxSaturate(1.0 - fDisocclusion / fWeightSum), bPotentialDisocclusion && fWeightSum > 0.0);

    return fDisocclusion;
}

fn ComputeMotionDivergence(fUv: vec2<f32>, fMotionVector: vec2<f32>, fCurrentDepthSample: f32) -> f32 {
    let iPxReprojectedPos = vec2<i32>((fUv + fMotionVector) * vec2<f32>(RenderSize()));
    let fReprojectedDepth = LoadDilatedDepth(iPxReprojectedPos);
    let fReprojectedMotionVector = LoadDilatedMotionVector(iPxReprojectedPos);

    let fReprojectedVelocity = Get4KVelocity(fReprojectedMotionVector);
    let f4KVelocity = Get4KVelocity(fMotionVector);

    let fMaxLen = max(length(fMotionVector), length(fReprojectedMotionVector));

    let fNucleusDepthInMeters = GetViewSpaceDepthInMeters(fReprojectedDepth);
    let fCurrentDepthInMeters = GetViewSpaceDepthInMeters(fCurrentDepthSample);

    let fDistanceFactor = MinDividedByMax(fNucleusDepthInMeters, fCurrentDepthInMeters);
    let fVelocityFactor = ffxSaturate(f4KVelocity / 10.0);
    // With no motion the SDK's ratio is 0/0 or x/0, which D3D saturates to 0 or 1; either
    // way the velocity factor, 0, makes the confidence 0. WGSL does not define saturate(NaN).
    var fVelocityRatio = 1.0;
    if (f4KVelocity > 0.0) {
        fVelocityRatio = ffxSaturate(fReprojectedVelocity / f4KVelocity);
    }
    let fMotionVectorFieldConfidence = (1.0 - fVelocityRatio) * fDistanceFactor * fVelocityFactor;

    return fMotionVectorFieldConfidence;
}

fn DilateReactiveMasks(iPxPos: vec2<i32>, fUv: vec2<f32>) -> f32 {
    var fDilatedReactiveMasks = 0.0;

    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let sampleCoord = ClampLoad(iPxPos, vec2<i32>(x, y), RenderSize());
            fDilatedReactiveMasks = max(fDilatedReactiveMasks, LoadReactiveMask(sampleCoord));
        }
    }

    return fDilatedReactiveMasks;
}

fn DilateTransparencyAndCompositionMasks(iPxPos: vec2<i32>, fUv: vec2<f32>) -> f32 {
    let fUvTransparencyAndCompositionMask = ClampUv(fUv, RenderSize(), GetTransparencyAndCompositionMaskResourceDimensions());
    return SampleTransparencyAndCompositionMask(fUvTransparencyAndCompositionMask);
}

// ComputeThinFeatureConfidence's loop over the neighbours, one neighbour at a time (the SDK's
// arrays of samples, offsets and masks written out; a driver puts indexed local arrays in
// scratch memory).
struct ThinFeaturePattern {
    uPatternMask: u32,
    fDissimilarLumaMin: f32,
    fDissimilarLumaMax: f32,
}

fn ThinFeatureNeighbour(pattern: ptr<function, ThinFeaturePattern>, fSample: f32, fNucleus: f32, fLumaRange: f32, iBitIndex: u32) {
    let fThreshold = 0.9;
    // With a flat neighbourhood the SDK divides 0 by 0, and a NaN difference is never below
    // the threshold: every neighbour counts as dissimilar.
    var bSimilar = false;
    if (fLumaRange != 0.0) {
        let fDifference = abs(fSample - fNucleus) / fLumaRange;
        bSimilar = fDifference < fThreshold;
    }

    if (bSimilar) {
        (*pattern).uPatternMask |= 1u << iBitIndex;
    } else {
        (*pattern).fDissimilarLumaMin = min((*pattern).fDissimilarLumaMin, fSample);
        (*pattern).fDissimilarLumaMax = max((*pattern).fDissimilarLumaMax, fSample);
    }
}

fn ThinFeatureRejected(uPatternMask: u32, uRejectionMask: u32) -> bool {
    return (uPatternMask & uRejectionMask) == uRejectionMask;
}

fn ComputeThinFeatureConfidence(iPxPos: vec2<i32>) -> f32 {
    /*
     1 2 3
     4 0 5
     6 7 8
    */

    let fExposure = Exposure();
    let s0 = LoadCurrentLuma(ClampLoad(iPxPos, vec2<i32>(0, 0), RenderSize())) * fExposure;
    let s1 = LoadCurrentLuma(ClampLoad(iPxPos, vec2<i32>(-1, -1), RenderSize())) * fExposure;
    let s2 = LoadCurrentLuma(ClampLoad(iPxPos, vec2<i32>(0, -1), RenderSize())) * fExposure;
    let s3 = LoadCurrentLuma(ClampLoad(iPxPos, vec2<i32>(1, -1), RenderSize())) * fExposure;
    let s4 = LoadCurrentLuma(ClampLoad(iPxPos, vec2<i32>(-1, 0), RenderSize())) * fExposure;
    let s5 = LoadCurrentLuma(ClampLoad(iPxPos, vec2<i32>(1, 0), RenderSize())) * fExposure;
    let s6 = LoadCurrentLuma(ClampLoad(iPxPos, vec2<i32>(-1, 1), RenderSize())) * fExposure;
    let s7 = LoadCurrentLuma(ClampLoad(iPxPos, vec2<i32>(0, 1), RenderSize())) * fExposure;
    let s8 = LoadCurrentLuma(ClampLoad(iPxPos, vec2<i32>(1, 1), RenderSize())) * fExposure;

    var fLumaMin = FSR3UPSCALER_FP32_MAX;
    var fLumaMax = FSR3UPSCALER_FP32_MIN;
    fLumaMin = min(min(min(min(min(min(min(min(min(fLumaMin, s0), s1), s2), s3), s4), s5), s6), s7), s8);
    fLumaMax = max(max(max(max(max(max(max(max(max(fLumaMax, s0), s1), s2), s3), s4), s5), s6), s7), s8);

    var pattern: ThinFeaturePattern;
    pattern.uPatternMask = 1u << 0u; // Flag nucleus as similar
    pattern.fDissimilarLumaMin = FSR3UPSCALER_FP32_MAX;
    pattern.fDissimilarLumaMax = 0.0;

    let fLumaRange = fLumaMax - fLumaMin;
    ThinFeatureNeighbour(&pattern, s1, s0, fLumaRange, 1u);
    ThinFeatureNeighbour(&pattern, s2, s0, fLumaRange, 2u);
    ThinFeatureNeighbour(&pattern, s3, s0, fLumaRange, 3u);
    ThinFeatureNeighbour(&pattern, s4, s0, fLumaRange, 4u);
    ThinFeatureNeighbour(&pattern, s5, s0, fLumaRange, 5u);
    ThinFeatureNeighbour(&pattern, s6, s0, fLumaRange, 6u);
    ThinFeatureNeighbour(&pattern, s7, s0, fLumaRange, 7u);
    ThinFeatureNeighbour(&pattern, s8, s0, fLumaRange, 8u);

    let bIsRidge = s0 > pattern.fDissimilarLumaMax || s0 < pattern.fDissimilarLumaMin;

    if (!bIsRidge) {
        return 0.0;
    }

    let uPatternMask = pattern.uPatternMask;
    if (ThinFeatureRejected(uPatternMask, (1u << 1u) | (1u << 2u) | (1u << 4u) | (1u << 0u)) // Upper left
        || ThinFeatureRejected(uPatternMask, (1u << 2u) | (1u << 3u) | (1u << 5u) | (1u << 0u)) // Upper right
        || ThinFeatureRejected(uPatternMask, (1u << 4u) | (1u << 6u) | (1u << 7u) | (1u << 0u)) // Lower left
        || ThinFeatureRejected(uPatternMask, (1u << 5u) | (1u << 7u) | (1u << 8u) | (1u << 0u))) { // Lower right
        return 0.0;
    }

    return 1.0 - fLumaMin / fLumaMax;
}

fn UpdateAccumulation(iPxPos: vec2<i32>, fUv: vec2<f32>, fMotionVector: vec2<f32>, fDisocclusion: f32, fShadingChange: f32) -> f32 {
    let fReprojectedUv = fUv + fMotionVector;
    var fAccumulation = 0.0;

    if (IsUvInside(fReprojectedUv)) {
        let fReprojectedUv_HW = ClampUv(fReprojectedUv, PreviousFrameRenderSize(), MaxRenderSize());
        fAccumulation = ffxSaturate(SampleAccumulation(fReprojectedUv_HW));
    }
    let fAccumulationAddedPerFrame = AccumulationAddedPerFrame(); // default is 0.333

    // Assume at frame N+0 fShadingChange is 1.0, and all subsequent frames fShadingChange is 0.0 and fDisocclusion is 0.0. Then,
    // frame N+0 fAccumulation will be 0.000
    // frame N+2 fAccumulation will be 0.000 + 0.333 * 1 == 0.333
    // frame N+3 fAccumulation will be 0.000 + 0.333 * 2 == 0.666
    // frame N+4 fAccumulation will be 0.000 + 0.333 * 3 == 0.999
    fAccumulation = mix(fAccumulation, 0.0, fShadingChange);

    let fMinDisocclusionAccumulation = MinDisocclusionAccumulation(); // default is -0.333
    // Assume at frame N+0 fDisocclusion is 1.0, and all subsequent frames fShadingChange is 0.0 and fDisocclusion is 0.0. Then,
    // frame N+0 fAccumulation will be -0.333f (but normalized to store in unorm)
    // frame N+1 fAccumulation will be -0.333f + 0.333 * 1 == 0.000
    // frame N+2 fAccumulation will be -0.333f + 0.333 * 2 == 0.333
    // frame N+3 fAccumulation will be -0.333f + 0.333 * 3 == 0.666
    // frame N+4 fAccumulation will be -0.333f + 0.333 * 4 == 0.999
    fAccumulation = mix(fAccumulation, min(fMinDisocclusionAccumulation, fAccumulation), fDisocclusion);

    fAccumulation *= f32(round(fAccumulation * 100.0) > 1.0);

    // Update for next frame, normalize to store in unorm
    let fAccumulatedFramesToStore = ffxSaturate(fAccumulation + fAccumulationAddedPerFrame);
    StoreAccumulation(iPxPos, fAccumulatedFramesToStore);

    return fAccumulation;
}

fn ComputeShadingChange(fUv: vec2<f32>) -> f32 {
    // NOTE: Here we re-apply jitter, will be reverted again when sampled in accumulation pass
    let fShadingChangeUv = ClampUv(fUv - Jitter() / vec2<f32>(RenderSize()), ShadingChangeRenderSize(), ShadingChangeMaxRenderSize());
    let fShadingChange = ffxSaturate(SampleShadingChange(fShadingChangeUv));

    return fShadingChange;
}

fn PrepareReactivity(iPxPos: vec2<i32>) {
    let fUv = (vec2<f32>(iPxPos) + 0.5) / vec2<f32>(RenderSize());
    let fMotionVector = LoadDilatedMotionVector(iPxPos);

    // Discard small mvs
    let f4KVelocity = Get4KVelocity(fMotionVector);

    let fDilatedUv = fUv + fMotionVector;
    let fDilatedDepth = LoadDilatedDepth(iPxPos);
    let fDepthInMeters = GetViewSpaceDepthInMeters(fDilatedDepth);

    let fDisocclusion = ComputeDisocclusions(fUv, fMotionVector, GetViewSpaceDepth(fDilatedDepth));
    let fShadingChange = max(DilateReactiveMasks(iPxPos, fUv), ComputeShadingChange(fUv));

    let fMotionDivergence = ComputeMotionDivergence(fUv, fMotionVector, fDilatedDepth);
    let fDilatedTransparencyAndComposition = DilateTransparencyAndCompositionMasks(iPxPos, fUv);
    let fFinalReactiveness = max(fMotionDivergence, fDilatedTransparencyAndComposition);

    let fAccumulation = UpdateAccumulation(iPxPos, fUv, fMotionVector, fDisocclusion, fShadingChange);

    var fOutput: vec4<f32>;
    fOutput[REACTIVE] = fFinalReactiveness;
    fOutput[DISOCCLUSION] = fDisocclusion;
    fOutput[SHADING_CHANGE] = fShadingChange;
    fOutput[ACCUMULAION] = fAccumulation;

    StoreDilatedReactiveMasks(iPxPos, fOutput);

    let fLockStrength = ComputeThinFeatureConfidence(iPxPos);
    if (fLockStrength > (1.0 / 100.0)) {
        StoreNewLocks(ComputeHrPosFromLrPos(iPxPos), fLockStrength);
    }
}

@compute @workgroup_size(8, 8, 1)
fn cs_prepare_reactivity(@builtin(global_invocation_id) id: vec3<u32>) {
    PrepareReactivity(vec2<i32>(id.xy));
}
