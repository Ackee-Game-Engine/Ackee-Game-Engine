// FSR 3.1 upscaler, WGSL port for Ackee: the prepare-inputs pass (dilated depth and motion, the
// reconstructed previous depth, the farthest depth and the frame's luma).
// Ported from ffx_fsr3upscaler_prepare_inputs.h and ffx_fsr3upscaler_prepare_inputs_pass.hlsl
// from the AMD FidelityFX SDK v1.1.4. See crates/ackee_upscale/LICENSES.md. The original notice:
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

@group(0) @binding(1) var r_input_motion_vectors: texture_2d<f32>;
@group(0) @binding(2) var r_input_depth: texture_2d<f32>;
@group(0) @binding(3) var r_input_color_jittered: texture_2d<f32>;
@group(0) @binding(4) var rw_dilated_motion_vectors: texture_storage_2d<rg32float, write>;
@group(0) @binding(5) var rw_dilated_depth: texture_storage_2d<r32float, write>;
@group(0) @binding(6) var<storage, read_write> rw_reconstructed_previous_nearest_depth: array<atomic<u32>>;
@group(0) @binding(7) var rw_farthest_depth: texture_storage_2d<r32float, write>;
@group(0) @binding(8) var rw_current_luma: texture_storage_2d<rgba16float, write>;

fn LoadInputDepth(iPxPos: vec2<i32>) -> f32 {
    if (InBounds(iPxPos, InputSize(textureDimensions(r_input_depth)))) {
        return textureLoad(r_input_depth, iPxPos, 0).x;
    }
    return 0.0;
}

fn LoadInputColor(iPxPos: vec2<i32>) -> vec3<f32> {
    if (InBounds(iPxPos, InputSize(textureDimensions(r_input_color_jittered)))) {
        return textureLoad(r_input_color_jittered, iPxPos, 0).rgb;
    }
    return vec3<f32>(0.0);
}

fn LoadInputMotionVector(iPxDilatedMotionVectorPos: vec2<i32>) -> vec2<f32> {
    var fSrcMotionVector = vec2<f32>(0.0);
    if (InBounds(iPxDilatedMotionVectorPos, InputSize(textureDimensions(r_input_motion_vectors)))) {
        fSrcMotionVector = textureLoad(r_input_motion_vectors, iPxDilatedMotionVectorPos, 0).xy;
    }

    var fUvMotionVector = fSrcMotionVector * MotionVectorScale();

    if (FFX_FSR3UPSCALER_OPTION_JITTERED_MOTION_VECTORS) {
        fUvMotionVector -= MotionVectorJitterCancellation();
    }

    return fUvMotionVector;
}

fn StoreReconstructedDepth(iPxSample: vec2<i32>, fDepth: f32) {
    let uDepth = bitcast<u32>(fDepth);
    // InterlockedMin(asuint(fDepth)) over a surface cleared to asuint(1.0f), kept as the
    // distance below asuint(1.0f) so a zeroed buffer is the clear value. Depths the minimum
    // could never pick (above 1, negative, NaN) are dropped, as the minimum drops them.
    if (uDepth <= RECONSTRUCTED_DEPTH_FAR_BITS) {
        let index = ReconstructedDepthIndex(iPxSample);
        atomicMax(&rw_reconstructed_previous_nearest_depth[index], RECONSTRUCTED_DEPTH_FAR_BITS - uDepth);
    }
}

fn StoreDilatedDepth(iPxPos: vec2<i32>, fDepth: f32) {
    if (InBounds(iPxPos, TextureSize(textureDimensions(rw_dilated_depth)))) {
        textureStore(rw_dilated_depth, iPxPos, vec4<f32>(fDepth, 0.0, 0.0, 0.0));
    }
}

fn StoreDilatedMotionVector(iPxPos: vec2<i32>, fMotionVector: vec2<f32>) {
    if (InBounds(iPxPos, TextureSize(textureDimensions(rw_dilated_motion_vectors)))) {
        textureStore(rw_dilated_motion_vectors, iPxPos, vec4<f32>(QuantizeF16x2(fMotionVector), 0.0, 0.0));
    }
}

fn StoreFarthestDepth(iPxPos: vec2<i32>, fDepth: f32) {
    if (InBounds(iPxPos, TextureSize(textureDimensions(rw_farthest_depth)))) {
        textureStore(rw_farthest_depth, iPxPos, vec4<f32>(QuantizeF16(fDepth), 0.0, 0.0, 0.0));
    }
}

fn StoreCurrentLuma(iPxPos: vec2<i32>, fLuma: f32) {
    if (InBounds(iPxPos, TextureSize(textureDimensions(rw_current_luma)))) {
        textureStore(rw_current_luma, iPxPos, vec4<f32>(fLuma, 0.0, 0.0, 0.0));
    }
}

fn ReconstructPrevDepth(iPxPos: vec2<i32>, fDepth: f32, fMotionVectorIn: vec2<f32>) {
    let fNearestDepthInMeters = min(GetViewSpaceDepthInMeters(fDepth), FSR3UPSCALER_FP16_MAX);
    let fReconstructedDeptMvThreshold = ReconstructedDepthMvPxThreshold(fNearestDepthInMeters);

    // Discard small mvs
    var fMotionVector = fMotionVectorIn;
    fMotionVector *= f32(Get4KVelocity(fMotionVector) > fReconstructedDeptMvThreshold);

    let fUv = (vec2<f32>(iPxPos) + 0.5) / vec2<f32>(RenderSize());
    let fReprojectedUv = fUv + fMotionVector;
    let bilinearInfo = GetBilinearSamplingData(fReprojectedUv, RenderSize());

    // Project current depth into previous frame locations.
    // Push to all pixels having some contribution if reprojection is using bilinear logic.
    for (var iSampleIndex = 0; iSampleIndex < 4; iSampleIndex++) {

        let iOffset = bilinearInfo.iOffsets[iSampleIndex];
        let fWeight = bilinearInfo.fWeights[iSampleIndex];

        if (fWeight > fReconstructedDepthBilinearWeightThreshold) {

            let iStorePos = bilinearInfo.iBasePos + iOffset;
            if (IsOnScreen(iStorePos, RenderSize())) {
                StoreReconstructedDepth(iStorePos, fDepth);
            }
        }
    }
}

struct DepthExtents {
    fNearest: f32,
    fNearestCoord: vec2<i32>,
    fFarthest: f32,
}

// One neighbour of FindDepthExtents' search. The SDK loads the nine depths into an array
// first and then compares them in a loop; here each neighbour is loaded and compared in turn,
// in the same order, without an indexed local array (which a driver puts in scratch memory).
fn DepthExtentsNeighbour(extents: ptr<function, DepthExtents>, iPxPos: vec2<i32>, iOffset: vec2<i32>) {
    let iPos = iPxPos + iOffset;
    if (IsOnScreen(iPos, RenderSize())) {

        let fNdDepth = LoadInputDepth(iPos);
        if (FFX_FSR3UPSCALER_OPTION_INVERTED_DEPTH) {
            if (fNdDepth > (*extents).fNearest) {
                (*extents).fFarthest = min((*extents).fFarthest, fNdDepth);
                (*extents).fNearestCoord = iPos;
                (*extents).fNearest = fNdDepth;
            }
        } else {
            if (fNdDepth < (*extents).fNearest) {
                (*extents).fFarthest = max((*extents).fFarthest, fNdDepth);
                (*extents).fNearestCoord = iPos;
                (*extents).fNearest = fNdDepth;
            }
        }
    }
}

fn FindDepthExtents(iPxPos: vec2<i32>) -> DepthExtents {
    var extents: DepthExtents;

    // find closest depth
    let fDepth = LoadInputDepth(iPxPos);
    extents.fNearestCoord = iPxPos;
    extents.fNearest = fDepth;
    extents.fFarthest = fDepth;
    DepthExtentsNeighbour(&extents, iPxPos, vec2<i32>(1, 0));
    DepthExtentsNeighbour(&extents, iPxPos, vec2<i32>(0, 1));
    DepthExtentsNeighbour(&extents, iPxPos, vec2<i32>(0, -1));
    DepthExtentsNeighbour(&extents, iPxPos, vec2<i32>(-1, 0));
    DepthExtentsNeighbour(&extents, iPxPos, vec2<i32>(-1, 1));
    DepthExtentsNeighbour(&extents, iPxPos, vec2<i32>(1, 1));
    DepthExtentsNeighbour(&extents, iPxPos, vec2<i32>(-1, -1));
    DepthExtentsNeighbour(&extents, iPxPos, vec2<i32>(1, -1));

    return extents;
}

fn DilateMotionVector(iPxPos: vec2<i32>, depthExtents: DepthExtents) -> vec2<f32> {
    var iMotionVectorPos = depthExtents.fNearestCoord;
    if (!FFX_FSR3UPSCALER_OPTION_LOW_RESOLUTION_MOTION_VECTORS) {
        iMotionVectorPos = ComputeHrPosFromLrPos(depthExtents.fNearestCoord);
    }

    let fDilatedMotionVector = LoadInputMotionVector(iMotionVectorPos);

    return fDilatedMotionVector;
}

fn GetCurrentFrameLuma(iPxPos: vec2<i32>) -> f32 {
    // We assume linear data. if non-linear input (sRGB, ...),
    // then we should convert to linear first and back to sRGB on output.
    let fRgb = max(vec3<f32>(0.0, 0.0, 0.0), LoadInputColor(iPxPos));
    let fLuma = RGBToLuma(fRgb);

    return fLuma;
}

fn PrepareInputs(iPxPos: vec2<i32>) {
    let depthExtents = FindDepthExtents(iPxPos);
    let fDilatedMotionVector = DilateMotionVector(iPxPos, depthExtents);

    ReconstructPrevDepth(iPxPos, depthExtents.fNearest, fDilatedMotionVector);

    StoreDilatedMotionVector(iPxPos, fDilatedMotionVector);
    StoreDilatedDepth(iPxPos, depthExtents.fNearest);

    let fFarthestDepthInMeters = min(GetViewSpaceDepthInMeters(depthExtents.fFarthest), FSR3UPSCALER_FP16_MAX);
    StoreFarthestDepth(iPxPos, fFarthestDepthInMeters);

    let fLuma = GetCurrentFrameLuma(iPxPos);
    StoreCurrentLuma(iPxPos, fLuma);
}

@compute @workgroup_size(8, 8, 1)
fn cs_prepare_inputs(@builtin(global_invocation_id) id: vec3<u32>) {
    PrepareInputs(vec2<i32>(id.xy));
}
