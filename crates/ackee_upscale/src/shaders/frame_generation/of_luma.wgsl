// FSR 3 frame generation, WGSL port for Ackee: the optical flow's luma loads and scene change
// test, for the passes that read both frames' luma (search and scale). The including pass
// declares r_optical_flow_input, r_optical_flow_previous_input and rw_optical_flow_scd_output.
// Ported from ffx_opticalflow_callbacks_hlsl.h from the AMD FidelityFX SDK v1.1.4. See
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

fn LoadOpticalFlowInput(iPxPos: vec2<i32>) -> u32 {
    let level = OpticalFlowPyramidLevel();
    if (InBounds(iPxPos, LumaLevelSize(level))) {
        return (r_optical_flow_input[LumaWordIndex(level, iPxPos)] >> LumaByteShift(iPxPos)) & 0xffu;
    }
    return 0u;
}

fn LoadOpticalFlowPreviousInput(iPxPos: vec2<i32>) -> u32 {
    let level = OpticalFlowPyramidLevel();
    if (InBounds(iPxPos, LumaLevelSize(level))) {
        return (r_optical_flow_previous_input[LumaWordIndex(level, iPxPos)] >> LumaByteShift(iPxPos)) & 0xffu;
    }
    return 0u;
}

fn IsSceneChanged() -> bool {
    if (FrameIndex() <= 5u) {
        return true;
    }
    return (rw_optical_flow_scd_output[SCD_OUTPUT_HISTORY_BITS_SLOT] & 0xfu) != 0u;
}

fn LoadFirstImagePackedLuma(iPxPos: vec2<i32>) -> u32 {
    let lumaTextureWidth = DisplaySize().x >> OpticalFlowPyramidLevel();
    let lumaTextureHeight = DisplaySize().y >> OpticalFlowPyramidLevel();

    let adjustedPos = vec2<i32>(
        ffxClamp(iPxPos.x, 0, lumaTextureWidth - 4),
        ffxClamp(iPxPos.y, 0, lumaTextureHeight - 1));

    let luma0 = LoadOpticalFlowInput(adjustedPos + vec2<i32>(0, 0));
    let luma1 = LoadOpticalFlowInput(adjustedPos + vec2<i32>(1, 0));
    let luma2 = LoadOpticalFlowInput(adjustedPos + vec2<i32>(2, 0));
    let luma3 = LoadOpticalFlowInput(adjustedPos + vec2<i32>(3, 0));

    return GetPackedLuma(lumaTextureWidth, iPxPos.x, luma0, luma1, luma2, luma3);
}

fn LoadSecondImagePackedLuma(iPxPos: vec2<i32>) -> u32 {
    let lumaTextureWidth = DisplaySize().x >> OpticalFlowPyramidLevel();
    let lumaTextureHeight = DisplaySize().y >> OpticalFlowPyramidLevel();

    let adjustedPos = vec2<i32>(
        ffxClamp(iPxPos.x, 0, lumaTextureWidth - 4),
        ffxClamp(iPxPos.y, 0, lumaTextureHeight - 1));

    let luma0 = LoadOpticalFlowPreviousInput(adjustedPos + vec2<i32>(0, 0));
    let luma1 = LoadOpticalFlowPreviousInput(adjustedPos + vec2<i32>(1, 0));
    let luma2 = LoadOpticalFlowPreviousInput(adjustedPos + vec2<i32>(2, 0));
    let luma3 = LoadOpticalFlowPreviousInput(adjustedPos + vec2<i32>(3, 0));

    return GetPackedLuma(lumaTextureWidth, iPxPos.x, luma0, luma1, luma2, luma3);
}
