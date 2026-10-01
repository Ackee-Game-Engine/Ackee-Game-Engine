// FSR 3 frame generation, WGSL port for Ackee: the disocclusion masks (where the interpolated
// frame sees something the previous frame, or the current one, did not). Ported from
// ffx_frameinterpolation_disocclusion_mask.h and ffx_frameinterpolation_disocclusion_mask_pass.hlsl
// from the AMD FidelityFX SDK v1.1.4. See crates/ackee_upscale/LICENSES.md.
//
// Differences: the reconstructed depths are buffers (see fi_common.wgsl) and the vector field and
// pyramid storage buffers; the mask, R8G8_UNORM in the SDK, is Rgba8Unorm (WebGPU cannot store
// the former); there is no distortion field (an offset of zero, the SDK's default). The original
// notice:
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
@group(0) @binding(2) var<storage, read> r_reconstructed_depth_previous_frame: array<u32>;
@group(0) @binding(3) var r_dilated_depth: texture_2d<f32>;
@group(0) @binding(4) var<storage, read> r_reconstructed_depth_interpolated_frame: array<u32>;
@group(0) @binding(5) var<storage, read> r_inpainting_pyramid: array<vec2<u32>>;
@group(0) @binding(6) var rw_disocclusion_mask: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(7) var<storage, read> r_game_motion_vector_field_y: array<u32>;

fn LoadDilatedDepth(iPxPos: vec2<i32>) -> f32 {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_dilated_depth)))) {
        return textureLoad(r_dilated_depth, iPxPos, 0).x;
    }
    return 0.0;
}

// asfloat() of the SDK's R32_UINT surfaces, which read zero outside them.
fn LoadReconstructedDepthPreviousFrame(iPxInput: vec2<i32>) -> f32 {
    if (InBounds(iPxInput, GetMaxRenderSize())) {
        return DecodeReconstructedDepth(r_reconstructed_depth_previous_frame[MaxRenderIndex(iPxInput)]);
    }
    return 0.0;
}

fn LoadEstimatedInterpolationFrameDepth(iPxInput: vec2<i32>) -> f32 {
    if (InBounds(iPxInput, GetMaxRenderSize())) {
        return DecodeReconstructedDepth(r_reconstructed_depth_interpolated_frame[MaxRenderIndex(iPxInput)]);
    }
    return 0.0;
}

fn StoreDisocclusionMask(iPxPos: vec2<i32>, val: vec2<f32>) {
    if (InBounds(iPxPos, GetMaxRenderSize())) {
        textureStore(rw_disocclusion_mask, iPxPos, vec4<f32>(val, 0.0, 0.0));
    }
}

const DepthClipBaseScale: f32 = 1.0;

fn LoadEstimatedDepth(estimatedIndex: u32, iSamplePos: vec2<i32>) -> f32 {
    if (estimatedIndex == 0u) {
        return LoadReconstructedDepthPreviousFrame(iSamplePos);
    } else if (estimatedIndex == 1u) {
        return LoadDilatedDepth(iSamplePos);
    }

    return 0.0;
}

fn ComputeDepthClip(estimatedIndex: u32, fUvSample: vec2<f32>, fCurrentDepthSample: f32) -> f32 {
    let fCurrentDepthViewSpace = ConvertFromDeviceDepthToViewSpace(fCurrentDepthSample);
    let bilinearInfo = GetBilinearSamplingData(fUvSample, RenderSize());

    var fDilatedSum = 0.0;
    var fDepth = 0.0;
    var fWeightSum = 0.0;
    for (var iSampleIndex = 0; iSampleIndex < 4; iSampleIndex++) {
        let iOffset = bilinearInfo.iOffsets[iSampleIndex];
        let iSamplePos = bilinearInfo.iBasePos + iOffset;

        if (IsOnScreen(iSamplePos, RenderSize())) {
            let fWeight = bilinearInfo.fWeights[iSampleIndex];
            if (fWeight > fReconstructedDepthBilinearWeightThreshold) {
                let fPrevDepthSample = LoadEstimatedDepth(estimatedIndex, iSamplePos);
                let fPrevNearestDepthViewSpace = ConvertFromDeviceDepthToViewSpace(fPrevDepthSample);

                let fDepthDiff = fCurrentDepthViewSpace - fPrevNearestDepthViewSpace;

                if (fDepthDiff > 0.0) {
                    let fPlaneDepth = max(fPrevDepthSample, fCurrentDepthSample);

                    let fCenter = GetViewSpacePosition(vec2<i32>(vec2<f32>(RenderSize()) * 0.5), RenderSize(), fPlaneDepth);
                    let fCorner = GetViewSpacePosition(vec2<i32>(0, 0), RenderSize(), fPlaneDepth);

                    let fHalfViewportWidth = length(vec2<f32>(RenderSize()));
                    let fDepthThreshold = min(fCurrentDepthViewSpace, fPrevNearestDepthViewSpace);

                    let Ksep = 1.37e-05;
                    let Kfov = length(fCorner) / length(fCenter);
                    let fRequiredDepthSeparation = Ksep * Kfov * fHalfViewportWidth * fDepthThreshold;

                    fDepth += select(0.0, 1.0, (fRequiredDepthSeparation / fDepthDiff) >= 1.0) * fWeight;
                    fWeightSum += fWeight;
                }
            }
        }
    }

    return select(0.0, ffxSaturate(1.0 - fDepth / fWeightSum), fWeightSum > 0.0);
}

@compute @workgroup_size(8, 8, 1)
fn cs_disocclusion_mask(@builtin(global_invocation_id) globalId: vec3<u32>) {
    let iPxPos = vec2<i32>(globalId.xy);

    let fDilatedDepth = LoadEstimatedInterpolationFrameDepth(iPxPos);

    let fDepthUv = (vec2<f32>(iPxPos) + 0.5) / vec2<f32>(RenderSize());
    let fCurrentDepthViewSpace = ConvertFromDeviceDepthToViewSpace(fDilatedDepth);

    let gameMv = LoadInpaintedGameFieldMv(fDepthUv);

    let fDepthClipInterpolatedToPrevious = 1.0 - ComputeDepthClip(0u, fDepthUv + gameMv.fMotionVector, fDilatedDepth);
    let fDepthClipInterpolatedToCurrent = 1.0 - ComputeDepthClip(1u, fDepthUv - gameMv.fMotionVector, fDilatedDepth);
    var fDisocclusionMask = vec2<f32>(fDepthClipInterpolatedToPrevious, fDepthClipInterpolatedToCurrent);

    fDisocclusionMask = select(vec2<f32>(0.0), vec2<f32>(1.0), fDisocclusionMask >= vec2<f32>(FFX_FRAMEINTERPOLATION_EPSILON));

    // Avoid false disocclusion if primary game vector pointer outside screen area
    let fSrcMotionVector = gameMv.fMotionVector * 2.0;
    let iSamplePosPrevious = vec2<i32>((fDepthUv + fSrcMotionVector) * vec2<f32>(RenderSize()));
    fDisocclusionMask.x = ffxSaturate(fDisocclusionMask.x + select(0.0, 1.0, !IsOnScreen(iSamplePosPrevious, RenderSize())));

    let iSamplePosCurrent = vec2<i32>((fDepthUv - fSrcMotionVector) * vec2<f32>(RenderSize()));
    fDisocclusionMask.y = ffxSaturate(fDisocclusionMask.y + select(0.0, 1.0, !IsOnScreen(iSamplePosCurrent, RenderSize())));

    StoreDisocclusionMask(iPxPos, fDisocclusionMask);
}
