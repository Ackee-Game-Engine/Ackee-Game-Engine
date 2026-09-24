// FSR 3 frame generation, WGSL port for Ackee: the optical flow's scale pass (the next finer
// level's prediction for each block: of four doubled neighbouring vectors, the one whose block
// matches the previous frame best). Ported from ffx_opticalflow_scale_optical_flow_advanced_v5.h
// and ffx_opticalflow_scale_optical_flow_advanced_pass_v5.hlsl from the AMD FidelityFX SDK
// v1.1.4. See crates/ackee_upscale/LICENSES.md.
//
// Differences: the SDK reads this level's filtered vectors from one texture and writes the next
// level's into another; here both levels live in the same buffer (the SDK's two textures are
// levels of one set), bound once. Loads and stores are bounds-checked. Whether the scene changed
// is shared through workgroupUniformLoad, as in of_search.wgsl. The original notice:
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
// One set of levels: this level's filtered vectors are read, the next finer level's written.
@group(0) @binding(3) var<storage, read_write> rw_optical_flow: array<vec2<i32>>;
@group(0) @binding(4) var<storage, read> rw_optical_flow_scd_output: array<u32>;

fn LoadOpticalFlow(iPxPos: vec2<i32>) -> vec2<i32> {
    let level = OpticalFlowPyramidLevel();
    if (InBounds(iPxPos, FlowLevelSize(level))) {
        return rw_optical_flow[FlowIndex(level, iPxPos)];
    }
    return vec2<i32>(0);
}

fn StoreOpticalFlowNextLevel(iPxPos: vec2<i32>, motionVector: vec2<i32>) {
    let level = OpticalFlowPyramidLevel() - 1u;
    if (InBounds(iPxPos, FlowLevelSize(level))) {
        rw_optical_flow[FlowIndex(level, iPxPos)] = motionVector;
    }
}

const WG_WIDTH: u32 = 4u;
const WG_HEIGHT: u32 = 4u;
const WG_DEPTH: u32 = 4u;

var<workgroup> nearestVectors: array<array<array<vec2<i32>, 4>, 4>, 4>; // [4][WG_HEIGHT][WG_WIDTH]
var<workgroup> localRegion: array<array<array<u32, 4>, 4>, 4>;
var<workgroup> sads: array<array<array<u32, 4>, 4>, 4>;
var<workgroup> sceneChangedShared: u32;

@compute @workgroup_size(4, 4, 4)
fn cs_scale(
    @builtin(global_invocation_id) globalId: vec3<u32>,
    @builtin(local_invocation_id) localId: vec3<u32>,
    @builtin(local_invocation_index) localIndex: u32,
) {
    let iGlobalId = vec3<i32>(globalId);
    let iLocalId = vec3<i32>(localId);

    if (localIndex == 0u) {
        sceneChangedShared = select(0u, 1u, IsSceneChanged());
    }
    if (workgroupUniformLoad(&sceneChangedShared) != 0u) {
        StoreOpticalFlowNextLevel(iGlobalId.xy, vec2<i32>(0, 0));
        return;
    }

    let xOffset = (iLocalId.z % 2) - 1 + iGlobalId.x % 2;
    let yOffset = (iLocalId.z / 2) - 1 + iGlobalId.y % 2;

    let srcOFPos = vec2<i32>(
        (iGlobalId.x / 2) + xOffset,
        (iGlobalId.y / 2) + yOffset);

    let nearestVector = LoadOpticalFlow(srcOFPos);
    nearestVectors[localId.z][localId.y][localId.x] = nearestVector * 2;

    let maxY = 4;
    for (var n = iLocalId.z; n < maxY; n += i32(WG_DEPTH)) {
        let lumaPos = vec2<i32>(iGlobalId.x * 4, iGlobalId.y * maxY + n);
        let firstPixel = LoadFirstImagePackedLuma(lumaPos);
        localRegion[n][localId.y][localId.x] = firstPixel;
    }
    workgroupBarrier();

    var sad = 0u;
    for (var n = 0; n < maxY; n++) {
        let lumaPos = vec2<i32>(iGlobalId.x * 4, iGlobalId.y * maxY + n) + nearestVector;
        let secondPixel = LoadSecondImagePackedLuma(lumaPos);
        sad += Sad(localRegion[n][localId.y][localId.x], secondPixel);
    }
    sads[localId.z][localId.y][localId.x] = sad;

    workgroupBarrier();

    if (iLocalId.z == 0) {
        var bestSad = 0xffffffffu;
        var bestId = 0u;

        for (var n = 0u; n < 4u; n++) {
            if (sads[n][localId.y][localId.x] < bestSad) {
                bestSad = sads[n][localId.y][localId.x];
                bestId = n;
            }
        }

        let outputVector = nearestVectors[bestId][localId.y][localId.x];

        StoreOpticalFlowNextLevel(iGlobalId.xy, outputVector);
    }
}
