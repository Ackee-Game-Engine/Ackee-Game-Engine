// FSR 3 frame generation, WGSL port for Ackee: the optical flow's filter pass (each vector
// replaced by the one of its 3x3 neighbourhood closest to all the others). Ported from
// ffx_opticalflow_filter_optical_flow_v5.h and ffx_opticalflow_filter_optical_flow_pass_v5.hlsl
// from the AMD FidelityFX SDK v1.1.4. See crates/ackee_upscale/LICENSES.md.
//
// Differences: the vectors are storage buffers rather than R16G16_SINT textures, and the loads
// and stores are bounds-checked (zero outside the level, as D3D reads). The original notice:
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

// The search's result at this level.
@group(0) @binding(1) var<storage, read> r_optical_flow_previous: array<vec2<i32>>;
// The filtered vectors: this level of the other set, or the optical flow's output at level 0
// (which has level 0's layout).
@group(0) @binding(2) var<storage, read_write> rw_optical_flow: array<vec2<i32>>;

fn LoadPreviousOpticalFlow(iPxPos: vec2<i32>) -> vec2<i32> {
    let level = OpticalFlowPyramidLevel();
    if (InBounds(iPxPos, FlowLevelSize(level))) {
        return r_optical_flow_previous[FlowIndex(level, iPxPos)];
    }
    return vec2<i32>(0);
}

fn StoreOpticalFlow(iPxPos: vec2<i32>, motionVector: vec2<i32>) {
    let level = OpticalFlowPyramidLevel();
    if (InBounds(iPxPos, FlowLevelSize(level))) {
        rw_optical_flow[FlowIndex(level, iPxPos)] = motionVector;
    }
}

@compute @workgroup_size(16, 4, 1)
fn cs_filter(@builtin(global_invocation_id) globalId: vec3<u32>) {
    let iGlobalId = vec2<i32>(globalId.xy);

    var tmpMV: array<vec2<i32>, 9>;
    var idx = 0;
    for (var xx = -1; xx < 2; xx++) {
        for (var yy = -1; yy < 2; yy++) {
            tmpMV[idx] = LoadPreviousOpticalFlow(iGlobalId + vec2<i32>(xx, yy));
            idx++;
        }
    }

    var ret = 0xFFFFFFFFu;
    for (var i = 0; i < 9; i++) {
        var tmp = 0u;
        for (var j = 0; j < 9; j++) {
            let delta = tmpMV[i] - tmpMV[j];
            // int * int wraps as in HLSL; int + uint is uint arithmetic.
            tmp = bitcast<u32>(delta.x * delta.x) + (bitcast<u32>(delta.y * delta.y) + tmp);
        }

        ret = min((tmp << 4u) | u32(i), ret);
    }

    let minIdx = ret & 0xFu;

    StoreOpticalFlow(iGlobalId, tmpMV[minIdx]);
}
