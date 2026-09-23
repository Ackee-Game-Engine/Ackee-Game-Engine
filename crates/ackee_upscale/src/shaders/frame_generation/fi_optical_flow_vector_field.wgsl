// FSR 3 frame generation, WGSL port for Ackee: the optical flow vector field (each optical flow
// block's smoothed vector scattered halfway along itself, with a priority from its speed and
// colour match). Ported from ffx_frameinterpolation_optical_flow_vector_field.h and
// ffx_frameinterpolation_optical_flow_vector_field_pass.hlsl from the AMD FidelityFX SDK v1.1.4.
// See crates/ackee_upscale/LICENSES.md.
//
// Differences:
// - The optical flow's vectors and the field are storage buffers (the field's X and Y
//   interleaved, written with atomicMax as the SDK's InterlockedMax).
// - The confidence the SDK loads is not used by its arithmetic and is not bound.
// - Where no neighbour moves (the weights sum to zero) the SDK's average is 0/0, a NaN whose
//   weights D3D's max with 0 turns into zeros; here that case gives the zero vector directly.
//   pow() of a negative dot product, a NaN the same max discards, is written as 0.
//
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

// #include port_common.wgsl
// #include fi_common.wgsl

// The optical flow's output: a vector in display pixels per 8x8 block.
@group(0) @binding(1) var<storage, read> r_optical_flow: array<vec2<i32>>;
@group(0) @binding(2) var r_previous_interpolation_source: texture_2d<f32>;
@group(0) @binding(3) var r_current_interpolation_source: texture_2d<f32>;
@group(0) @binding(4) var s_LinearClamp: sampler;
@group(0) @binding(5) var<storage, read_write> rw_optical_flow_motion_vector_field: array<atomic<u32>>;

fn LoadOpticalFlow(iPxPos: vec2<i32>) -> vec2<f32> {
    let size = vec2<i32>(cbFI.uOpticalFlowVectorSize);
    if (InBounds(iPxPos, size)) {
        return vec2<f32>(r_optical_flow[u32(iPxPos.y) * u32(size.x) + u32(iPxPos.x)]) * GetOpticalFlowScale();
    }
    return vec2<f32>(0.0);
}

fn SamplePreviousBackbuffer(fUv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(r_previous_interpolation_source, s_LinearClamp, fUv, 0.0).xyz;
}

fn SampleCurrentBackbuffer(fUv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(r_current_interpolation_source, s_LinearClamp, fUv, 0.0).xyz;
}

fn UpdateOpticalflowMotionVectorField(iPxPos: vec2<i32>, packedVector: vec2<u32>) {
    if (InBounds(iPxPos, vec2<i32>(cbFI.uOpticalFlowFieldSize))) {
        let index = 2u * OpticalFlowFieldIndex(iPxPos);
        atomicMax(&rw_optical_flow_motion_vector_field[index], packedVector.x);
        atomicMax(&rw_optical_flow_motion_vector_field[index + 1u], packedVector.y);
    }
}

fn computeOpticalFlowFieldMvs(dtID: vec2<u32>, fOpticalFlowVector: vec2<f32>) {
    let fUv = vec2<f32>(vec2<f32>(dtID) + 0.5) / vec2<f32>(GetOpticalFlowSize2());

    let scaleFactor = 1.0;
    let fMotionVectorHalf = fOpticalFlowVector * 0.5;

    // pixel position in current frame + fOpticalFlowVector-> pixel position in previous frame
    let prevBackbufferCol = SamplePreviousBackbuffer(fUv + fOpticalFlowVector);
    let curBackbufferCol = SampleCurrentBackbuffer(fUv);

    let prevLuma = 0.001 + RawRGBToLuminance(prevBackbufferCol);
    let currLuma = 0.001 + RawRGBToLuminance(curBackbufferCol);

    let fVelocity = length(fOpticalFlowVector * vec2<f32>(InterpolationRectSize()));
    let uHighPriorityFactor = select(0u, 1u, fVelocity > 1.0) * u32(ffxSaturate(fVelocity / length(vec2<f32>(InterpolationRectSize()) * 0.05)) * f32(PRIORITY_HIGH_MAX));

    if (uHighPriorityFactor > 0u) {
        let uLowPriorityFactor = u32(round(PowNonNegative(MinDividedByMax(prevLuma, currLuma), 1.0 / 1.0) * f32(PRIORITY_LOW_MAX)))
            * select(0u, 1u, IsUvInside(fUv + fOpticalFlowVector));

        // Project current depth into previous frame locations.
        // Push to all pixels having some contribution if reprojection is using bilinear logic.

        let packedVectorPrimary = PackVectorFieldEntries(true, uHighPriorityFactor, uLowPriorityFactor, fMotionVectorHalf);

        let bilinearInfo = GetBilinearSamplingData(fUv + fMotionVectorHalf, GetOpticalFlowSize2());
        for (var iSampleIndex = 0; iSampleIndex < 4; iSampleIndex++) {
            let iOffset = bilinearInfo.iOffsets[iSampleIndex];
            let iSamplePos = bilinearInfo.iBasePos + iOffset;

            if (IsOnScreen(iSamplePos, GetOpticalFlowSize2())) {
                UpdateOpticalflowMotionVectorField(iSamplePos, packedVectorPrimary);
            }
        }
    }
}

@compute @workgroup_size(8, 8, 1)
fn cs_optical_flow_vector_field(@builtin(global_invocation_id) globalId: vec3<u32>) {
    let iPxPos = vec2<i32>(globalId.xy);

    var fOpticalFlowVector = vec2<f32>(0.0, 0.0);
    var fOpticalFlowVector3x3Avg = vec2<f32>(0.0, 0.0);
    let size = 1;
    var sw = 0.0;

    for (var y = -size; y <= size; y++) {
        for (var x = -size; x <= size; x++) {
            let samplePos = iPxPos + vec2<i32>(x, y);

            let vs = LoadOpticalFlow(samplePos);

            let len = length(vs * vec2<f32>(InterpolationRectSize()));
            let len_factor = max(0.0, 512.0 - len) * select(0.0, 1.0, len > 1.0);
            let w = len_factor;

            fOpticalFlowVector3x3Avg += vs * w;

            sw += w;
        }
    }

    // D3D's 0/0 when nothing moves makes every weight below 0 (see the header).
    let bAverageDefined = sw != 0.0;
    fOpticalFlowVector3x3Avg /= select(1.0, sw, bAverageDefined);

    sw = 0.0;
    for (var y = -size; y <= size; y++) {
        for (var x = -size; x <= size; x++) {
            let samplePos = iPxPos + vec2<i32>(x, y);

            let vs = LoadOpticalFlow(samplePos);

            let len = length(vs * vec2<f32>(InterpolationRectSize()));
            let len_factor = max(0.0, 512.0 - len) * select(0.0, 1.0, len > 1.0);

            var w = 0.0;
            if (bAverageDefined) {
                w = max(0.0, PowNonNegative(dot(fOpticalFlowVector3x3Avg, vs), 1.25)) * len_factor;
            }

            fOpticalFlowVector += vs * w;
            sw += w;
        }
    }

    if (sw > FFX_FRAMEINTERPOLATION_EPSILON) {
        fOpticalFlowVector /= sw;
    }

    computeOpticalFlowFieldMvs(globalId.xy, fOpticalFlowVector);
}
