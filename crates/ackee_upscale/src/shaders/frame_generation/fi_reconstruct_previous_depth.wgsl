// FSR 3 frame generation, WGSL port for Ackee: the interpolated frame's estimated depth (this
// frame's dilated depth pushed halfway along its motion, the nearest winning). Ported from
// ffx_frameinterpolation_reconstruct_previous_depth.h and
// ffx_frameinterpolation_reconstruct_previous_depth_pass.hlsl from the AMD FidelityFX SDK
// v1.1.4. See crates/ackee_upscale/LICENSES.md.
//
// Differences: the depth is a buffer written with atomicMax (see fi_common.wgsl); there is no
// distortion field (the SDK's default is a 1x1 zero texture, an offset of zero). The original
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

@group(0) @binding(1) var r_dilated_motion_vectors: texture_2d<f32>;
@group(0) @binding(2) var r_dilated_depth: texture_2d<f32>;
@group(0) @binding(3) var<storage, read_write> rw_reconstructed_depth_interpolated_frame: array<atomic<u32>>;

fn LoadDilatedMotionVector(iPxPos: vec2<i32>) -> vec2<f32> {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_dilated_motion_vectors)))) {
        return textureLoad(r_dilated_motion_vectors, iPxPos, 0).xy;
    }
    return vec2<f32>(0.0);
}

fn LoadDilatedDepth(iPxPos: vec2<i32>) -> f32 {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_dilated_depth)))) {
        return textureLoad(r_dilated_depth, iPxPos, 0).x;
    }
    return 0.0;
}

fn UpdateReconstructedDepthInterpolatedFrame(iPxSample: vec2<i32>, fDepth: f32) {
    let uDepth = bitcast<u32>(fDepth);
    if (uDepth <= RECONSTRUCTED_DEPTH_FAR_BITS && InBounds(iPxSample, GetMaxRenderSize())) {
        atomicMax(&rw_reconstructed_depth_interpolated_frame[MaxRenderIndex(iPxSample)], RECONSTRUCTED_DEPTH_FAR_BITS - uDepth);
    }
}

fn ReconstructPrevDepth(iPxPos: vec2<i32>, depthTarget: u32, fDepth: f32, fMotionVector: vec2<f32>, iPxDepthSize: vec2<i32>) {
    let fUv = (vec2<f32>(iPxPos) + 0.5) / vec2<f32>(iPxDepthSize);

    // Project current depth into previous frame locations.
    // Push to all pixels having some contribution if reprojection is using bilinear logic.
    let bilinearInfo = GetBilinearSamplingData(fUv + fMotionVector, RenderSize());
    for (var iSampleIndex = 0; iSampleIndex < 4; iSampleIndex++) {
        let iOffset = bilinearInfo.iOffsets[iSampleIndex];
        let iSamplePos = bilinearInfo.iBasePos + iOffset;
        let fSampleWeight = bilinearInfo.fWeights[iSampleIndex];

        if (fSampleWeight > fReconstructedDepthBilinearWeightThreshold) {
            if (IsOnScreen(iSamplePos, RenderSize())) {
                if (depthTarget != 0u) {
                    UpdateReconstructedDepthInterpolatedFrame(iSamplePos, fDepth);
                }
            }
        }
    }
}

@compute @workgroup_size(8, 8, 1)
fn cs_reconstruct_previous_depth(@builtin(global_invocation_id) globalId: vec3<u32>) {
    let iPxPos = vec2<i32>(globalId.xy);

    let fMotionVector = LoadDilatedMotionVector(iPxPos);
    let fDilatedDepth = LoadDilatedDepth(iPxPos);

    ReconstructPrevDepth(iPxPos, 1u, fDilatedDepth, fMotionVector * 0.5, RenderSize());
}
