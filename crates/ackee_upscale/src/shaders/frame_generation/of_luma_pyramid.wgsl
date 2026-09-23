// FSR 3 frame generation, WGSL port for Ackee: the optical flow's luma pyramid (SPD from level 0
// to levels 1 to 6). Ported from ffx_opticalflow_compute_luminance_pyramid.h and
// ffx_opticalflow_compute_luminance_pyramid_pass.hlsl from the AMD FidelityFX SDK v1.1.4, with
// SPD's workgroup-memory path (spd.wgsl, shared with the upscaler's port). See
// crates/ackee_upscale/LICENSES.md.
//
// Differences: the levels are bytes in one buffer rather than R8_UINT textures, so a store ORs
// its byte into a word the host zeroed before the pass. SPD's float result is converted to the
// level's integer as the SDK's store converts it (truncated). The original notice:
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
// #include spd.wgsl

// The current frame's luma pyramid: level 0 is read, levels 1 to 6 are written.
@group(0) @binding(1) var<storage, read_write> rw_optical_flow_input: array<atomic<u32>>;

fn LoadRwOpticalFlowInput(iPxPos: vec2<i32>) -> u32 {
    if (InBounds(iPxPos, LumaLevelSize(0u))) {
        return (atomicLoad(&rw_optical_flow_input[LumaWordIndex(0u, iPxPos)]) >> LumaByteShift(iPxPos)) & 0xffu;
    }
    return 0u;
}

// rw_optical_flow_input_level_N[iPxPos] = value: level index + 1.
fn SPD_SetMipmap(iPxPos: vec2<i32>, index: u32, value: f32) {
    if (index > 5u) {
        return;
    }
    let level = index + 1u;
    if (InBounds(iPxPos, LumaLevelSize(level))) {
        let luma = min(u32(max(value, 0.0)), 255u);
        atomicOr(&rw_optical_flow_input[LumaWordIndex(level, iPxPos)], luma << LumaByteShift(iPxPos));
    }
}

fn SpdLoadSourceImage(tex: vec2<i32>, slice: u32) -> vec4<f32> {
    let luma = f32(LoadRwOpticalFlowInput(tex));
    return vec4<f32>(luma, 0.0, 0.0, 0.0);
}

fn SpdLoad(tex: vec2<i32>, slice: u32) -> vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, 0.0);
}

fn SpdStore(pix: vec2<i32>, outValue: vec4<f32>, index: u32, slice: u32) {
    SPD_SetMipmap(pix, index, outValue.r);
}

fn SpdReduce4(v0: vec4<f32>, v1: vec4<f32>, v2: vec4<f32>, v3: vec4<f32>) -> vec4<f32> {
    return (v0 + v1 + v2 + v3) * 0.25;
}

// SpdDownsample(groupId, localIndex, 6 mips, ...): six mips never reach SPD's last workgroup.
@compute @workgroup_size(256, 1, 1)
fn cs_luma_pyramid(@builtin(workgroup_id) groupId: vec3<u32>, @builtin(local_invocation_index) localIndex: u32) {
    SpdDownsampleTiles(groupId.xy, localIndex, 6u, 0u);
}
