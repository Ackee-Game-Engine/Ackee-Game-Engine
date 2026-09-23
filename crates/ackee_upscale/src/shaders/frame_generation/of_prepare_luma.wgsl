// FSR 3 frame generation, WGSL port for Ackee: the optical flow's prepare luma pass (the frame's
// perceived luma, 8 bits a pixel, level 0 of the luma pyramid). Ported from
// ffx_opticalflow_prepare_luma.h and ffx_opticalflow_prepare_luma_pass.hlsl from the AMD
// FidelityFX SDK v1.1.4. See crates/ackee_upscale/LICENSES.md.
//
// Differences: the SDK's threads each convert a 2x2 block and store four R8_UINT texels; here a
// thread converts the four pixels of one buffer word (a row of four), so the word is written
// whole. The value each pixel gets is the same. The conversion to R8_UINT, which D3D clamps, is
// clamped. The original notice:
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
// #include of_common.wgsl

@group(0) @binding(1) var r_input_color: texture_2d<f32>;
// The current frame's luma pyramid; this pass writes level 0.
@group(0) @binding(2) var<storage, read_write> rw_optical_flow_input: array<u32>;

fn LoadInputColor(iPxHistory: vec2<i32>) -> vec4<f32> {
    if (InBounds(iPxHistory, TextureSize(textureDimensions(r_input_color)))) {
        return textureLoad(r_input_color, iPxHistory, 0);
    }
    return vec4<f32>(0.0);
}

fn LuminanceToPerceivedLuminance(fLuminance: f32) -> f32 {
    var fPercievedLuminance = 0.0;
    if (fLuminance <= 216.0 / 24389.0) {
        fPercievedLuminance = fLuminance * (24389.0 / 27.0);
    } else {
        fPercievedLuminance = pow(fLuminance, 1.0 / 3.0) * 116.0 - 16.0;
    }

    return fPercievedLuminance * 0.01;
}

fn LinearLdrToLuminance(linearRec709RGB: vec3<f32>) -> f32 {
    return 0.2126 * linearRec709RGB.x + 0.7152 * linearRec709RGB.y + 0.0722 * linearRec709RGB.z;
}

fn LinearRec2020ToLuminance(linearRec2020RGB: vec3<f32>) -> f32 {
    return 0.2627 * linearRec2020RGB.x + 0.678 * linearRec2020RGB.y + 0.0593 * linearRec2020RGB.z;
}

fn PQCorrectedHdrToLuminance(pq: vec3<f32>, maxLuminance: f32) -> f32 {
    return LinearRec2020ToLuminance(ffxLinearFromPQ(pq) * (10000.0 / maxLuminance));
}

fn ffxscRGBToLinear(value: vec3<f32>, minLuminance: f32, maxLuminance: f32) -> vec3<f32> {
    let p = value - vec3<f32>(minLuminance / 80.0);
    return p / vec3<f32>((maxLuminance - minLuminance) / 80.0);
}

fn SCRGBCorrectedHdrToLuminance(scRGB: vec3<f32>, minLuminance: f32, maxLuminance: f32) -> f32 {
    return LinearLdrToLuminance(ffxscRGBToLinear(scRGB, minLuminance, maxLuminance));
}

fn PrepareLumaPixel(iPxHrPos: vec2<i32>) -> u32 {
    var fY = 0.0;

    let inputColor = LoadInputColor(iPxHrPos).rgb;

    let backbufferTransferFunction = BackbufferTransferFunction();
    if (backbufferTransferFunction == 0u) {
        fY = LinearLdrToLuminance(inputColor);
    } else if (backbufferTransferFunction == 1u) {
        fY = PQCorrectedHdrToLuminance(inputColor, MinMaxLuminance()[1]);
        fY = LuminanceToPerceivedLuminance(fY);
    } else if (backbufferTransferFunction == 2u) {
        fY = SCRGBCorrectedHdrToLuminance(inputColor, MinMaxLuminance()[0], MinMaxLuminance()[1]);
        fY = LuminanceToPerceivedLuminance(fY);
    }

    // FfxUInt32(fY * 255) stored to R8_UINT: negative values convert to 0, and the store clamps.
    return u32(clamp(fY * 255.0, 0.0, 255.0));
}

@compute @workgroup_size(16, 16, 1)
fn cs_prepare_luma(@builtin(global_invocation_id) globalId: vec3<u32>) {
    let level = cbOF.uLumaLevels[0];
    let iWordPos = vec2<i32>(globalId.xy);
    if (!InBounds(iWordPos, vec2<i32>(i32(level.w), i32(level.y)))) {
        return;
    }
    var word = 0u;
    for (var i = 0; i < 4; i++) {
        let pos = vec2<i32>(iWordPos.x * 4 + i, iWordPos.y);
        if (pos.x < i32(level.x)) {
            word |= PrepareLumaPixel(pos) << (8u * u32(i));
        }
    }
    rw_optical_flow_input[LumaWordIndex(0u, vec2<i32>(iWordPos.x * 4, iWordPos.y))] = word;
}
