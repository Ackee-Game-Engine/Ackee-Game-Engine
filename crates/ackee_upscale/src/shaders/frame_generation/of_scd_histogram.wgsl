// FSR 3 frame generation, WGSL port for Ackee: the optical flow's scene change detection
// histograms (a 256-bin luma histogram for each of 3x3 regions of the frame). Ported from
// ffx_opticalflow_generate_scd_histogram.h and ffx_opticalflow_generate_scd_histogram_pass.hlsl
// from the AMD FidelityFX SDK v1.1.4. See crates/ackee_upscale/LICENSES.md.
//
// Differences: the histogram is a storage buffer rather than an R32_UINT texture, and the loads
// are bounds-checked (zero outside the frame, as D3D reads). The original notice:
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

// The current frame's luma pyramid (level 0 is read).
@group(0) @binding(1) var<storage, read> r_optical_flow_input: array<u32>;
@group(0) @binding(2) var<storage, read_write> rw_optical_flow_scd_histogram: array<atomic<u32>>;

fn LoadOpticalFlowInput(iPxPos: vec2<i32>) -> u32 {
    if (InBounds(iPxPos, LumaLevelSize(0u))) {
        return (r_optical_flow_input[LumaWordIndex(0u, iPxPos)] >> LumaByteShift(iPxPos)) & 0xffu;
    }
    return 0u;
}

fn AtomicIncrementSCDHistogram(iIndex: i32, valueToAdd: u32) {
    atomicAdd(&rw_optical_flow_scd_histogram[iIndex], valueToAdd);
}

const LBASE: u32 = 10u;
const HistogramsPerDim: u32 = 3u;

var<workgroup> scdBuffer: array<atomic<u32>, 2560>; // 256 * LBASE

@compute @workgroup_size(32, 8, 1)
fn cs_scd_histogram(@builtin(global_invocation_id) iGlobalId: vec3<u32>, @builtin(local_invocation_index) iLocalIndex: u32) {
    let divX = u32(DisplaySize().x) / HistogramsPerDim;
    let divY = u32(DisplaySize().y) / HistogramsPerDim;

    let nx = iGlobalId.z % HistogramsPerDim;
    let ny = iGlobalId.z / HistogramsPerDim;
    let startX = divX * nx;
    let startY = divY * ny;
    let stopX = startX + divX;
    let stopY = startY + divY;

    let bufferOffset = iLocalIndex * LBASE;

    for (var i = 0u; i < LBASE; i++) {
        atomicStore(&scdBuffer[bufferOffset + i], 0u);
    }
    workgroupBarrier();

    var coord = vec2<i32>(i32(startX + 4u * iGlobalId.x), i32(startY + iGlobalId.y));
    if (u32(coord.x) < stopX) {
        for (; u32(coord.y) < stopY; coord.y += 128) {
            let color = vec4<u32>(
                LoadOpticalFlowInput(coord + vec2<i32>(0, 0)),
                LoadOpticalFlowInput(coord + vec2<i32>(1, 0)),
                LoadOpticalFlowInput(coord + vec2<i32>(2, 0)),
                LoadOpticalFlowInput(coord + vec2<i32>(3, 0))) * LBASE;

            let scramblingOffset = iLocalIndex % LBASE;

            atomicAdd(&scdBuffer[color.x + scramblingOffset], 1u);
            atomicAdd(&scdBuffer[color.y + scramblingOffset], 1u);
            atomicAdd(&scdBuffer[color.z + scramblingOffset], 1u);
            atomicAdd(&scdBuffer[color.w + scramblingOffset], 1u);
        }
    }
    workgroupBarrier();

    var value = 0u;
    for (var i = 0u; i < LBASE; i++) {
        value += atomicLoad(&scdBuffer[bufferOffset + i]);
    }

    let histogramStart = (32u * 8u) * iGlobalId.z;
    AtomicIncrementSCDHistogram(i32(histogramStart + iLocalIndex), value);
}
