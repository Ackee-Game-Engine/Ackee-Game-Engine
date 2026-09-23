// FSR 3 frame generation, WGSL port for Ackee: the optical flow's search pass (per 8x8 block of
// one pyramid level, the offset within +-8 pixels of the prediction that matches the previous
// frame's luma best). Ported from ffx_opticalflow_compute_optical_flow_v5.h and
// ffx_opticalflow_compute_optical_flow_advanced_pass_v5.hlsl from the AMD FidelityFX SDK
// v1.1.4, on the path for GPUs without accelerated msad4. See crates/ackee_upscale/LICENSES.md.
//
// Differences:
// - The SDK sums a block's SAD and finds the best of the 256 candidates with wave operations
//   (and a workgroup-memory exchange when the wave is 32 wide); here both are reductions over
//   the 64 threads in workgroup memory. A sum of integers and a minimum are the same in any
//   order.
// - Every thread of the SDK's workgroup stores the block's vector, the same value; here the
//   first thread does. The predictions for the four blocks are read before the first store,
//   where the SDK reads each block's just before its search; no block reads another's.
// - Whether the scene changed is read from a buffer, which WGSL's uniformity analysis cannot
//   see is the same for every thread, so one thread reads it and shares it through
//   workgroupUniformLoad before the early return.
//
// The original notice:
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
// #include of_luma.wgsl

@group(0) @binding(1) var<storage, read> r_optical_flow_input: array<u32>;
@group(0) @binding(2) var<storage, read> r_optical_flow_previous_input: array<u32>;
// This level's vectors: the prediction the scale pass left is read, the result written over it.
@group(0) @binding(3) var<storage, read_write> rw_optical_flow: array<vec2<i32>>;
@group(0) @binding(4) var<storage, read> rw_optical_flow_scd_output: array<u32>;

fn LoadRwOpticalFlow(iPxPos: vec2<i32>) -> vec2<i32> {
    let level = OpticalFlowPyramidLevel();
    if (InBounds(iPxPos, FlowLevelSize(level))) {
        return rw_optical_flow[FlowIndex(level, iPxPos)];
    }
    return vec2<i32>(0);
}

fn StoreOpticalFlow(iPxPos: vec2<i32>, motionVector: vec2<i32>) {
    let level = OpticalFlowPyramidLevel();
    if (InBounds(iPxPos, FlowLevelSize(level))) {
        rw_optical_flow[FlowIndex(level, iPxPos)] = motionVector;
    }
}

const CompareSize: i32 = 4 * 2;
const BlockCount: i32 = 2;
const SearchRadiusX: i32 = 8;
const SearchRadiusY: i32 = 8;
const ThreadCount: i32 = 4 * 16;
const SearchBufferSizeX: i32 = (CompareSize + SearchRadiusX * 2) / 4;
const SearchBufferSizeY: i32 = CompareSize + SearchRadiusY * 2;

var<workgroup> pixels: array<array<u32, 2>, 8>; // [CompareSize][CompareSize / 4]
var<workgroup> searchBuffer: array<u32, 144>; // [SearchBufferSizeY * SearchBufferSizeX]
var<workgroup> sadMapBuffer: array<array<array<u32, 5>, 16>, 4>; // [4][SearchRadiusY * 2][(SearchRadiusX * 2) / 4 + bankBreaker]
// The port's reductions (the SDK's wave operations).
var<workgroup> reduceMin: array<u32, 64>;
var<workgroup> reduceSum: array<u32, 64>;
var<workgroup> sceneChangedShared: u32;

// The minimum of minValue and the sum of sumValue over the workgroup's 64 threads.
fn WorkgroupMinAndSum(localIndex: u32, minValue: u32, sumValue: u32) -> vec2<u32> {
    reduceMin[localIndex] = minValue;
    reduceSum[localIndex] = sumValue;
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride = stride >> 1u) {
        if (localIndex < stride) {
            reduceMin[localIndex] = min(reduceMin[localIndex], reduceMin[localIndex + stride]);
            reduceSum[localIndex] = reduceSum[localIndex] + reduceSum[localIndex + stride];
        }
        workgroupBarrier();
    }
    let result = vec2<u32>(reduceMin[0], reduceSum[0]);
    workgroupBarrier();
    return result;
}

fn LoadSearchBuffer(iLocalIndex: i32, iPxPosShifted: vec2<i32>) {
    let baseX = iPxPosShifted.x - SearchRadiusX;
    let baseY = iPxPosShifted.y - SearchRadiusY;

    for (var id = iLocalIndex; id < SearchBufferSizeX * SearchBufferSizeY; id += ThreadCount) {
        let idx = id % SearchBufferSizeX;
        let idy = id / SearchBufferSizeX;
        let x = baseX + idx * 4;
        let y = baseY + idy;
        searchBuffer[id] = LoadSecondImagePackedLuma(vec2<i32>(x, y));
    }
    workgroupBarrier();
}

fn CalculateQSads2(iSearchId: vec2<i32>) -> vec4<u32> {
    var sad = vec4<u32>(0u);
    for (var dy = 0; dy < CompareSize; dy++) {
        let rowOffset = (iSearchId.y + dy) * SearchBufferSizeX;
        let a0 = searchBuffer[rowOffset + iSearchId.x];
        let a1 = searchBuffer[rowOffset + iSearchId.x + 1];
        let a2 = searchBuffer[rowOffset + iSearchId.x + 2];
        sad += QSad(a0, a1, pixels[dy][0]);
        sad += QSad(a1, a2, pixels[dy][1]);
    }
    return sad;
}

fn abs_2(val: vec2<i32>) -> vec2<u32> {
    let tmp = val;
    let mask = tmp >> vec2<u32>(31u);
    return bitcast<vec2<u32>>((tmp + mask) ^ mask);
}

// FFX_OPTICALFLOW_FIX_TOP_LEFT_BIAS: ties go to the offset nearest the centre.
fn EncodeSearchCoord(coord: vec2<i32>) -> u32 {
    let absCoord = abs_2(coord - vec2<i32>(8));
    return (absCoord.y << 12u) | (absCoord.x << 8u) | (u32(coord.y) << 4u) | u32(coord.x);
}

fn DecodeSearchCoord(bits: u32) -> vec2<i32> {
    let dx = i32(bits & 0xfu) - SearchRadiusX;
    let dy = i32((bits >> 4u) & 0xfu) - SearchRadiusY;
    return vec2<i32>(dx, dy);
}

fn PrepareSadMap(iSearchId: vec2<i32>, qsad: vec4<u32>) {
    sadMapBuffer[0][iSearchId.y][iSearchId.x] = (qsad.x << 16u) | EncodeSearchCoord(vec2<i32>(iSearchId.x * 4 + 0, iSearchId.y));
    sadMapBuffer[1][iSearchId.y][iSearchId.x] = (qsad.y << 16u) | EncodeSearchCoord(vec2<i32>(iSearchId.x * 4 + 1, iSearchId.y));
    sadMapBuffer[2][iSearchId.y][iSearchId.x] = (qsad.z << 16u) | EncodeSearchCoord(vec2<i32>(iSearchId.x * 4 + 2, iSearchId.y));
    sadMapBuffer[3][iSearchId.y][iSearchId.x] = (qsad.w << 16u) | EncodeSearchCoord(vec2<i32>(iSearchId.x * 4 + 3, iSearchId.y));
    workgroupBarrier();
}

fn ABfe(src: u32, off: u32, bits: u32) -> u32 {
    let mask = (1u << bits) - 1u;
    return (src >> off) & mask;
}

@compute @workgroup_size(64, 1, 1)
fn cs_search(@builtin(workgroup_id) groupId: vec3<u32>, @builtin(local_invocation_index) localIndex: u32) {
    let iGroupId = vec2<i32>(groupId.xy);
    let iLocalIndex = i32(localIndex);

    // MapThreads.
    let iSearchId = vec2<i32>(i32(ABfe(localIndex, 0u, 2u)), i32(ABfe(localIndex, 2u, 4u)));
    let iLaneToBlockId = i32(ABfe(localIndex, 1u, 1u) | (ABfe(localIndex, 5u, 1u) << 1u));
    let iPxPos = (iGroupId << vec2<u32>(4u)) + iSearchId * vec2<i32>(4, 1);

    let currentOFPos = iPxPos >> vec2<u32>(3u);

    if (localIndex == 0u) {
        sceneChangedShared = select(0u, 1u, IsSceneChanged());
    }
    if (workgroupUniformLoad(&sceneChangedShared) != 0u) {
        if ((iSearchId.y & 0x7) == 0 && (iSearchId.x & 0x1) == 0) {
            StoreOpticalFlow(currentOFPos, vec2<i32>(0, 0));
        }
        return;
    }

    let bUsePredictionFromPreviousLevel = OpticalFlowPyramidLevel() != OpticalFlowPyramidLevelCount() - 1u;

    let packedLuma_4blocks = LoadFirstImagePackedLuma(iPxPos);

    // FFX_LOCAL_SEARCH_FALLBACK
    let prevPackedLuma_4blocks = LoadSecondImagePackedLuma(iPxPos);
    let sad_4blocks = Sad(packedLuma_4blocks, prevPackedLuma_4blocks);

    let ofGroupOffset = iGroupId << vec2<u32>(1u);
    let pixelGroupOffset = iGroupId << vec2<u32>(4u);

    var predictions: array<vec2<i32>, 4>;
    for (var block = 0; block < 4; block++) {
        predictions[block] = LoadRwOpticalFlow(ofGroupOffset + vec2<i32>(block & 1, block >> 1u));
    }

    for (var blockY = 0; blockY < BlockCount; blockY++) {
        for (var blockX = 0; blockX < BlockCount; blockX++) {
            let blockId = vec2<i32>(blockX, blockY);
            let block = blockY * 2 + blockX;
            var currentVector = predictions[block];
            if (!bUsePredictionFromPreviousLevel) {
                currentVector = vec2<i32>(0, 0);
            }

            if (iLaneToBlockId == block) {
                pixels[iSearchId.y & 0x7][iSearchId.x & 0x1] = packedLuma_4blocks;
            }

            LoadSearchBuffer(iLocalIndex, pixelGroupOffset + blockId * 8 + currentVector);

            let qsad = CalculateQSads2(iSearchId);

            PrepareSadMap(iSearchId, qsad);

            // SadMapMinReduction256 and BlockSad64.
            let min01 = min(sadMapBuffer[0][iSearchId.y][iSearchId.x], sadMapBuffer[1][iSearchId.y][iSearchId.x]);
            let min23 = min(sadMapBuffer[2][iSearchId.y][iSearchId.x], sadMapBuffer[3][iSearchId.y][iSearchId.x]);
            let blockSad = select(0u, sad_4blocks, iLaneToBlockId == block);
            let reduced = WorkgroupMinAndSum(localIndex, min(min01, min23), blockSad);
            let minSad = reduced.x;
            let blockSadSum = reduced.y;

            let minSadCoord = DecodeSearchCoord(minSad);
            var newVector = currentVector + minSadCoord;

            if (OpticalFlowPyramidLevel() == 0u && blockSadSum <= (minSad >> 16u)) {
                newVector = vec2<i32>(0, 0);
            }

            if (localIndex == 0u) {
                StoreOpticalFlow(ofGroupOffset + blockId, newVector);
            }
        }
    }
}
