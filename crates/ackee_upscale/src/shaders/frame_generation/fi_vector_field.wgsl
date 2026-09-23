// FSR 3 frame generation, WGSL port for Ackee: reading the game vector field, with the holes
// filled from the inpainting pyramid. The including pass declares r_game_motion_vector_field
// and r_inpainting_pyramid. Ported from ffx_frameinterpolation_common.h and the loads of
// ffx_frameinterpolation_callbacks_hlsl.h from the AMD FidelityFX SDK v1.1.4. See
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

// The SDK's GameMotionVectorFieldX and Y (R32_UINT) interleaved in one buffer: X at 2i, Y at
// 2i + 1.
fn LoadGameFieldMv(iPxSample: vec2<i32>) -> vec2<u32> {
    if (InBounds(iPxSample, GetMaxRenderSize())) {
        let index = 2u * MaxRenderIndex(iPxSample);
        return vec2<u32>(r_game_motion_vector_field[index], r_game_motion_vector_field[index + 1u]);
    }
    return vec2<u32>(0u);
}

// r_inpainting_pyramid.mips[mipLevel][iPxInput], zero outside the mip or the chain.
fn LoadInpaintingPyramid(mipLevel: i32, iPxInput: vec2<i32>) -> vec4<f32> {
    if (mipLevel < 0 || mipLevel >= 13) {
        return vec4<f32>(0.0);
    }
    let mip = cbFI.uPyramidMips[mipLevel];
    if (InBounds(iPxInput, vec2<i32>(mip.xy))) {
        return UnpackF16x4(r_inpainting_pyramid[mip.z + u32(iPxInput.y) * mip.x + u32(iPxInput.x)]);
    }
    return vec4<f32>(0.0);
}

fn ComputeMvInpaintingLevel(fUv: vec2<f32>, iMipLevel: i32, iTexSize: vec2<i32>) -> vec4<f32> {
    let bilinearInfo = GetBilinearSamplingData(fUv, iTexSize);

    var fSum = 0.0;
    var fColor = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    fColor.z = 0.0;

    let fMaxPriorityFactor = 1.0;

    for (var iSampleIndex = 0; iSampleIndex < 4; iSampleIndex++) {
        let iOffset = bilinearInfo.iOffsets[iSampleIndex];
        let iSamplePos = bilinearInfo.iBasePos + iOffset;

        if (IsOnScreen(iSamplePos, iTexSize)) {
            let fSample = LoadInpaintingPyramid(iMipLevel, iSamplePos);

            let fPriorityFactor = fSample.z;
            let fValidMvFactor = select(0.0, 1.0, fSample.z > 0.0);
            let fSampleWeight = bilinearInfo.fWeights[iSampleIndex] * fValidMvFactor * fPriorityFactor;

            fSum += fSampleWeight;
            fColor += fSample * fSampleWeight;
        }
    }

    fColor /= select(1.0, fSum, fSum > 0.0);

    return fColor;
}

fn LoadInpaintedGameFieldMv(fUv: vec2<f32>) -> VectorFieldEntry {
    let iPxSample = vec2<i32>(fUv * vec2<f32>(RenderSize()));
    let packedGameFieldMv = LoadGameFieldMv(iPxSample);
    var vfElement = UnpackVectorFieldEntries(packedGameFieldMv);

    if (!vfElement.bValid) {
        var iTexSize = RenderSize();

        var fInPaintedVector = vec4<f32>(0.0, 0.0, 0.0, 0.0);
        for (var iMipLevel = 0; iMipLevel < 11 && (fInPaintedVector.w == 0.0); iMipLevel++) {
            iTexSize /= vec2<i32>(2);

            fInPaintedVector = ComputeMvInpaintingLevel(fUv, iMipLevel, iTexSize);
        }

        vfElement.fMotionVector = fInPaintedVector.xy;
        vfElement.uHighPriorityFactor = fInPaintedVector.z;
        vfElement.uLowPriorityFactor = fInPaintedVector.w;
        vfElement.bInPainted = true;
    }

    vfElement.bNegOutside = !IsUvInside(fUv - vfElement.fMotionVector);
    vfElement.bPosOutside = !IsUvInside(fUv + vfElement.fMotionVector);
    vfElement.fVelocity = length(vfElement.fMotionVector);
    return vfElement;
}
