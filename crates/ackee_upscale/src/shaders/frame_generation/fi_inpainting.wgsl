// FSR 3 frame generation, WGSL port for Ackee: the inpainting pass (the pixels the interpolation
// could not fill, filled from the nearest valid colour in the pyramid), and the UI laid over the
// result. Ported from ffx_frameinterpolation_inpainting.h and
// ffx_frameinterpolation_inpainting_pass.hlsl from the AMD FidelityFX SDK v1.1.4, and the
// premultiplied UI composition of the SDK's frame interpolation swapchain
// (FrameInterpolationSwapchainUiComposition.hlsl, FFX_UI_PREMUL). See
// crates/ackee_upscale/LICENSES.md.
//
// Differences:
// - The interpolated colour is read from the port's intermediate texture and the result written
//   to the output (the SDK reads and writes the output in place). A pixel that needs nothing is
//   copied as the SDK leaves it.
// - When no mip of the pyramid has a valid sample (a frame that is all holes) the SDK's
//   inpainting colour is 0/0, a NaN; here it is black.
// - The HUD-less mode (the SDK's second back buffer with the UI drawn in, from which it restores
//   the UI's pixels) is not ported: the UI comes as a premultiplied texture of its own, composited
//   as the SDK's swapchain composites its UI texture: (1 - a) * colour + ui.rgb.
// - The debug tear lines and reset indicators are not ported.
// FI_OUTPUT_FORMAT is replaced with the output's storage format when the module is built. The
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

@group(0) @binding(1) var<storage, read> r_inpainting_pyramid: array<vec2<u32>>;
// The interpolation pass's colour and inpainting weight.
@group(0) @binding(2) var r_output: texture_2d<f32>;
// The UI, premultiplied (a 1x1 transparent texture when there is none).
@group(0) @binding(3) var r_ui: texture_2d<f32>;
@group(0) @binding(4) var rw_output: texture_storage_2d<FI_OUTPUT_FORMAT, write>;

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

fn RWLoadFrameinterpolationOutput(iPxPos: vec2<i32>) -> vec4<f32> {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_output)))) {
        return textureLoad(r_output, iPxPos, 0);
    }
    return vec4<f32>(0.0);
}

fn LoadUi(iPxPos: vec2<i32>) -> vec4<f32> {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_ui)))) {
        return textureLoad(r_ui, iPxPos, 0);
    }
    return vec4<f32>(0.0);
}

fn ComputeInpaintingLevel(fUv: vec2<f32>, iMipLevel: i32, iTexSize: vec2<i32>) -> vec4<f32> {
    let bilinearInfo = GetBilinearSamplingData(fUv, iTexSize);

    var fColor = vec4<f32>(0.0, 0.0, 0.0, 0.0);

    for (var iSampleIndex = 0; iSampleIndex < 4; iSampleIndex++) {
        let iOffset = bilinearInfo.iOffsets[iSampleIndex];
        let iSamplePos = bilinearInfo.iBasePos + iOffset;

        if (IsOnScreen(iSamplePos, iTexSize)) {
            let fSample = LoadInpaintingPyramid(iMipLevel, iSamplePos);

            let fWeight = bilinearInfo.fWeights[iSampleIndex] * select(0.0, 1.0, fSample.w > 0.0);

            fColor += vec4<f32>(fSample.rgb * fWeight, fWeight);
        }
    }

    return fColor;
}

fn ComputeInpainting(iPxPos: vec2<i32>) -> vec3<f32> {
    let fUv = (vec2<f32>(iPxPos) + 0.5) / vec2<f32>(DisplaySize());

    var fColor = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    var iTexSize = DisplaySize();

    for (var iMipLevel = 0; iMipLevel < 10; iMipLevel++) {
        iTexSize /= vec2<i32>(2);

        let fMipColor = ComputeInpaintingLevel(fUv, iMipLevel, iTexSize);

        if (fMipColor.w > 0.0) {
            let fNormalizedMipColor = fMipColor.rgb / fMipColor.w;
            let fMipWeight = pow(1.0 - f32(iMipLevel) / 10.0, 3.0) * fMipColor.w;

            fColor += vec4<f32>(fNormalizedMipColor, 1.0) * fMipWeight;
        }
    }

    // D3D's 0/0 here is a NaN (see the header).
    if (fColor.w > 0.0) {
        return fColor.rgb / fColor.w;
    }
    return vec3<f32>(0.0);
}

@compute @workgroup_size(8, 8, 1)
fn cs_inpainting(@builtin(global_invocation_id) globalId: vec3<u32>) {
    let iPxPos = vec2<i32>(globalId.xy);
    if (!InBounds(iPxPos, DisplaySize())) {
        return;
    }

    var bWriteColor = false;
    var fInterpolatedColor = RWLoadFrameinterpolationOutput(iPxPos);

    let fInPaintingWeight = fInterpolatedColor.w;
    if (fInPaintingWeight > FFX_FRAMEINTERPOLATION_EPSILON) {
        fInterpolatedColor = vec4<f32>(mix(fInterpolatedColor.rgb, ComputeInpainting(iPxPos) * select(0.0, 1.0, DisplaySize().x > 0), fInPaintingWeight), fInterpolatedColor.w);
        bWriteColor = true;
    }

    var result = fInterpolatedColor;
    if (bWriteColor) {
        result = vec4<f32>(fInterpolatedColor.rgb, 1.0);
    }

    // The UI, over the generated frame (the swapchain's premultiplied composition).
    if (cbFI.uUiComposite != 0u) {
        let guiColor = LoadUi(iPxPos);
        result = vec4<f32>((1.0 - guiColor.a) * result.rgb + guiColor.rgb, 1.0);
    }

    textureStore(rw_output, iPxPos, result);
}
