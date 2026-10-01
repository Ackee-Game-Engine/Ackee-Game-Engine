// FSR 3 frame generation, WGSL port for Ackee: the game vector field's inpainting pyramid (SPD
// over the field, each mip the average of the valid vectors under it), which fills the field's
// holes. Ported from ffx_frameinterpolation_compute_game_vector_field_inpainting_pyramid.h and
// ffx_frameinterpolation_compute_game_vector_field_inpainting_pyramid_pass.hlsl from the AMD
// FidelityFX SDK v1.1.4, with SPD's workgroup-memory path (spd.wgsl, shared with the upscaler's
// port). See crates/ackee_upscale/LICENSES.md.
//
// Differences: the pyramid, an R16G16B16A16_FLOAT texture with 13 UAV mips in the SDK, is one
// storage buffer of half-precision texels (WebGPU binds at most four storage textures to a
// pass), rounded as the texture would round them. SPD's last workgroup, which the SDK finds with
// a global atomic counter, is a one-workgroup dispatch of its own (cs_last) after the tiles
// (cs_tiles), as in the upscaler's port. The original notice:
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
// #include fi_common.wgsl
// #include fi_spd_common.wgsl
// #include spd.wgsl

// The game vector field's X and Y (the SDK's two R32_UINT surfaces); Y is the last binding, after
// the pyramid fi_spd_common.wgsl declares.
@group(0) @binding(2) var<storage, read> r_game_motion_vector_field_x: array<u32>;
@group(0) @binding(4) var<storage, read> r_game_motion_vector_field_y: array<u32>;

fn LoadGameFieldMv(iPxSample: vec2<i32>) -> vec2<u32> {
    if (InBounds(iPxSample, GetMaxRenderSize())) {
        let index = MaxRenderIndex(iPxSample);
        return vec2<u32>(r_game_motion_vector_field_x[index], r_game_motion_vector_field_y[index]);
    }
    return vec2<u32>(0u);
}

fn SpdLoadSourceImage(tex: vec2<i32>, slice: u32) -> vec4<f32> {
    let packedGameFieldMv = LoadGameFieldMv(tex);
    let gameMv = UnpackVectorFieldEntries(packedGameFieldMv);

    return vec4<f32>(gameMv.fMotionVector, gameMv.uHighPriorityFactor, gameMv.uLowPriorityFactor) * select(0.0, 1.0, DisplaySize().x > 0);
}

fn SpdLoad(tex: vec2<i32>, slice: u32) -> vec4<f32> {
    return RWLoadInpaintingPyramid(tex, 5u);
}

fn SpdStore(pix: vec2<i32>, outValue: vec4<f32>, index: u32, slice: u32) {
    StoreInpaintingPyramid(pix, outValue, index);
}

fn SpdReduce4(v0: vec4<f32>, v1: vec4<f32>, v2: vec4<f32>, v3: vec4<f32>) -> vec4<f32> {
    var vec = vec4<f32>(0.0, 0.0, 0.0, 0.0);

    var fWeightSum = 0.0;
    // ADD(SAMPLE)
    let w0 = select(0.0, 1.0, v0.z > 0.0);
    vec += v0 * w0;
    fWeightSum += w0;
    let w1 = select(0.0, 1.0, v1.z > 0.0);
    vec += v1 * w1;
    fWeightSum += w1;
    let w2 = select(0.0, 1.0, v2.z > 0.0);
    vec += v2 * w2;
    fWeightSum += w2;
    let w3 = select(0.0, 1.0, v3.z > 0.0);
    vec += v3 * w3;
    fWeightSum += w3;

    vec /= select(1.0, fWeightSum, fWeightSum > FFX_FRAMEINTERPOLATION_EPSILON);

    return vec;
}

// Every 64x64 tile of the field, mips 0 to 5.
@compute @workgroup_size(256, 1, 1)
fn cs_tiles(@builtin(workgroup_id) workGroupId: vec3<u32>, @builtin(local_invocation_index) localThreadIndex: u32) {
    SpdDownsampleTiles(workGroupId.xy + WorkGroupOffset(), localThreadIndex, NumMips(), workGroupId.z);
}

// The last workgroup's part, from mip 5 down: one workgroup, dispatched after the tiles when the
// pyramid has more than six mips.
@compute @workgroup_size(256, 1, 1)
fn cs_last(@builtin(local_invocation_index) localThreadIndex: u32) {
    SpdDownsampleLastWorkgroup(localThreadIndex, NumMips(), 0u);
}
