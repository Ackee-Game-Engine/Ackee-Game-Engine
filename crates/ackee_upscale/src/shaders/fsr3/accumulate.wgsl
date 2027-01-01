// FSR 3.1 upscaler, WGSL port for Ackee: the accumulate pass (reproject the history, upsample
// the frame with a Lanczos kernel, rectify the history and blend).
// Ported from ffx_fsr3upscaler_accumulate.h, ffx_fsr3upscaler_upsample.h,
// ffx_fsr3upscaler_reproject.h, ffx_fsr3upscaler_sample.h and
// ffx_fsr3upscaler_accumulate_pass.hlsl from the AMD FidelityFX SDK v1.1.4: the 32-bit paths
// with the reference Lanczos for the history and the approximate one for the upsample, as the
// SDK compiles them for GPUs that do not get its LUT. See crates/ackee_upscale/LICENSES.md.
// The original notice:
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
@group(0) @binding(3) var r_internal_upscaled_color: texture_2d<f32>;
@group(0) @binding(4) var r_farthest_depth_mip1: texture_2d<f32>;
@group(0) @binding(5) var r_luma_instability: texture_2d<f32>;
@group(0) @binding(6) var r_input_color_jittered: texture_2d<f32>;
@group(0) @binding(7) var s_LinearClamp: sampler;
@group(0) @binding(8) var rw_internal_upscaled_color: texture_storage_2d<rgba16float, write>;
@group(0) @binding(9) var rw_upscaled_output: texture_storage_2d<rgba16float, write>;
// FSR3UPSCALER_NewLocks, an R8_UNORM texture at the upscale size in the SDK.
@group(0) @binding(10) var<storage, read_write> rw_new_locks: array<f32>;

// ---------------------------------------------------------------------------------------------
// Resource callbacks.
// ---------------------------------------------------------------------------------------------

fn SampleDilatedReactiveMasks(fUV: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(r_dilated_reactive_masks, s_LinearClamp, fUV, 0.0);
}

fn LoadDilatedMotionVector(iPxInput: vec2<i32>) -> vec2<f32> {
    if (InBounds(iPxInput, TextureSize(textureDimensions(r_dilated_motion_vectors)))) {
        return textureLoad(r_dilated_motion_vectors, iPxInput, 0).xy;
    }
    return vec2<f32>(0.0);
}

fn LoadHistory(iPxHistory: vec2<i32>) -> vec4<f32> {
    if (InBounds(iPxHistory, TextureSize(textureDimensions(r_internal_upscaled_color)))) {
        return textureLoad(r_internal_upscaled_color, iPxHistory, 0);
    }
    return vec4<f32>(0.0);
}

fn GetFarthestDepthMip1ResourceDimensions() -> vec2<i32> {
    return vec2<i32>(textureDimensions(r_farthest_depth_mip1));
}

fn SampleFarthestDepthMip1(fUV: vec2<f32>) -> f32 {
    return textureSampleLevel(r_farthest_depth_mip1, s_LinearClamp, fUV, 0.0).x;
}

fn SampleLumaInstability(fUV: vec2<f32>) -> f32 {
    return textureSampleLevel(r_luma_instability, s_LinearClamp, fUV, 0.0).x;
}

fn LoadInputColor(iPxPos: vec2<i32>) -> vec3<f32> {
    if (InBounds(iPxPos, InputSize(textureDimensions(r_input_color_jittered)))) {
        return textureLoad(r_input_color_jittered, iPxPos, 0).rgb;
    }
    return vec3<f32>(0.0);
}

fn StoreInternalColorAndWeight(iPxPos: vec2<i32>, fColorAndWeight: vec4<f32>) {
    if (InBounds(iPxPos, MaxUpscaleResourceSize())) {
        textureStore(rw_internal_upscaled_color, iPxPos, fColorAndWeight);
    }
}

fn StoreUpscaledOutput(iPxPos: vec2<i32>, fColor: vec3<f32>) {
    // The output texture may be larger than the output size; nothing outside it is written.
    if (InBounds(iPxPos, UpscaledOutputSize())) {
        textureStore(rw_upscaled_output, iPxPos, vec4<f32>(fColor, 1.0));
    }
}

fn LoadRwNewLocks(iPxPos: vec2<i32>) -> f32 {
    if (InBounds(iPxPos, MaxUpscaleSize())) {
        return rw_new_locks[iPxPos.y * MaxUpscaleSize().x + iPxPos.x];
    }
    return 0.0;
}

fn StoreNewLocks(iPxPos: vec2<i32>, newLock: f32) {
    if (InBounds(iPxPos, MaxUpscaleSize())) {
        rw_new_locks[iPxPos.y * MaxUpscaleSize().x + iPxPos.x] = QuantizeUnorm8(newLock);
    }
}

// ---------------------------------------------------------------------------------------------
// ffx_fsr3upscaler_sample.h
// ---------------------------------------------------------------------------------------------

fn Lanczos2NoClamp(x: f32) -> f32 {
    let PI = 3.141592653589793; // TODO: share SDK constants
    if (abs(x) < FSR3UPSCALER_EPSILON) {
        return 1.0;
    }
    return (sin(PI * x) / (PI * x)) * (sin(0.5 * PI * x) / (0.5 * PI * x));
}

fn Lanczos2(x: f32) -> f32 {
    return Lanczos2NoClamp(min(abs(x), 2.0));
}

// FSR1 lanczos approximation. Input is x*x and must be <= 4.
fn Lanczos2ApproxSqNoClamp(x2: f32) -> f32 {
    let a = (2.0 / 5.0) * x2 - 1.0;
    let b = (1.0 / 4.0) * x2 - 1.0;
    return ((25.0 / 16.0) * a * a - (25.0 / 16.0 - 1.0)) * (b * b);
}

fn Lanczos2ApproxSq(x2: f32) -> f32 {
    return Lanczos2ApproxSqNoClamp(min(x2, 4.0));
}

// The four weights of Lanczos2(FfxFloat32x4 fColor0, ..., FfxFloat32 t). The SDK computes them
// in each of the five calls; they depend on t alone, so they are computed once per axis here.
fn Lanczos2Weights(t: f32) -> vec4<f32> {
    return vec4<f32>(Lanczos2(-1.0 - t), Lanczos2(-0.0 - t), Lanczos2(1.0 - t), Lanczos2(2.0 - t));
}

// Lanczos2(FfxFloat32x4 fColor0, ..., FfxFloat32 t), with the weights for t.
fn Lanczos2Row(fColor0: vec4<f32>, fColor1: vec4<f32>, fColor2: vec4<f32>, fColor3: vec4<f32>, fWeight: vec4<f32>) -> vec4<f32> {
    return (fWeight.x * fColor0 + fWeight.y * fColor1 + fWeight.z * fColor2 + fWeight.w * fColor3) / (fWeight.x + fWeight.y + fWeight.z + fWeight.w);
}

// Clamp by offset direction. Assuming iPxSample is already in range and iPxOffset is compile time constant.
fn ClampCoord(iPxSample: vec2<i32>, iPxOffset: vec2<i32>, iTextureSize: vec2<i32>) -> vec2<i32> {
    var result = iPxSample + iPxOffset;
    result.x = max(1, min(result.x, iTextureSize.x - 2));
    result.y = max(1, min(result.y, iTextureSize.y - 2));
    return result;
}

// ---------------------------------------------------------------------------------------------
// ffx_fsr3upscaler_reproject.h
// ---------------------------------------------------------------------------------------------

fn WrapHistory(iPxSample: vec2<i32>) -> vec4<f32> {
    return LoadHistory(iPxSample);
}

// DeclareCustomFetchBicubicSamples(FetchHistorySamples, WrapHistory) and the Lanczos2 of
// FetchedBicubicSamples, written out tap by tap: a function-local array of sixteen colours
// indexed in a loop is what a driver puts in scratch memory.
fn FetchHistoryRow(iPxSample: vec2<i32>, y: i32, iTextureSize: vec2<i32>, fWeightX: vec4<f32>) -> vec4<f32> {
    let fColor0 = WrapHistory(ClampCoord(iPxSample, vec2<i32>(-1, y), iTextureSize));
    let fColor1 = WrapHistory(ClampCoord(iPxSample, vec2<i32>(0, y), iTextureSize));
    let fColor2 = WrapHistory(ClampCoord(iPxSample, vec2<i32>(1, y), iTextureSize));
    let fColor3 = WrapHistory(ClampCoord(iPxSample, vec2<i32>(2, y), iTextureSize));
    return Lanczos2Row(fColor0, fColor1, fColor2, fColor3, fWeightX);
}

// The same row with its two middle texels fetched already.
fn FetchHistoryRowAround(iPxSample: vec2<i32>, y: i32, iTextureSize: vec2<i32>, fWeightX: vec4<f32>, fColor1: vec4<f32>, fColor2: vec4<f32>) -> vec4<f32> {
    let fColor0 = WrapHistory(ClampCoord(iPxSample, vec2<i32>(-1, y), iTextureSize));
    let fColor3 = WrapHistory(ClampCoord(iPxSample, vec2<i32>(2, y), iTextureSize));
    return Lanczos2Row(fColor0, fColor1, fColor2, fColor3, fWeightX);
}

// DeclareCustomTextureSample(HistorySample, Lanczos2, FetchHistorySamples)
fn HistorySample(fUvSample: vec2<f32>, iTextureSize: vec2<i32>) -> vec4<f32> {
    var fPxSample = (fUvSample * vec2<f32>(iTextureSize)) - vec2<f32>(0.5, 0.5);
    let fPxFrac = ffxFract(fPxSample);
    /* Clamp base coords */
    fPxSample.x = max(0.0, min(f32(iTextureSize.x - 1), fPxSample.x));
    fPxSample.y = max(0.0, min(f32(iTextureSize.y - 1), fPxSample.y));
    /* */
    let iPxSample = vec2<i32>(floor(fPxSample));

    // The four texels around the sample, which the deringing below reads as well: fetched once.
    let fColor11 = WrapHistory(ClampCoord(iPxSample, vec2<i32>(0, 0), iTextureSize));
    let fColor21 = WrapHistory(ClampCoord(iPxSample, vec2<i32>(1, 0), iTextureSize));
    let fColor12 = WrapHistory(ClampCoord(iPxSample, vec2<i32>(0, 1), iTextureSize));
    let fColor22 = WrapHistory(ClampCoord(iPxSample, vec2<i32>(1, 1), iTextureSize));

    let fWeightX = Lanczos2Weights(fPxFrac.x);
    let fColorX0 = FetchHistoryRow(iPxSample, -1, iTextureSize, fWeightX);
    let fColorX1 = FetchHistoryRowAround(iPxSample, 0, iTextureSize, fWeightX, fColor11, fColor21);
    let fColorX2 = FetchHistoryRowAround(iPxSample, 1, iTextureSize, fWeightX, fColor12, fColor22);
    let fColorX3 = FetchHistoryRow(iPxSample, 2, iTextureSize, fWeightX);
    var fColorXY = Lanczos2Row(fColorX0, fColorX1, fColorX2, fColorX3, Lanczos2Weights(fPxFrac.y));

    // Deringing

    let fDeringingMin = min(min(min(fColor11, fColor21), fColor12), fColor22);
    let fDeringingMax = max(max(max(fColor11, fColor21), fColor12), fColor22);

    fColorXY = clamp(fColorXY, fDeringingMin, fDeringingMax);

    return fColorXY;
}

fn GetMotionVector(iPxHrPos: vec2<i32>, fHrUv: vec2<f32>) -> vec2<f32> {
    // FFX_FSR3UPSCALER_OPTION_LOW_RESOLUTION_MOTION_VECTORS: the pass binds the dilated
    // motion, never the input motion at the upscale size.
    let fDilatedMotionVector = LoadDilatedMotionVector(vec2<i32>(fHrUv * vec2<f32>(RenderSize())));

    return fDilatedMotionVector;
}

fn ComputeReprojectedUVs(params: ptr<function, AccumulationPassCommonParams>) {
    (*params).fReprojectedHrUv = (*params).fHrUv + (*params).fMotionVector;

    (*params).bIsExistingSample = IsUvInside((*params).fReprojectedHrUv);
}

fn ReprojectHistoryColor(params: AccumulationPassCommonParams, data: ptr<function, AccumulationPassData>) {
    let fReprojectedHistory = HistorySample(params.fReprojectedHrUv, PreviousFrameUpscaleSize());

    (*data).fHistoryColor = fReprojectedHistory.rgb;
    (*data).fHistoryColor *= DeltaPreExposure();
    (*data).fHistoryColor *= Exposure();

    (*data).fHistoryColor = RGBToYCoCg((*data).fHistoryColor);

    (*data).fLock = fReprojectedHistory.w;
}

// ---------------------------------------------------------------------------------------------
// ffx_fsr3upscaler_upsample.h
// ---------------------------------------------------------------------------------------------

fn Deringing(clippingBox: RectificationBox, fColor: vec3<f32>) -> vec3<f32> {
    return clamp(fColor, clippingBox.aabbMin, clippingBox.aabbMax);
}

// FFX_FSR3UPSCALER_OPTION_UPSAMPLE_USE_LANCZOS_TYPE 2: the approximation.
fn GetUpsampleLanczosWeight(fSrcSampleOffset: vec2<f32>, fKernelWeight: f32) -> f32 {
    let fSrcSampleOffsetBiased = fSrcSampleOffset * vec2<f32>(fKernelWeight);
    let fSampleWeight = Lanczos2ApproxSq(dot(fSrcSampleOffsetBiased, fSrcSampleOffsetBiased));
    return fSampleWeight;
}

fn ComputeMaxKernelWeight() -> f32 {
    let fKernelSizeBias = 1.0 + (1.0 / DownscaleFactor() - 1.0).x;

    return min(1.99, fKernelSizeBias);
}

fn LoadPreparedColor(iSamplePos: vec2<i32>) -> vec3<f32> {
    let fRgb = max(vec3<f32>(0.0, 0.0, 0.0), LoadInputColor(iSamplePos)) * Exposure();
    let fPreparedYCoCg = RGBToYCoCg(fRgb);

    return fPreparedYCoCg;
}

fn ComputeUpsampledColorAndWeight(params: AccumulationPassCommonParams, data: ptr<function, AccumulationPassData>) {
    // We compute a sliced lanczos filter with 2 lobes (other slices are accumulated temporaly)
    let fDstOutputPos = vec2<f32>(params.iPxHrPos) + vec2<f32>(0.5);
    let fSrcOutputPos = fDstOutputPos * DownscaleFactor();
    let iSrcInputPos = vec2<i32>(floor(fSrcOutputPos));
    let fSrcUnjitteredPos = (vec2<f32>(iSrcInputPos) + vec2<f32>(0.5, 0.5)) - Jitter(); // This is the un-jittered position of the sample at offset 0,0
    let fBaseSampleOffset = fSrcUnjitteredPos - fSrcOutputPos;

    var offsetTL: vec2<i32>;
    offsetTL.x = select(-1, -2, fSrcUnjitteredPos.x > fSrcOutputPos.x);
    offsetTL.y = select(-1, -2, fSrcUnjitteredPos.y > fSrcOutputPos.y);

    // Load samples
    // If fSrcUnjitteredPos.y > fSrcOutputPos.y, indicates offsetTL.y = -2, sample offset Y will be [-2, 1], clipbox will be rows [1, 3].
    // Flip row# for sampling offset in this case, so first 0~2 rows in the sampled array can always be used for computing the clipbox.
    // This reduces branch or cmove on sampled colors, but moving this overhead to sample position / weight calculation time which apply to less values.
    let bFlipRow = fSrcUnjitteredPos.y > fSrcOutputPos.y;
    let bFlipCol = fSrcUnjitteredPos.x > fSrcOutputPos.x;
    let fOffsetTL = vec2<f32>(offsetTL);

    let bIsInitialSample = (params.fAccumulation == 0.0);

    // The SDK loads the nine samples into an array, then weighs them in a second loop. The
    // weights do not depend on the samples, so here one loop loads and weighs each sample in
    // the same order, without an array a driver would put in scratch memory.

    // Identify how much of each upsampled color to be used for this frame
    let fKernelBiasMax = ComputeMaxKernelWeight();
    let fKernelBiasMin = max(1.0, ((1.0 + fKernelBiasMax) * 0.3));

    let fKernelBiasWeight =
        min(1.0 - params.fDisocclusion * 0.5,
        min(1.0 - params.fShadingChange,
        ffxSaturate((*data).fHistoryWeight * 5.0)
        ));

    let fKernelBias = mix(fKernelBiasMin, fKernelBiasMax, fKernelBiasWeight);

    for (var row = 0; row < 3; row++) {
        for (var col = 0; col < 3; col++) {
            let sampleColRow = vec2<i32>(select(col, 3 - col, bFlipCol), select(row, 3 - row, bFlipRow));
            let iSrcSamplePos = iSrcInputPos + offsetTL + sampleColRow;
            let iSampleCoord = ClampLoad(iSrcSamplePos, vec2<i32>(0, 0), RenderSize());

            var fSample = LoadPreparedColor(iSampleCoord);
            if (FFX_FSR3UPSCALER_OPTION_HDR_COLOR_INPUT && bIsInitialSample) {
                // YCoCg -> RGB -> Tonemap -> YCoCg (Use RGB tonemapper to avoid color desaturation)
                fSample = RGBToYCoCg(Tonemap(YCoCgToRGB(fSample)));
            }

            let fOffset = fOffsetTL + vec2<f32>(sampleColRow);
            let fSrcSampleOffset = fBaseSampleOffset + fOffset;

            let fOnScreenFactor = f32(IsOnScreen(iSrcSamplePos, RenderSize()));

            if (!bIsInitialSample) {
                let fSampleWeight = fOnScreenFactor * GetUpsampleLanczosWeight(fSrcSampleOffset, fKernelBias);

                (*data).fUpsampledColor += fSample * fSampleWeight;
                (*data).fUpsampledWeight += fSampleWeight;
            }

            // Update rectification box
            {
                let fRectificationCurveBias = -2.3;
                let fSrcSampleOffsetSq = dot(fSrcSampleOffset, fSrcSampleOffset);
                let fBoxSampleWeight = exp(fRectificationCurveBias * fSrcSampleOffsetSq) * fOnScreenFactor;

                let bInitialSample = (row == 0) && (col == 0);
                (*data).clippingBox = RectificationBoxAddSample(bInitialSample, (*data).clippingBox, fSample, fBoxSampleWeight);
            }
        }
    }

    (*data).clippingBox = RectificationBoxComputeVarianceBoxData((*data).clippingBox);

    (*data).fUpsampledWeight *= f32((*data).fUpsampledWeight > FSR3UPSCALER_EPSILON);

    if ((*data).fUpsampledWeight > FSR3UPSCALER_EPSILON) {
        // Normalize for deringing (we need to compare colors)
        (*data).fUpsampledColor = (*data).fUpsampledColor / (*data).fUpsampledWeight;
        (*data).fUpsampledWeight *= fAverageLanczosWeightPerFrame;

        (*data).fUpsampledColor = Deringing((*data).clippingBox, (*data).fUpsampledColor);
    }

    // Initial samples using tonemapped upsampling
    if (bIsInitialSample) {
        if (FFX_FSR3UPSCALER_OPTION_HDR_COLOR_INPUT) {
            (*data).fUpsampledColor = RGBToYCoCg(InverseTonemap(YCoCgToRGB((*data).clippingBox.boxCenter)));
        } else {
            (*data).fUpsampledColor = (*data).clippingBox.boxCenter;
        }
        (*data).fUpsampledWeight = 1.0;
        (*data).fHistoryWeight = 0.0;
    }
}

// ---------------------------------------------------------------------------------------------
// ffx_fsr3upscaler_accumulate.h
// ---------------------------------------------------------------------------------------------

// Accumulate(AccumulationPassCommonParams, inout AccumulationPassData)
fn AccumulateColor(params: AccumulationPassCommonParams, data: ptr<function, AccumulationPassData>) {
    // Avoid invalid values when accumulation and upsampled weight is 0
    (*data).fHistoryWeight *= f32((*data).fHistoryWeight > FSR3UPSCALER_FP16_MIN);
    (*data).fHistoryWeight = max(FSR3UPSCALER_EPSILON, (*data).fHistoryWeight + (*data).fUpsampledWeight);

    if (FFX_FSR3UPSCALER_OPTION_HDR_COLOR_INPUT) {
        // YCoCg -> RGB -> Tonemap -> YCoCg (Use RGB tonemapper to avoid color desaturation)
        (*data).fUpsampledColor = RGBToYCoCg(Tonemap(YCoCgToRGB((*data).fUpsampledColor)));
        (*data).fHistoryColor = RGBToYCoCg(Tonemap(YCoCgToRGB((*data).fHistoryColor)));
    }

    let fAlpha = ffxSaturate((*data).fUpsampledWeight / (*data).fHistoryWeight);
    (*data).fHistoryColor = mix((*data).fHistoryColor, (*data).fUpsampledColor, fAlpha);
    (*data).fHistoryColor = YCoCgToRGB((*data).fHistoryColor);

    if (FFX_FSR3UPSCALER_OPTION_HDR_COLOR_INPUT) {
        (*data).fHistoryColor = InverseTonemap((*data).fHistoryColor);
    }
}

fn RectifyHistory(params: AccumulationPassCommonParams, data: ptr<function, AccumulationPassData>) {
    let f4kVelocityFactor = ffxSaturate(params.f4KVelocity / 20.0);
    let fDistanceFactor = ffxSaturate(0.75 - params.fFarthestDepthInMeters / 20.0);
    let fAccumulationFactor = 1.0 - params.fAccumulation;
    let fReactiveFactor = PowNonNegative(params.fReactiveMask, 1.0 / 2.0);
    let fShadingChangeFactor = params.fShadingChange;
    let fBoxScaleT = max(f4kVelocityFactor, max(fDistanceFactor, max(fAccumulationFactor, max(fReactiveFactor, fShadingChangeFactor))));

    let fBoxScale = mix(3.0, 1.0, fBoxScaleT);
    let fScaledBoxVec = (*data).clippingBox.boxVec * vec3<f32>(1.7, 1.0, 1.0) * fBoxScale;

    let fClampedScaledBoxVec = max(fScaledBoxVec, vec3<f32>(1.193e-7, 1.193e-7, 1.193e-7));
    let fTransformedHistoryColor = ((*data).fHistoryColor - (*data).clippingBox.boxCenter) / fClampedScaledBoxVec;

    if (length(fTransformedHistoryColor) > 1.0) {
        let fClampedHistoryColor = normalize(fTransformedHistoryColor);
        let fFinalClampedHistoryColor = (fClampedHistoryColor * fScaledBoxVec) + (*data).clippingBox.boxCenter;

        // Scale history color using rectification info, also using accumulation mask to avoid potential invalid color protection
        let fHistoryContribution = max(params.fLumaInstabilityFactor, (*data).fLockContributionThisFrame) * params.fAccumulation * (1.0 - params.fDisocclusion);
        (*data).fHistoryColor = mix(fFinalClampedHistoryColor, (*data).fHistoryColor, ffxSaturate(fHistoryContribution));
    }
}

fn UpdateLockStatus(params: AccumulationPassCommonParams, data: ptr<function, AccumulationPassData>) {
    (*data).fLock *= f32(params.bIsNewSample == false);

    let fLifetimeDecreaseFactor = max(ffxSaturate(params.fShadingChange), max(params.fReactiveMask, params.fDisocclusion));
    (*data).fLock = max(0.0, (*data).fLock - fLifetimeDecreaseFactor * fLockMax);

    // Compute this frame lock contribution
    (*data).fLockContributionThisFrame = ffxSaturate(ffxSaturate((*data).fLock - fLockThreshold) * (fLockMax - fLockThreshold));

    let fNewLockIntensity = LoadRwNewLocks(params.iPxHrPos) * (1.0 - max(params.fShadingChange * 0.0, params.fReactiveMask));
    (*data).fLock = max(0.0, min((*data).fLock + fNewLockIntensity, fLockMax));

    // Preparing for next frame
    let fLifetimeDecrease = (0.1 / JitterSequenceLength()) * (1.0 - fLifetimeDecreaseFactor);
    (*data).fLock = max(0.0, (*data).fLock - fLifetimeDecrease);

    // we expect similar motion for next frame
    // kill lock if that location is outside screen, avoid locks to be clamped to screen borders
    let fEstimatedUvNextFrame = params.fHrUv - params.fMotionVector;
    (*data).fLock *= f32(IsUvInside(fEstimatedUvNextFrame) == true);
}

fn ComputeBaseAccumulationWeight(params: AccumulationPassCommonParams, data: ptr<function, AccumulationPassData>) {
    var fBaseAccumulation = params.fAccumulation;

    fBaseAccumulation = min(fBaseAccumulation, mix(fBaseAccumulation, 0.15, ffxSaturate(max(0.0, (params.f4KVelocity * VelocityFactor()) / 0.5))));

    (*data).fHistoryWeight = fBaseAccumulation;
}

fn InitPassData(iPxHrPos: vec2<i32>, params: ptr<function, AccumulationPassCommonParams>, data: ptr<function, AccumulationPassData>) {
    // Init constant params
    (*params).iPxHrPos = iPxHrPos;
    let fHrUv = (vec2<f32>(iPxHrPos) + 0.5) / vec2<f32>(UpscaleSize());
    (*params).fHrUv = fHrUv;
    (*params).fLrUvJittered = fHrUv + Jitter() / vec2<f32>(RenderSize());
    (*params).fLrUv_HwSampler = ClampUv((*params).fLrUvJittered, RenderSize(), MaxRenderSize());

    (*params).fMotionVector = GetMotionVector(iPxHrPos, fHrUv);
    (*params).f4KVelocity = Get4KVelocity((*params).fMotionVector);

    ComputeReprojectedUVs(params);

    let fLumaInstabilityUv_HW = ClampUv(fHrUv, RenderSize(), MaxRenderSize());
    (*params).fLumaInstabilityFactor = SampleLumaInstability(fLumaInstabilityUv_HW);

    let fFarthestDepthUv = ClampUv((*params).fLrUvJittered, RenderSize() / 2, GetFarthestDepthMip1ResourceDimensions());
    (*params).fFarthestDepthInMeters = SampleFarthestDepthMip1(fFarthestDepthUv);
    (*params).bIsNewSample = ((*params).bIsExistingSample == false || 0.0 == FrameIndex());

    let fDilatedReactiveMasks = SampleDilatedReactiveMasks((*params).fLrUv_HwSampler);
    (*params).fReactiveMask = ffxSaturate(fDilatedReactiveMasks[REACTIVE]);
    (*params).fDisocclusion = ffxSaturate(fDilatedReactiveMasks[DISOCCLUSION]);
    (*params).fShadingChange = ffxSaturate(fDilatedReactiveMasks[SHADING_CHANGE]);
    (*params).fAccumulation = ffxSaturate(fDilatedReactiveMasks[ACCUMULAION]);
    (*params).fAccumulation *= f32(round((*params).fAccumulation * 100.0) > 1.0);

    // Init variable data
    (*data).fUpsampledColor = vec3<f32>(0.0, 0.0, 0.0);
    (*data).fHistoryColor = vec3<f32>(0.0, 0.0, 0.0);
    (*data).fHistoryWeight = 1.0;
    (*data).fUpsampledWeight = 0.0;
    (*data).fLock = 0.0;
    (*data).fLockContributionThisFrame = 0.0;
}

// Accumulate(FfxInt32x2 iPxHrPos), with FFX_FSR3UPSCALER_OPTION_APPLY_SHARPENING as an argument.
fn Accumulate(iPxHrPos: vec2<i32>, bApplySharpening: bool) {
    var params: AccumulationPassCommonParams;
    var data: AccumulationPassData;
    InitPassData(iPxHrPos, &params, &data);

    if (params.bIsExistingSample && !params.bIsNewSample) {
        ReprojectHistoryColor(params, &data);
    }

    UpdateLockStatus(params, &data);

    ComputeBaseAccumulationWeight(params, &data);

    ComputeUpsampledColorAndWeight(params, &data);

    RectifyHistory(params, &data);

    AccumulateColor(params, &data);

    data.fHistoryColor /= Exposure();

    data.fHistoryColor = max(data.fHistoryColor, vec3<f32>(0.0, 0.0, 0.0));

    StoreInternalColorAndWeight(iPxHrPos, vec4<f32>(data.fHistoryColor, data.fLock));

    // Output final color when RCAS is disabled
    if (!bApplySharpening) {
        StoreUpscaledOutput(iPxHrPos, data.fHistoryColor);
    }
    StoreNewLocks(iPxHrPos, 0.0);
}

@compute @workgroup_size(8, 8, 1)
fn cs_accumulate(@builtin(global_invocation_id) id: vec3<u32>) {
    Accumulate(vec2<i32>(id.xy), false);
}

@compute @workgroup_size(8, 8, 1)
fn cs_accumulate_sharpen(@builtin(global_invocation_id) id: vec3<u32>) {
    Accumulate(vec2<i32>(id.xy), true);
}
