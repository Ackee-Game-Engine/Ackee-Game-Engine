// FSR 3.1 upscaler, WGSL port for Ackee: the luma pyramid pass (SPD over the frame's luma and
// farthest depth: the half-size farthest depth and the scene's average luma and exposure).
// Ported from ffx_fsr3upscaler_luma_pyramid.h and ffx_fsr3upscaler_luma_pyramid_pass.hlsl from
// the AMD FidelityFX SDK v1.1.4. See crates/ackee_upscale/LICENSES.md. The original notice:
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
// #include spd.wgsl

@group(0) @binding(1) var r_current_luma: texture_2d<f32>;
@group(0) @binding(2) var r_farthest_depth: texture_2d<f32>;
// Mip 5 of the SDK's SPD_MIPS (R16G16_FLOAT), which this pass uses only to hand the tiles'
// results to the last workgroup.
@group(0) @binding(3) var<storage, read_write> rw_spd_mip5: array<vec2<f32>>;
@group(0) @binding(4) var rw_farthest_depth_mip1: texture_storage_2d<rgba16float, write>;
// FSR3UPSCALER_FrameInfo, an R32G32B32A32_FLOAT 1x1 texture in the SDK.
@group(0) @binding(5) var<storage, read_write> rw_frame_info: vec4<f32>;

fn LoadCurrentLuma(iPxPos: vec2<i32>) -> f32 {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_current_luma)))) {
        return textureLoad(r_current_luma, iPxPos, 0).x;
    }
    return 0.0;
}

fn LoadFarthestDepth(iPxPos: vec2<i32>) -> f32 {
    if (InBounds(iPxPos, TextureSize(textureDimensions(r_farthest_depth)))) {
        return textureLoad(r_farthest_depth, iPxPos, 0).x;
    }
    return 0.0;
}

fn RWLoadPyramid5(iPxPos: vec2<i32>) -> vec2<f32> {
    let size = vec2<i32>(cb.uSpdMip5Size);
    if (InBounds(iPxPos, size)) {
        return rw_spd_mip5[iPxPos.y * size.x + iPxPos.x];
    }
    return vec2<f32>(0.0);
}

fn StorePyramid5(iPxPos: vec2<i32>, outValue: vec2<f32>) {
    let size = vec2<i32>(cb.uSpdMip5Size);
    if (InBounds(iPxPos, size)) {
        rw_spd_mip5[iPxPos.y * size.x + iPxPos.x] = QuantizeF16x2(outValue);
    }
}

fn StoreFarthestDepthMip1(iPxPos: vec2<i32>, fDepth: f32) {
    if (InBounds(iPxPos, TextureSize(textureDimensions(rw_farthest_depth_mip1)))) {
        textureStore(rw_farthest_depth_mip1, iPxPos, vec4<f32>(fDepth, 0.0, 0.0, 0.0));
    }
}

fn LoadFrameInfo() -> vec4<f32> {
    // The SDK clears the frame info to (-1, 1, 0, 0) on a reset.
    if (cb.uReset != 0u) {
        return vec4<f32>(-1.0, 1.0, 0.0, 0.0);
    }
    return rw_frame_info;
}

fn StoreFrameInfo(fInfo: vec4<f32>) {
    rw_frame_info = fInfo;
}

const LOG_LUMA: i32 = 0;
const LUMA: i32 = 1;
const DEPTH_IN_METERS: i32 = 2;

fn SpdLoadSourceImage(iPxPos: vec2<i32>, slice: u32) -> vec4<f32> {
    // We assume linear data. if non-linear input (sRGB, ...),
    // then we should convert to linear first and back to sRGB on output.
    let iPxSamplePos = ClampLoad(iPxPos, vec2<i32>(0, 0), RenderSize());

    let fLuma = LoadCurrentLuma(iPxSamplePos);
    // max(EPSILON, log(0)) is EPSILON; WGSL leaves log(0) to the implementation.
    var fLogLuma = FSR3UPSCALER_EPSILON;
    if (fLuma > 0.0) {
        fLogLuma = max(FSR3UPSCALER_EPSILON, log(fLuma));
    }
    let fFarthestDepthInMeters = LoadFarthestDepth(iPxSamplePos);

    var fOutput = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    fOutput[LOG_LUMA] = fLogLuma;
    fOutput[LUMA] = fLuma;
    fOutput[DEPTH_IN_METERS] = fFarthestDepthInMeters;

    return fOutput;
}

fn SpdLoad(tex: vec2<i32>, slice: u32) -> vec4<f32> {
    return vec4<f32>(RWLoadPyramid5(tex), 0.0, 0.0);
}

fn SpdReduce4(v0: vec4<f32>, v1: vec4<f32>, v2: vec4<f32>, v3: vec4<f32>) -> vec4<f32> {
    return (v0 + v1 + v2 + v3) * 0.25;
}

fn SpdStore(pix: vec2<i32>, outValue: vec4<f32>, index: u32, slice: u32) {
    if (index == 5u) {
        StorePyramid5(pix, outValue.xy);
    } else if (index == 0u) {
        StoreFarthestDepthMip1(pix, outValue[DEPTH_IN_METERS]);
    }

    if (index == MipCount() - 1u) { // accumulate on 1x1 level

        if (all(pix == vec2<i32>(0, 0))) {
            var frameInfo = LoadFrameInfo();
            let fSceneAvgLuma = outValue[LUMA];
            let fPrevLogLuma = frameInfo[FRAME_INFO_LOG_LUMA];
            var fLogLuma = outValue[LOG_LUMA];

            if (fPrevLogLuma < resetAutoExposureAverageSmoothing) { // Compare Lavg, so small or negative values
                fLogLuma = fPrevLogLuma + (fLogLuma - fPrevLogLuma) * (1.0 - exp(-DeltaTime()));
                fLogLuma = max(0.0, fLogLuma);
            }

            frameInfo[FRAME_INFO_EXPOSURE] = ComputeAutoExposureFromLavg(fLogLuma);
            frameInfo[FRAME_INFO_LOG_LUMA] = fLogLuma;
            frameInfo[FRAME_INFO_SCENE_AVERAGE_LUMA] = fSceneAvgLuma;

            StoreFrameInfo(frameInfo);
        }
    }
}

// Every 64x64 tile of the frame, mips 0 to 5.
@compute @workgroup_size(256, 1, 1)
fn cs_luma_pyramid(@builtin(workgroup_id) workGroupId: vec3<u32>, @builtin(local_invocation_index) localThreadIndex: u32) {
    SpdDownsampleTiles(workGroupId.xy + WorkGroupOffset(), localThreadIndex, MipCount(), workGroupId.z);
}

// The last workgroup's part, from mip 5 to the 1x1 level: one workgroup, dispatched after the
// tiles when the pyramid has more than six levels.
@compute @workgroup_size(256, 1, 1)
fn cs_luma_pyramid_last(@builtin(local_invocation_index) localThreadIndex: u32) {
    SpdDownsampleLastWorkgroup(localThreadIndex, MipCount(), 0u);
}
