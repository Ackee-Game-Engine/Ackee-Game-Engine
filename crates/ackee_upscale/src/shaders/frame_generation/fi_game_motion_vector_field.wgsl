// FSR 3 frame generation, WGSL port for Ackee: the game motion vector field (each pixel's half
// motion scattered to where it lands in the interpolated frame, with a priority from its depth
// and colour match; secondary vectors trailing behind it help the inpainting). Ported from
// ffx_frameinterpolation_game_motion_vector_field.h and
// ffx_frameinterpolation_game_motion_vector_field_pass.hlsl from the AMD FidelityFX SDK v1.1.4.
// See crates/ackee_upscale/LICENSES.md.
//
// Differences:
// - The SDK scatters a pixel's primary vectors and then walks its secondary ones in one pass. A
//   secondary walk stops after it has landed on primaries four times, and what it lands on
//   depends on which other pixels' primaries were written first: the result depends on
//   scheduling. Here the primaries are one dispatch (cs_primary) and the secondaries the next
//   (cs_secondary), which is the SDK's arithmetic in one of the orders it allows, and the same
//   order every time.
// - The field is two storage buffers, X and Y, written with atomicMax as the SDK's
//   InterlockedMax; there is no distortion field (an offset of zero, the SDK's default).
// - normalize() of the zero vector (a pixel at the exact centre), a NaN that D3D's max with 0
//   discards, is written as the zero vector.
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

@group(0) @binding(1) var r_dilated_motion_vectors: texture_2d<f32>;
@group(0) @binding(2) var r_dilated_depth: texture_2d<f32>;
@group(0) @binding(3) var r_previous_interpolation_source: texture_2d<f32>;
@group(0) @binding(4) var r_current_interpolation_source: texture_2d<f32>;
@group(0) @binding(5) var s_LinearClamp: sampler;
@group(0) @binding(6) var<storage, read_write> rw_game_motion_vector_field_x: array<atomic<u32>>;
@group(0) @binding(7) var<storage, read_write> rw_game_motion_vector_field_y: array<atomic<u32>>;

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

fn SamplePreviousBackbuffer(fUv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(r_previous_interpolation_source, s_LinearClamp, fUv, 0.0).xyz;
}

fn SampleCurrentBackbuffer(fUv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(r_current_interpolation_source, s_LinearClamp, fUv, 0.0).xyz;
}

fn UpdateGameMotionVectorField(iPxPos: vec2<i32>, packedVector: vec2<u32>) {
    let index = MaxRenderIndex(iPxPos);
    atomicMax(&rw_game_motion_vector_field_x[index], packedVector.x);
    atomicMax(&rw_game_motion_vector_field_y[index], packedVector.y);
}

fn UpdateGameMotionVectorFieldEx(iPxPos: vec2<i32>, packedVector: vec2<u32>) -> u32 {
    let index = MaxRenderIndex(iPxPos);
    let uPreviousValueX = atomicMax(&rw_game_motion_vector_field_x[index], packedVector.x);
    let uPreviousValueY = atomicMax(&rw_game_motion_vector_field_y[index], packedVector.y);

    let uExistingVectorFieldEntry = max(uPreviousValueX, uPreviousValueY);

    return uExistingVectorFieldEntry;
}

fn getPriorityFactorFromViewSpaceDepth(fViewSpaceDepthInMetersIn: f32) -> u32 {
    let fViewSpaceDepthInMeters = PowNonNegative(fViewSpaceDepthInMetersIn, 0.33);

    let uPriorityFactor = u32(max(0.0, (1.0 - (fViewSpaceDepthInMeters * (1.0 / (1.0 + fViewSpaceDepthInMeters)))) * f32(PRIORITY_HIGH_MAX)));

    return max(1u, uPriorityFactor);
}

// What both halves of computeGameFieldMvs share.
struct GameFieldPixel {
    fUvInScreenSpace: vec2<f32>,
    fGameMotionVector: vec2<f32>,
    fMotionVectorHalf: vec2<f32>,
    fInterpolatedLocationUv: vec2<f32>,
    uHighPriorityFactorPrimary: u32,
}

fn LoadGameFieldPixel(iPxPos: vec2<i32>) -> GameFieldPixel {
    var p: GameFieldPixel;
    p.fUvInScreenSpace = (vec2<f32>(iPxPos) + 0.5) / vec2<f32>(RenderSize());

    let fDepthSample = LoadDilatedDepth(iPxPos);
    p.fGameMotionVector = LoadDilatedMotionVector(iPxPos);
    p.fMotionVectorHalf = p.fGameMotionVector * 0.5;
    p.fInterpolatedLocationUv = p.fUvInScreenSpace + p.fMotionVectorHalf;

    let fViewSpaceDepth = ConvertFromDeviceDepthToViewSpace(fDepthSample);
    p.uHighPriorityFactorPrimary = getPriorityFactorFromViewSpaceDepth(fViewSpaceDepth);
    return p;
}

// Update primary motion vectors.
@compute @workgroup_size(8, 8, 1)
fn cs_primary(@builtin(global_invocation_id) globalId: vec3<u32>) {
    let iPxPos = vec2<i32>(globalId.xy);
    let p = LoadGameFieldPixel(iPxPos);

    let fUvInInterpolationRectStart = vec2<f32>(InterpolationRectBase()) / vec2<f32>(DisplaySize());
    let fUvLetterBoxScale = vec2<f32>(InterpolationRectSize()) / vec2<f32>(DisplaySize());
    let fUvInInterpolationRect = fUvInInterpolationRectStart + p.fUvInScreenSpace * fUvLetterBoxScale;

    // pixel position in current frame + Game Motion Vector -> pixel position in previous frame
    let prevBackbufferCol = SamplePreviousBackbuffer(fUvInInterpolationRect + p.fGameMotionVector * fUvLetterBoxScale);
    let curBackbufferCol = SampleCurrentBackbuffer(fUvInInterpolationRect);
    let prevLuma = 0.001 + RawRGBToLuminance(prevBackbufferCol);
    let currLuma = 0.001 + RawRGBToLuminance(curBackbufferCol);

    let uLowPriorityFactor = u32(round(PowNonNegative(MinDividedByMax(prevLuma, currLuma), 1.0 / 1.0) * f32(PRIORITY_LOW_MAX)))
        * select(0u, 1u, IsUvInside(fUvInInterpolationRect + p.fGameMotionVector * fUvLetterBoxScale));

    let packedVectorPrimary = PackVectorFieldEntries(true, p.uHighPriorityFactorPrimary, uLowPriorityFactor, p.fMotionVectorHalf);

    let bilinearInfo = GetBilinearSamplingData(p.fInterpolatedLocationUv, RenderSize());
    for (var iSampleIndex = 0; iSampleIndex < 4; iSampleIndex++) {
        let iOffset = bilinearInfo.iOffsets[iSampleIndex];
        let iSamplePos = bilinearInfo.iBasePos + iOffset;

        if (IsOnScreen(iSamplePos, RenderSize())) {
            UpdateGameMotionVectorField(iSamplePos, packedVectorPrimary);
        }
    }
}

// Update secondary vectors.
// Main purpose of secondary vectors is to improve quality of inpainted vectors
@compute @workgroup_size(8, 8, 1)
fn cs_secondary(@builtin(global_invocation_id) globalId: vec3<u32>) {
    let iPxPos = vec2<i32>(globalId.xy);
    let p = LoadGameFieldPixel(iPxPos);

    let bWriteSecondaryVectors = length(p.fMotionVectorHalf * vec2<f32>(RenderSize())) > FFX_FRAMEINTERPOLATION_EPSILON;
    if (bWriteSecondaryVectors) {
        var bWriteSecondary = true;
        var uNumPrimaryHits = 0u;
        let fSecondaryStepScale = length(1.0 / vec2<f32>(RenderSize()));
        let fStepMv = normalize(p.fGameMotionVector);
        let fBreakDist = min(length(p.fMotionVectorHalf), length(vec2<f32>(0.5, 0.5)));

        for (var fMvScale = fSecondaryStepScale; fMvScale <= fBreakDist && bWriteSecondary; fMvScale += fSecondaryStepScale) {
            let fSecondaryLocationUv = p.fInterpolatedLocationUv - fStepMv * fMvScale;
            let bilinearInfo = GetBilinearSamplingData(fSecondaryLocationUv, RenderSize());

            // Reverse depth prio for secondary vectors
            let uHighPriorityFactorSecondary = max(1u, PRIORITY_HIGH_MAX - p.uHighPriorityFactorPrimary);

            let fToCenter = NormalizeOrZero(vec2<f32>(0.5, 0.5) - fSecondaryLocationUv);
            let uLowPriorityFactor = u32(max(0.0, dot(fToCenter, fStepMv)) * f32(PRIORITY_LOW_MAX));
            let packedVectorSecondary = PackVectorFieldEntries(false, uHighPriorityFactorSecondary, uLowPriorityFactor, p.fMotionVectorHalf);

            // Only write secondary mvs to single bilinear location
            let iOffset = bilinearInfo.iOffsets[0];
            let iSamplePos = bilinearInfo.iBasePos + iOffset;

            bWriteSecondary = bWriteSecondary && IsOnScreen(iSamplePos, RenderSize());

            if (bWriteSecondary) {
                let uExistingVectorFieldEntry = UpdateGameMotionVectorFieldEx(iSamplePos, packedVectorSecondary);

                uNumPrimaryHits += select(0u, 1u, PackedVectorFieldEntryIsPrimary(uExistingVectorFieldEntry));
                bWriteSecondary = bWriteSecondary && (uNumPrimaryHits <= 3u);
            }
        }
    }
}
