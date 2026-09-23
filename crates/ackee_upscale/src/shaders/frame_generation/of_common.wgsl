// FSR 3 frame generation, WGSL port for Ackee: the optical flow's constants and the helpers its
// passes share. Ported from ffx_opticalflow_callbacks_hlsl.h (the constant buffer, its getters
// and the luma loads) and ffx_opticalflow_common.h from the AMD FidelityFX SDK v1.1.4, on the
// path the SDK compiles for GPUs without accelerated msad4 (FFX_OPTICALFLOW_USE_MSAD4_INSTRUCTION
// off, so no max(1, luma) on the loads). See crates/ackee_upscale/LICENSES.md and
// src/frame_generation/mod.rs for what differs from the HLSL and why. The original notice:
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

// ---------------------------------------------------------------------------------------------
// cbOF, followed by the port's tables of where each pyramid level lives in its buffer. The
// layout matches `OpticalFlowConstants` in src/frame_generation/constants.rs.
// ---------------------------------------------------------------------------------------------

struct OpticalFlowConstants {
    iInputLumaResolution: vec2<i32>,
    uOpticalFlowPyramidLevel: u32,
    uOpticalFlowPyramidLevelCount: u32,
    iFrameIndex: u32,
    backbufferTransferFunction: u32,
    minMaxLuminance: vec2<f32>,
    // The SDK keeps each luma level in an R8_UINT texture; the port keeps them in one buffer per
    // frame, four pixels to a word. Per level: width, height, first word, words per row.
    uLumaLevels: array<vec4<u32>, 7>,
    // The SDK keeps each level's vectors in an R16G16_SINT texture; the port keeps them in one
    // buffer per set of levels. Per level: width, height, first vector, 0.
    uFlowLevels: array<vec4<u32>, 7>,
}

@group(0) @binding(0) var<uniform> cbOF: OpticalFlowConstants;

fn DisplaySize() -> vec2<i32> {
    return cbOF.iInputLumaResolution;
}

fn FrameIndex() -> u32 {
    return cbOF.iFrameIndex;
}

fn BackbufferTransferFunction() -> u32 {
    return cbOF.backbufferTransferFunction;
}

fn MinMaxLuminance() -> vec2<f32> {
    return cbOF.minMaxLuminance;
}

fn CrossedSceneChangeThreshold(sceneChangeValue: f32) -> bool {
    return sceneChangeValue > 0.45;
}

fn OpticalFlowPyramidLevel() -> u32 {
    return cbOF.uOpticalFlowPyramidLevel;
}

fn OpticalFlowPyramidLevelCount() -> u32 {
    return cbOF.uOpticalFlowPyramidLevelCount;
}

// ---------------------------------------------------------------------------------------------
// ffx_opticalflow_common.h
// ---------------------------------------------------------------------------------------------

const SCD_OUTPUT_SCENE_CHANGE_SLOT: u32 = 0u;
const SCD_OUTPUT_HISTORY_BITS_SLOT: u32 = 1u;
const SCD_OUTPUT_COMPLETED_WORKGROUPS_SLOT: u32 = 2u;
// The SDK's OpticalFlowSCDTemp (three R32_UINT texels) follows the output in the same buffer.
const SCD_TEMP_SLOT: u32 = 3u;

fn ffxClamp(x: i32, a: i32, b: i32) -> i32 {
    return max(a, min(b, x));
}

fn GetPackedLuma(width: i32, x: i32, luma0: u32, luma1: u32, luma2: u32, luma3: u32) -> u32 {
    var packedLuma = luma0 | (luma1 << 8u) | (luma2 << 16u) | (luma3 << 24u);

    if (x < 0) {
        let outOfScreenFiller = packedLuma & 0xffu;
        if (x <= -1) {
            packedLuma = (packedLuma << 8u) | outOfScreenFiller;
        }
        if (x <= -2) {
            packedLuma = (packedLuma << 8u) | outOfScreenFiller;
        }
        if (x <= -3) {
            packedLuma = (packedLuma << 8u) | outOfScreenFiller;
        }
    } else if (x > width - 4) {
        let outOfScreenFiller = packedLuma & 0xff000000u;
        if (x >= width - 3) {
            packedLuma = (packedLuma >> 8u) | outOfScreenFiller;
        }
        if (x >= width - 2) {
            packedLuma = (packedLuma >> 8u) | outOfScreenFiller;
        }
        if (x >= width - 1) {
            packedLuma = (packedLuma >> 8u) | outOfScreenFiller;
        }
    }
    return packedLuma;
}

fn AbsDiff8(a: u32, b: u32, shift: u32) -> u32 {
    let x = i32((a >> shift) & 0xffu);
    let y = i32((b >> shift) & 0xffu);
    return u32(abs(x - y));
}

fn Sad(a: u32, b: u32) -> u32 {
    return AbsDiff8(a, b, 0u) + AbsDiff8(a, b, 8u) + AbsDiff8(a, b, 16u) + AbsDiff8(a, b, 24u);
}

fn QSad(a0In: u32, a1In: u32, b: u32) -> vec4<u32> {
    var a0 = a0In;
    var a1 = a1In;
    var sad: vec4<u32>;
    sad.x = Sad(a0, b);

    a0 = (a0 >> 8u) | ((a1 & 0xffu) << 24u);
    a1 = a1 >> 8u;
    sad.y = Sad(a0, b);

    a0 = (a0 >> 8u) | ((a1 & 0xffu) << 24u);
    a1 = a1 >> 8u;
    sad.z = Sad(a0, b);

    a0 = (a0 >> 8u) | ((a1 & 0xffu) << 24u);
    sad.w = Sad(a0, b);
    return sad;
}

// ---------------------------------------------------------------------------------------------
// Port helpers: where a luma pixel or a vector lives in its buffer.
// ---------------------------------------------------------------------------------------------

fn LumaLevelSize(level: u32) -> vec2<i32> {
    return vec2<i32>(cbOF.uLumaLevels[level].xy);
}

fn LumaWordIndex(level: u32, iPxPos: vec2<i32>) -> u32 {
    let info = cbOF.uLumaLevels[level];
    return info.z + u32(iPxPos.y) * info.w + (u32(iPxPos.x) >> 2u);
}

fn LumaByteShift(iPxPos: vec2<i32>) -> u32 {
    return 8u * (u32(iPxPos.x) & 3u);
}

fn FlowLevelSize(level: u32) -> vec2<i32> {
    return vec2<i32>(cbOF.uFlowLevels[level].xy);
}

fn FlowIndex(level: u32, iPxPos: vec2<i32>) -> u32 {
    let info = cbOF.uFlowLevels[level];
    return info.z + u32(iPxPos.y) * info.x + u32(iPxPos.x);
}
