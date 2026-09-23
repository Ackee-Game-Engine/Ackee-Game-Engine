// FSR 3.1 upscaler, WGSL port for Ackee: the shading change pass (the half-size shading change
// from the first mips of the shading change pyramid).
// Ported from ffx_fsr3upscaler_shading_change.h and ffx_fsr3upscaler_shading_change_pass.hlsl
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

@group(0) @binding(1) var r_spd_mips: texture_2d<f32>;
@group(0) @binding(2) var s_LinearClamp: sampler;
@group(0) @binding(3) var rw_shading_change: texture_storage_2d<rgba8unorm, write>;

fn GetSPDMipDimensions(uMipLevel: u32) -> vec2<i32> {
    return vec2<i32>(textureDimensions(r_spd_mips, uMipLevel));
}

fn SampleSPDMipLevel(fUV: vec2<f32>, mipLevel: u32) -> vec2<f32> {
    return textureSampleLevel(r_spd_mips, s_LinearClamp, fUV, f32(mipLevel)).xy;
}

fn StoreShadingChange(iPxPos: vec2<i32>, fShadingChange: f32) {
    if (InBounds(iPxPos, TextureSize(textureDimensions(rw_shading_change)))) {
        textureStore(rw_shading_change, iPxPos, vec4<f32>(fShadingChange, 0.0, 0.0, 0.0));
    }
}

const s_MipLevelsToUse: i32 = 3;

struct ShadingChangeLumaInfo {
    fSamples: array<f32, 3>,
}

fn ComputeShadingChangeLuma(iPxPos: vec2<i32>, fUv: vec2<f32>, iCurrentSize: vec2<i32>) -> ShadingChangeLumaInfo {
    var info: ShadingChangeLumaInfo;

    let fMipUv = ClampUv(fUv, ShadingChangeRenderSize(), GetSPDMipDimensions(0u));

    for (var iMipLevel = iShadingChangeMipStart; iMipLevel < s_MipLevelsToUse; iMipLevel++) {

        let fSample = SampleSPDMipLevel(fMipUv, u32(iMipLevel));

        info.fSamples[iMipLevel] = abs(fSample.x * fSample.y);
    }

    return info;
}

fn ShadingChange(iPxPos: vec2<i32>) {
    if (IsOnScreen(iPxPos, ShadingChangeRenderSize())) {

        let fUv = (vec2<f32>(iPxPos) + 0.5) / vec2<f32>(ShadingChangeRenderSize());
        let fUvJittered = fUv + Jitter() / vec2<f32>(RenderSize());

        var info = ComputeShadingChangeLuma(iPxPos, fUvJittered, ShadingChangeRenderSize());

        let fScale = 1.0 + f32(iShadingChangeMipStart / s_MipLevelsToUse);
        var fShadingChange = 0.0;
        for (var iMipLevel = iShadingChangeMipStart; iMipLevel < s_MipLevelsToUse; iMipLevel++) {
            if (info.fSamples[iMipLevel] > 0.0) {
                fShadingChange = max(fShadingChange, info.fSamples[iMipLevel]) * fScale;
            }
        }

        StoreShadingChange(iPxPos, ffxSaturate(fShadingChange));
    }
}

@compute @workgroup_size(8, 8, 1)
fn cs_shading_change(@builtin(global_invocation_id) id: vec3<u32>) {
    ShadingChange(vec2<i32>(id.xy));
}
