// FSR 3 frame generation, WGSL port for Ackee: what the two inpainting pyramid passes share: the
// SDK's cbInpaintingPyramid and the pyramid itself. Ported from
// ffx_frameinterpolation_callbacks_hlsl.h from the AMD FidelityFX SDK v1.1.4. See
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

struct InpaintingPyramidConstants {
    mips: u32,
    numWorkGroups: u32,
    workGroupOffset: vec2<u32>,
}

@group(0) @binding(1) var<uniform> cbInpaintingPyramid: InpaintingPyramidConstants;
// The inpainting pyramid, every mip, as half-precision texels (see fi_common.wgsl).
@group(0) @binding(3) var<storage, read_write> rw_inpainting_pyramid: array<vec2<u32>>;

fn NumMips() -> u32 {
    return cbInpaintingPyramid.mips;
}

fn NumWorkGroups() -> u32 {
    return cbInpaintingPyramid.numWorkGroups;
}

fn WorkGroupOffset() -> vec2<u32> {
    return cbInpaintingPyramid.workGroupOffset;
}

fn RWLoadInpaintingPyramid(iPxPos: vec2<i32>, index: u32) -> vec4<f32> {
    if (index >= 13u) {
        return vec4<f32>(0.0);
    }
    let mip = cbFI.uPyramidMips[index];
    if (InBounds(iPxPos, vec2<i32>(mip.xy))) {
        return UnpackF16x4(rw_inpainting_pyramid[mip.z + u32(iPxPos.y) * mip.x + u32(iPxPos.x)]);
    }
    return vec4<f32>(0.0);
}

fn StoreInpaintingPyramid(iPxPos: vec2<i32>, outValue: vec4<f32>, index: u32) {
    if (index >= 13u) {
        return;
    }
    let mip = cbFI.uPyramidMips[index];
    if (InBounds(iPxPos, vec2<i32>(mip.xy))) {
        rw_inpainting_pyramid[mip.z + u32(iPxPos.y) * mip.x + u32(iPxPos.x)] = PackF16x4(outValue);
    }
}
