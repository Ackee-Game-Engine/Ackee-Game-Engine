// FSR 3 frame generation, WGSL port for Ackee: the frame interpolation's prepare pass (the
// SDK's ffxFrameInterpolationPrepare, which runs when FSR's upscaler does not provide these
// surfaces): the depth dilated to the nearest of each pixel's 3x3 neighbourhood, the motion at
// that neighbour, and the previous frame's nearest depth reconstructed by pushing this frame's
// along the motion. Ported from ffx_frameinterpolation_reconstruct_dilated_velocity_and_previous_depth.h
// and ffx_frameinterpolation_reconstruct_and_dilate_pass.hlsl from the AMD FidelityFX SDK
// v1.1.4, for render-size motion vectors without jitter. See crates/ackee_upscale/LICENSES.md.
//
// Differences: the reconstructed depth is a buffer written with atomicMax (see fi_common.wgsl);
// the dilated motion, R16G16_FLOAT in the SDK, is Rg32Float rounded to half precision; loads
// outside the render size read zero, as loads outside the SDK's render-size inputs do. The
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

// #include port_common.wgsl
// #include fi_common.wgsl

@group(0) @binding(1) var r_input_motion_vectors: texture_2d<f32>;
@group(0) @binding(2) var r_input_depth: texture_2d<f32>;
@group(0) @binding(3) var<storage, read_write> rw_reconstructed_depth_previous_frame: array<atomic<u32>>;
@group(0) @binding(4) var rw_dilated_motion_vectors: texture_storage_2d<rg32float, write>;
@group(0) @binding(5) var rw_dilated_depth: texture_storage_2d<r32float, write>;

// The engine's inputs may be larger than the render size (a pool); nothing outside it is read.
fn InputSize(dims: vec2<u32>) -> vec2<i32> {
    return min(RenderSize(), TextureSize(dims));
}

fn LoadInputDepth(iPxPos: vec2<i32>) -> f32 {
    if (InBounds(iPxPos, InputSize(textureDimensions(r_input_depth)))) {
        return textureLoad(r_input_depth, iPxPos, 0).x;
    }
    return 0.0;
}

fn LoadInputMotionVector(iPxDilatedMotionVectorPos: vec2<i32>) -> vec2<f32> {
    var fSrcMotionVector = vec2<f32>(0.0);
    if (InBounds(iPxDilatedMotionVectorPos, InputSize(textureDimensions(r_input_motion_vectors)))) {
        fSrcMotionVector = textureLoad(r_input_motion_vectors, iPxDilatedMotionVectorPos, 0).xy;
    }

    // The renderer removes the jitter from its motion (no FFX_FRAMEINTERPOLATION_OPTION_JITTERED_MOTION_VECTORS).
    return fSrcMotionVector * MotionVectorScale();
}

fn StoreDilatedDepth(iPxPos: vec2<i32>, val: f32) {
    if (InBounds(iPxPos, TextureSize(textureDimensions(rw_dilated_depth)))) {
        textureStore(rw_dilated_depth, iPxPos, vec4<f32>(val, 0.0, 0.0, 0.0));
    }
}

fn StoreDilatedMotionVectors(iPxPos: vec2<i32>, val: vec2<f32>) {
    if (InBounds(iPxPos, TextureSize(textureDimensions(rw_dilated_motion_vectors)))) {
        textureStore(rw_dilated_motion_vectors, iPxPos, vec4<f32>(QuantizeF16x2(val), 0.0, 0.0));
    }
}

fn UpdateReconstructedDepthPreviousFrame(iPxSample: vec2<i32>, fDepth: f32) {
    let uDepth = bitcast<u32>(fDepth);
    // InterlockedMin(asuint(fDepth)) over a clear to asuint(1.0): depths the minimum could never
    // pick (above 1, negative, NaN) are dropped, as the minimum drops them.
    if (uDepth <= RECONSTRUCTED_DEPTH_FAR_BITS && InBounds(iPxSample, GetMaxRenderSize())) {
        atomicMax(&rw_reconstructed_depth_previous_frame[MaxRenderIndex(iPxSample)], RECONSTRUCTED_DEPTH_FAR_BITS - uDepth);
    }
}

fn ReconstructPrevDepth(iPxPos: vec2<i32>, fDepth: f32, fMotionVectorIn: vec2<f32>, iPxDepthSize: vec2<i32>) {
    let fMotionVector = fMotionVectorIn * select(0.0, 1.0, length(fMotionVectorIn * vec2<f32>(DisplaySize())) > 0.1);

    let fUv = (vec2<f32>(iPxPos) + 0.5) / vec2<f32>(iPxDepthSize);
    let fReprojectedUv = fUv + fMotionVector;

    let bilinearInfo = GetBilinearSamplingData(fReprojectedUv, RenderSize());

    // Project current depth into previous frame locations.
    // Push to all pixels having some contribution if reprojection is using bilinear logic.
    for (var iSampleIndex = 0; iSampleIndex < 4; iSampleIndex++) {
        let iOffset = bilinearInfo.iOffsets[iSampleIndex];
        let fWeight = bilinearInfo.fWeights[iSampleIndex];

        if (fWeight > fReconstructedDepthBilinearWeightThreshold) {
            let iStorePos = bilinearInfo.iBasePos + iOffset;
            if (IsOnScreen(iStorePos, iPxDepthSize)) {
                UpdateReconstructedDepthPreviousFrame(iStorePos, fDepth);
            }
        }
    }
}

@compute @workgroup_size(8, 8, 1)
fn cs_reconstruct_and_dilate(@builtin(global_invocation_id) globalId: vec3<u32>) {
    let iPxLrPos = vec2<i32>(globalId.xy);
    let iPxSize = RenderSize();

    // FindNearestDepth
    var iSampleOffsets = array<vec2<i32>, 9>(
        vec2<i32>(0, 0),
        vec2<i32>(1, 0),
        vec2<i32>(0, 1),
        vec2<i32>(0, -1),
        vec2<i32>(-1, 0),
        vec2<i32>(-1, 1),
        vec2<i32>(1, 1),
        vec2<i32>(-1, -1),
        vec2<i32>(1, -1),
    );
    var depth: array<f32, 9>;
    for (var iSampleIndex = 0; iSampleIndex < 9; iSampleIndex++) {
        let iPos = iPxLrPos + iSampleOffsets[iSampleIndex];
        depth[iSampleIndex] = LoadInputDepth(iPos);
    }

    var iNearestDepthCoord = iPxLrPos;
    var fDilatedDepth = depth[0];
    for (var iSampleIndex = 1; iSampleIndex < 9; iSampleIndex++) {
        let iPos = iPxLrPos + iSampleOffsets[iSampleIndex];
        if (IsOnScreen(iPos, iPxSize)) {
            let fNdDepth = depth[iSampleIndex];
            if (fNdDepth < fDilatedDepth) {
                iNearestDepthCoord = iPos;
                fDilatedDepth = fNdDepth;
            }
        }
    }

    // FFX_FRAMEINTERPOLATION_OPTION_LOW_RES_MOTION_VECTORS
    let iMotionVectorPos = iNearestDepthCoord;

    let fDilatedMotionVector = LoadInputMotionVector(iMotionVectorPos);

    StoreDilatedDepth(iPxLrPos, fDilatedDepth);
    StoreDilatedMotionVectors(iPxLrPos, fDilatedMotionVector);

    ReconstructPrevDepth(iPxLrPos, fDilatedDepth, fDilatedMotionVector, RenderSize());
}
