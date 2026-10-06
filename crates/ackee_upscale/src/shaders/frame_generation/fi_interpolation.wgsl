// FSR 3 frame generation, WGSL port for Ackee: the interpolation pass (the frame halfway between
// the previous and the current one, from the game vectors and the optical flow's, with the
// pixels that need inpainting marked in alpha). Ported from ffx_frameinterpolation.h and
// ffx_frameinterpolation_pass.hlsl from the AMD FidelityFX SDK v1.1.4. See
// crates/ackee_upscale/LICENSES.md.
//
// Differences: the SDK writes into the output, which the inpainting pass then reads and writes
// in place; WebGPU cannot read and write most formats through one binding, so the port writes an
// intermediate texture (Rgba8Unorm when the output is 8-bit, as the SDK's output would round,
// Rgba16Float otherwise, rounded to the output's levels when it has fewer bits than that). The
// vector fields and the pyramid are storage buffers. FI_INTERMEDIATE_FORMAT is replaced with
// the intermediate's storage format when the module is built. The original notice:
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

// #include port_common.wgsl
// #include fi_common.wgsl
// #include fi_vector_field.wgsl

@group(0) @binding(1) var<storage, read> r_game_motion_vector_field_x: array<u32>;
@group(0) @binding(2) var<storage, read> r_optical_flow_motion_vector_field: array<u32>;
@group(0) @binding(3) var r_previous_interpolation_source: texture_2d<f32>;
@group(0) @binding(4) var r_current_interpolation_source: texture_2d<f32>;
@group(0) @binding(5) var r_disocclusion_mask: texture_2d<f32>;
@group(0) @binding(6) var<storage, read> r_inpainting_pyramid: array<vec2<u32>>;
@group(0) @binding(7) var<storage, read> r_counters: array<u32>;
@group(0) @binding(8) var s_LinearClamp: sampler;
@group(0) @binding(9) var rw_output: texture_storage_2d<FI_INTERMEDIATE_FORMAT, write>;
@group(0) @binding(10) var<storage, read> r_game_motion_vector_field_y: array<u32>;

fn LoadPreviousBackbuffer(iPxPos: vec2<i32>) -> vec3<f32> {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_previous_interpolation_source)))) {
        return textureLoad(r_previous_interpolation_source, iPxPos, 0).rgb;
    }
    return vec3<f32>(0.0);
}

fn LoadCurrentBackbuffer(iPxPos: vec2<i32>) -> vec3<f32> {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_current_interpolation_source)))) {
        return textureLoad(r_current_interpolation_source, iPxPos, 0).rgb;
    }
    return vec3<f32>(0.0);
}

fn SampleDisocclusionMask(fUv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(r_disocclusion_mask, s_LinearClamp, fUv, 0.0);
}

fn LoadOpticalFlowFieldMv(iPxSample: vec2<i32>) -> vec2<u32> {
    if (InBounds(iPxSample, vec2<i32>(cbFI.uOpticalFlowFieldSize))) {
        let index = 2u * OpticalFlowFieldIndex(iPxSample);
        return vec2<u32>(r_optical_flow_motion_vector_field[index], r_optical_flow_motion_vector_field[index + 1u]);
    }
    return vec2<u32>(0u);
}

fn FrameIndexSinceLastReset() -> u32 {
    return r_counters[COUNTER_FRAME_INDEX_SINCE_LAST_RESET];
}

fn StoreFrameinterpolationOutput(iPxPos: vec2<i32>, val: vec4<f32>) {
    if (InBounds(iPxPos, DisplaySize())) {
        var v = val;
        // The output format's own rounding, for outputs with fewer bits than the intermediate.
        let steps = cbFI.fIntermediateSteps;
        if (steps > 0.0) {
            v = vec4<f32>(round(ffxSaturate3(v.rgb) * steps) / steps, v.a);
        }
        textureStore(rw_output, iPxPos, v);
    }
}

fn SampleOpticalFlowMotionVectorField(fUv: vec2<f32>) -> VectorFieldEntry {
    let scaleFactor = 1.0;

    let bilinearInfo = GetBilinearSamplingData(fUv, vec2<i32>(vec2<f32>(GetOpticalFlowSize2()) * scaleFactor));

    var vfElement = NewVectorFieldEntry();

    var fWeightSum = 0.0;
    for (var iSampleIndex = 0; iSampleIndex < 4; iSampleIndex++) {
        let iOffset = bilinearInfo.iOffsets[iSampleIndex];
        let iSamplePos = bilinearInfo.iBasePos + iOffset;

        if (IsOnScreen(iSamplePos, vec2<i32>(vec2<f32>(GetOpticalFlowSize2()) * scaleFactor))) {
            let fWeight = bilinearInfo.fWeights[iSampleIndex];

            let packedOpticalFlowMv = LoadOpticalFlowFieldMv(iSamplePos);
            let fOfVectorSample = UnpackVectorFieldEntries(packedOpticalFlowMv);

            vfElement.fMotionVector += fOfVectorSample.fMotionVector * fWeight;
            vfElement.uHighPriorityFactor += fOfVectorSample.uHighPriorityFactor * fWeight;
            vfElement.uLowPriorityFactor += fOfVectorSample.uLowPriorityFactor * fWeight;

            fWeightSum += fWeight;
        }
    }

    if (fWeightSum > 0.0) {
        vfElement.fMotionVector /= fWeightSum;
        vfElement.uHighPriorityFactor /= fWeightSum;
        vfElement.uLowPriorityFactor /= fWeightSum;
    }

    vfElement.bNegOutside = !IsUvInside(fUv - vfElement.fMotionVector);
    vfElement.bPosOutside = !IsUvInside(fUv + vfElement.fMotionVector);
    vfElement.fVelocity = length(vfElement.fMotionVector);
    return vfElement;
}

struct InterpolationSourceColor {
    fRaw: vec3<f32>,
    fLinear: vec3<f32>,
    fBilinearWeightSum: f32,
}

fn SampleTextureBilinear(isCurrent: bool, fUv: vec2<f32>, fMotionVector: vec2<f32>, texSize: vec2<i32>) -> InterpolationSourceColor {
    var result: InterpolationSourceColor;

    let fReprojectedUv = fUv + fMotionVector;
    let bilinearInfo = GetBilinearSamplingData(fReprojectedUv, texSize);

    var fColor = vec3<f32>(0.0, 0.0, 0.0);
    var fWeightSum = 0.0;
    for (var iSampleIndex = 0; iSampleIndex < 4; iSampleIndex++) {
        let iOffset = bilinearInfo.iOffsets[iSampleIndex];
        let iSamplePos = bilinearInfo.iBasePos + iOffset;

        if (IsInRect(iSamplePos, InterpolationRectBase(), InterpolationRectSize())) {
            let fWeight = bilinearInfo.fWeights[iSampleIndex];

            if (isCurrent) {
                fColor += LoadCurrentBackbuffer(iSamplePos).rgb * fWeight;
            } else {
                fColor += LoadPreviousBackbuffer(iSamplePos).rgb * fWeight;
            }
            fWeightSum += fWeight;
        }
    }

    //normalize colors
    fColor = select(vec3<f32>(0.0, 0.0, 0.0), fColor / fWeightSum, fWeightSum != 0.0);

    result.fRaw = fColor;
    result.fLinear = RawRGBToLinear(fColor);
    result.fBilinearWeightSum = fWeightSum;

    return result;
}

fn updateInPaintingWeight(fInPaintingWeight: f32, fFactor: f32) -> f32 {
    return ffxSaturate(max(fInPaintingWeight, fFactor));
}

// computeInterpolatedColor: the colour, and the updated inpainting weight in w.
fn computeInterpolatedColor(iPxPos: vec2<u32>, fInPaintingWeightIn: f32) -> vec4<f32> {
    var fInPaintingWeight = fInPaintingWeightIn;
    var fInterpolatedColor: vec3<f32>;

    let fUvInInterpolationRect = (vec2<f32>(vec2<i32>(iPxPos) - InterpolationRectBase()) + 0.5) / vec2<f32>(InterpolationRectSize());
    let fUvInScreenSpace = (vec2<f32>(iPxPos) + 0.5) / vec2<f32>(DisplaySize());
    let fLrUvInInterpolationRect = fUvInInterpolationRect * (vec2<f32>(RenderSize()) / vec2<f32>(GetMaxRenderSize()));

    let fUvLetterBoxScale = vec2<f32>(InterpolationRectSize()) / vec2<f32>(DisplaySize());

    // game MV are top left aligned, the function scales them to render res UV
    let gameMv = LoadInpaintedGameFieldMv(fUvInInterpolationRect);

    // OF is done on the back buffers which already have black bars
    let ofMv = SampleOpticalFlowMotionVectorField(fUvInScreenSpace);

    // Binarize disucclusion factor
    var fDisocclusionFactor = select(vec2<f32>(0.0), vec2<f32>(1.0), ffxSaturate2(SampleDisocclusionMask(fLrUvInInterpolationRect).xy) == vec2<f32>(1.0, 1.0));

    let fPrevColorGame = SampleTextureBilinear(false, fUvInScreenSpace, gameMv.fMotionVector * fUvLetterBoxScale, DisplaySize()); // Get in previous frame buffer, the color of interpolated pixel
    let fCurrColorGame = SampleTextureBilinear(true, fUvInScreenSpace, -gameMv.fMotionVector * fUvLetterBoxScale, DisplaySize()); // Get color in current framebuffer, of color of interpolated pixel

    let fPrevColorOF = SampleTextureBilinear(false, fUvInScreenSpace, ofMv.fMotionVector * fUvLetterBoxScale, DisplaySize());
    let fCurrColorOF = SampleTextureBilinear(true, fUvInScreenSpace, -ofMv.fMotionVector * fUvLetterBoxScale, DisplaySize());

    var fDisoccludedFactor = 0.0;

    // Disocclusion logic
    {
        fDisocclusionFactor.x *= select(0.0, 1.0, !gameMv.bPosOutside); // fDisocclusionFactor.x of 1 means the pos of interpolated pixel is within bounds of previous frame.
        fDisocclusionFactor.y *= select(0.0, 1.0, !gameMv.bNegOutside); // fDisocclusionFactor.y of 1 means the pos of interpolated pixel is within bounds of current frame

        // Inpaint in bi-directional disocclusion areas
        fInPaintingWeight = updateInPaintingWeight(fInPaintingWeight, select(0.0, 1.0, length(fDisocclusionFactor) <= FFX_FRAMEINTERPOLATION_EPSILON));

        var t = 0.5;
        t += 0.5 * (1.0 - (fDisocclusionFactor.x));
        t -= 0.5 * (1.0 - (fDisocclusionFactor.y));
        // Say if fDisocclusionFactor.x is 1 and fDisocclusionFactor.y = 0, then t will be 0. fInterpolatedColor will be entirely from fPrevColorGame
        fInterpolatedColor = mix(fPrevColorGame.fRaw, fCurrColorGame.fRaw, ffxSaturate(t));
        fDisoccludedFactor = ffxSaturate(1.0 - min(fDisocclusionFactor.x, fDisocclusionFactor.y));

        if (fPrevColorGame.fBilinearWeightSum == 0.0) {
            fInterpolatedColor = fCurrColorGame.fRaw;
        } else if (fCurrColorGame.fBilinearWeightSum == 0.0) {
            fInterpolatedColor = fPrevColorGame.fRaw;
        }
        if (fPrevColorGame.fBilinearWeightSum == 0.0 && fCurrColorGame.fBilinearWeightSum == 0.0) {
            fInPaintingWeight = 1.0;
        }
    }

    {
        var ofT = 0.5;

        if (fPrevColorOF.fBilinearWeightSum > 0.0 && fCurrColorOF.fBilinearWeightSum > 0.0) {
            ofT = 0.5;
        } else if (fPrevColorOF.fBilinearWeightSum > 0.0) {
            ofT = 0.0;
        } else {
            ofT = 1.0;
        }

        let ofColor = mix(fPrevColorOF.fRaw, fCurrColorOF.fRaw, ofT);

        let fOF_Sim = NormalizedDot3(fPrevColorOF.fRaw, fCurrColorOF.fRaw);
        var fGame_Sim = NormalizedDot3(fPrevColorGame.fRaw, fCurrColorGame.fRaw);

        fGame_Sim = mix(max(FFX_FRAMEINTERPOLATION_EPSILON, fGame_Sim), 1.0, ffxSaturate(fDisoccludedFactor));
        var fGameMvBias = PowNonNegative(ffxSaturate(fGame_Sim / max(FFX_FRAMEINTERPOLATION_EPSILON, fOF_Sim)), 1.0);

        let fFrameIndexFactor = select(0.0, 1.0, FrameIndexSinceLastReset() < 10u);
        fGameMvBias = mix(fGameMvBias, 1.0, fFrameIndexFactor);

        fInterpolatedColor = mix(ofColor, fInterpolatedColor, ffxSaturate(fGameMvBias));
    }

    return vec4<f32>(fInterpolatedColor, fInPaintingWeight);
}

@compute @workgroup_size(8, 8, 1)
fn cs_interpolation(@builtin(global_invocation_id) globalId: vec3<u32>) {
    let iPxPos = vec2<i32>(globalId.xy);
    var fColor = vec3<f32>(0.0, 0.0, 0.0);
    var fInPaintingWeight = 0.0;

    if (IsInRect(iPxPos, InterpolationRectBase(), InterpolationRectSize()) == false || FrameIndexSinceLastReset() == 0u) {
        // if we just reset or we are out of the interpolation rect, copy the current back buffer and don't interpolate
        fColor = LoadCurrentBackbuffer(iPxPos);
    } else {
        let interpolated = computeInterpolatedColor(globalId.xy, fInPaintingWeight);
        fColor = interpolated.rgb;
        fInPaintingWeight = interpolated.w;
    }

    StoreFrameinterpolationOutput(iPxPos, vec4<f32>(fColor, fInPaintingWeight));
}
