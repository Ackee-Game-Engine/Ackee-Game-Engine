// FSR 3 frame generation, WGSL port for Ackee: the interpolated colour's inpainting pyramid (SPD
// over the colour, each mip the average of the pixels under it that need no inpainting). Ported
// from ffx_frameinterpolation_compute_inpainting_pyramid.h and
// ffx_frameinterpolation_compute_inpainting_pyramid_pass.hlsl from the AMD FidelityFX SDK
// v1.1.4, with SPD's workgroup-memory path (spd.wgsl). See crates/ackee_upscale/LICENSES.md.
//
// Differences: as fi_game_vector_field_inpainting_pyramid.wgsl (the pyramid is a buffer and
// SPD's last workgroup a dispatch of its own). The interpolated colour is read from the port's
// intermediate texture rather than the output. The original notice:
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

// The interpolation pass's colour and inpainting weight.
@group(0) @binding(2) var r_output: texture_2d<f32>;

fn LoadFrameInterpolationOutput(iPxInput: vec2<i32>) -> vec4<f32> {
    if (InBounds(iPxInput, TextureSize(textureDimensions(r_output)))) {
        return textureLoad(r_output, iPxInput, 0);
    }
    return vec4<f32>(0.0);
}

fn SpdLoadSourceImage(tex: vec2<i32>, slice: u32) -> vec4<f32> {
    var fColor = LoadFrameInterpolationOutput(tex) * select(0.0, 1.0, DisplaySize().x > 0);

    // reverse sample weights
    fColor.w = ffxSaturate(1.0 - fColor.w);

    if (tex.x < InterpolationRectBase().x || tex.x >= (InterpolationRectSize().x + InterpolationRectBase().x) || tex.y < InterpolationRectBase().y ||
        tex.y >= (InterpolationRectSize().y + InterpolationRectBase().y)) {
        fColor.w = 0.0; // don't take contributions from outside of the interpolation rect
    }

    return fColor;
}

fn SpdLoad(tex: vec2<i32>, slice: u32) -> vec4<f32> {
    return RWLoadInpaintingPyramid(tex, 5u);
}

fn SpdStore(pix: vec2<i32>, outValue: vec4<f32>, index: u32, slice: u32) {
    StoreInpaintingPyramid(pix, outValue, index);
}

fn SpdReduce4(v0: vec4<f32>, v1: vec4<f32>, v2: vec4<f32>, v3: vec4<f32>) -> vec4<f32> {
    let w = vec4<f32>(v0.w, v1.w, v2.w, v3.w);

    let sum = (w[0] + w[1] + w[2] + w[3]);

    if (sum == 0.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }

    return (v0 * w[0] + v1 * w[1] + v2 * w[2] + v3 * w[3]) / sum;
}

// Every 64x64 tile of the frame, mips 0 to 5.
@compute @workgroup_size(256, 1, 1)
fn cs_tiles(@builtin(workgroup_id) workGroupId: vec3<u32>, @builtin(local_invocation_index) localThreadIndex: u32) {
    SpdDownsampleTiles(workGroupId.xy + WorkGroupOffset(), localThreadIndex, NumMips(), workGroupId.z);
}

// The last workgroup's part, from mip 5 down.
@compute @workgroup_size(256, 1, 1)
fn cs_last(@builtin(local_invocation_index) localThreadIndex: u32) {
    SpdDownsampleLastWorkgroup(localThreadIndex, NumMips(), 0u);
}
