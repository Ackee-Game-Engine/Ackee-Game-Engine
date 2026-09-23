// FidelityFX Single Pass Downsampler, WGSL port for Ackee's FSR 3.1 upscaler: the non-wave
// (FFX_SPD_NO_WAVE_OPERATIONS) 32-bit path, which reduces through workgroup memory.
// Ported from ffx_spd.h from the AMD FidelityFX SDK v1.1.4. See crates/ackee_upscale/LICENSES.md.
//
// The SDK's SpdDownsample is split in two: SpdDownsampleTiles is everything before the global
// atomic counter (mips 0 to 5 of each 64x64 tile), and SpdDownsampleLastWorkgroup is what the
// last workgroup to finish does after it (mips 6 and up). The host runs the second as its own
// one-workgroup dispatch after the first, which is the same arithmetic in the same order
// without relying on memory coherence between workgroups inside a dispatch, which WGSL does not
// promise. The including pass defines the callbacks: SpdLoadSourceImage, SpdLoad, SpdStore and
// SpdReduce4 (SpdLoadIntermediate and SpdStoreIntermediate are here).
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

var<workgroup> spdIntermediateR: array<array<f32, 16>, 16>;
var<workgroup> spdIntermediateG: array<array<f32, 16>, 16>;
var<workgroup> spdIntermediateB: array<array<f32, 16>, 16>;
var<workgroup> spdIntermediateA: array<array<f32, 16>, 16>;

fn SpdLoadIntermediate(x: u32, y: u32) -> vec4<f32> {
    return vec4<f32>(
        spdIntermediateR[x][y],
        spdIntermediateG[x][y],
        spdIntermediateB[x][y],
        spdIntermediateA[x][y]);
}

fn SpdStoreIntermediate(x: u32, y: u32, value: vec4<f32>) {
    spdIntermediateR[x][y] = value.x;
    spdIntermediateG[x][y] = value.y;
    spdIntermediateB[x][y] = value.z;
    spdIntermediateA[x][y] = value.w;
}

fn ffxSpdWorkgroupShuffleBarrier() {
    workgroupBarrier();
}

fn SpdReduceIntermediate(i0: vec2<u32>, i1: vec2<u32>, i2: vec2<u32>, i3: vec2<u32>) -> vec4<f32> {
    let v0 = SpdLoadIntermediate(i0.x, i0.y);
    let v1 = SpdLoadIntermediate(i1.x, i1.y);
    let v2 = SpdLoadIntermediate(i2.x, i2.y);
    let v3 = SpdLoadIntermediate(i3.x, i3.y);
    return SpdReduce4(v0, v1, v2, v3);
}

fn SpdReduceLoad4(i0: vec2<u32>, i1: vec2<u32>, i2: vec2<u32>, i3: vec2<u32>, slice: u32) -> vec4<f32> {
    let v0 = SpdLoad(vec2<i32>(i0), slice);
    let v1 = SpdLoad(vec2<i32>(i1), slice);
    let v2 = SpdLoad(vec2<i32>(i2), slice);
    let v3 = SpdLoad(vec2<i32>(i3), slice);
    return SpdReduce4(v0, v1, v2, v3);
}

fn SpdReduceLoad4Base(base: vec2<u32>, slice: u32) -> vec4<f32> {
    return SpdReduceLoad4(base + vec2<u32>(0u, 0u), base + vec2<u32>(0u, 1u), base + vec2<u32>(1u, 0u), base + vec2<u32>(1u, 1u), slice);
}

fn SpdReduceLoadSourceImage4(i0: vec2<u32>, i1: vec2<u32>, i2: vec2<u32>, i3: vec2<u32>, slice: u32) -> vec4<f32> {
    let v0 = SpdLoadSourceImage(vec2<i32>(i0), slice);
    let v1 = SpdLoadSourceImage(vec2<i32>(i1), slice);
    let v2 = SpdLoadSourceImage(vec2<i32>(i2), slice);
    let v3 = SpdLoadSourceImage(vec2<i32>(i3), slice);
    return SpdReduce4(v0, v1, v2, v3);
}

fn SpdReduceLoadSourceImage(base: vec2<u32>, slice: u32) -> vec4<f32> {
    return SpdReduceLoadSourceImage4(base + vec2<u32>(0u, 0u), base + vec2<u32>(0u, 1u), base + vec2<u32>(1u, 0u), base + vec2<u32>(1u, 1u), slice);
}

fn SpdDownsampleMips_0_1_LDS(x: u32, y: u32, workGroupID: vec2<u32>, localInvocationIndex: u32, mip: u32, slice: u32) {
    var v: array<vec4<f32>, 4>;

    var tex = workGroupID * 64u + vec2<u32>(x * 2u, y * 2u);
    var pix = vec2<i32>(workGroupID * 32u) + vec2<i32>(i32(x), i32(y));
    v[0] = SpdReduceLoadSourceImage(tex, slice);
    SpdStore(pix, v[0], 0u, slice);

    tex = workGroupID * 64u + vec2<u32>(x * 2u + 32u, y * 2u);
    pix = vec2<i32>(workGroupID * 32u) + vec2<i32>(i32(x + 16u), i32(y));
    v[1] = SpdReduceLoadSourceImage(tex, slice);
    SpdStore(pix, v[1], 0u, slice);

    tex = workGroupID * 64u + vec2<u32>(x * 2u, y * 2u + 32u);
    pix = vec2<i32>(workGroupID * 32u) + vec2<i32>(i32(x), i32(y + 16u));
    v[2] = SpdReduceLoadSourceImage(tex, slice);
    SpdStore(pix, v[2], 0u, slice);

    tex = workGroupID * 64u + vec2<u32>(x * 2u + 32u, y * 2u + 32u);
    pix = vec2<i32>(workGroupID * 32u) + vec2<i32>(i32(x + 16u), i32(y + 16u));
    v[3] = SpdReduceLoadSourceImage(tex, slice);
    SpdStore(pix, v[3], 0u, slice);

    if (mip <= 1u) {
        return;
    }

    for (var i = 0u; i < 4u; i++) {
        SpdStoreIntermediate(x, y, v[i]);
        ffxSpdWorkgroupShuffleBarrier();
        if (localInvocationIndex < 64u) {
            v[i] = SpdReduceIntermediate(vec2<u32>(x * 2u + 0u, y * 2u + 0u), vec2<u32>(x * 2u + 1u, y * 2u + 0u), vec2<u32>(x * 2u + 0u, y * 2u + 1u), vec2<u32>(x * 2u + 1u, y * 2u + 1u));
            SpdStore(vec2<i32>(workGroupID * 16u) + vec2<i32>(i32(x + (i % 2u) * 8u), i32(y + (i / 2u) * 8u)), v[i], 1u, slice);
        }
        ffxSpdWorkgroupShuffleBarrier();
    }

    if (localInvocationIndex < 64u) {
        SpdStoreIntermediate(x + 0u, y + 0u, v[0]);
        SpdStoreIntermediate(x + 8u, y + 0u, v[1]);
        SpdStoreIntermediate(x + 0u, y + 8u, v[2]);
        SpdStoreIntermediate(x + 8u, y + 8u, v[3]);
    }
}

fn SpdDownsampleMip_2(x: u32, y: u32, workGroupID: vec2<u32>, localInvocationIndex: u32, mip: u32, slice: u32) {
    if (localInvocationIndex < 64u) {
        let v = SpdReduceIntermediate(vec2<u32>(x * 2u + 0u, y * 2u + 0u), vec2<u32>(x * 2u + 1u, y * 2u + 0u), vec2<u32>(x * 2u + 0u, y * 2u + 1u), vec2<u32>(x * 2u + 1u, y * 2u + 1u));
        SpdStore(vec2<i32>(workGroupID * 8u) + vec2<i32>(i32(x), i32(y)), v, mip, slice);
        // store to LDS, try to reduce bank conflicts
        // x 0 x 0 x 0 x 0 x 0 x 0 x 0 x 0
        // 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0
        // 0 x 0 x 0 x 0 x 0 x 0 x 0 x 0 x
        // 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0
        // x 0 x 0 x 0 x 0 x 0 x 0 x 0 x 0
        // ...
        // x 0 x 0 x 0 x 0 x 0 x 0 x 0 x 0
        SpdStoreIntermediate(x * 2u + y % 2u, y * 2u, v);
    }
}

fn SpdDownsampleMip_3(x: u32, y: u32, workGroupID: vec2<u32>, localInvocationIndex: u32, mip: u32, slice: u32) {
    if (localInvocationIndex < 16u) {
        // x 0 x 0
        // 0 0 0 0
        // 0 x 0 x
        // 0 0 0 0
        let v = SpdReduceIntermediate(vec2<u32>(x * 4u + 0u + 0u, y * 4u + 0u), vec2<u32>(x * 4u + 2u + 0u, y * 4u + 0u), vec2<u32>(x * 4u + 0u + 1u, y * 4u + 2u), vec2<u32>(x * 4u + 2u + 1u, y * 4u + 2u));
        SpdStore(vec2<i32>(workGroupID * 4u) + vec2<i32>(i32(x), i32(y)), v, mip, slice);
        // store to LDS
        // x 0 0 0 x 0 0 0 x 0 0 0 x 0 0 0
        // 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0
        // 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0
        // 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0
        // 0 x 0 0 0 x 0 0 0 x 0 0 0 x 0 0
        // ...
        // 0 0 x 0 0 0 x 0 0 0 x 0 0 0 x 0
        // ...
        // 0 0 0 x 0 0 0 x 0 0 0 x 0 0 0 x
        // ...
        SpdStoreIntermediate(x * 4u + y, y * 4u, v);
    }
}

fn SpdDownsampleMip_4(x: u32, y: u32, workGroupID: vec2<u32>, localInvocationIndex: u32, mip: u32, slice: u32) {
    if (localInvocationIndex < 4u) {
        // x 0 0 0 x 0 0 0
        // ...
        // 0 x 0 0 0 x 0 0
        let v = SpdReduceIntermediate(vec2<u32>(x * 8u + 0u + 0u + y * 2u, y * 8u + 0u),
                                      vec2<u32>(x * 8u + 4u + 0u + y * 2u, y * 8u + 0u),
                                      vec2<u32>(x * 8u + 0u + 1u + y * 2u, y * 8u + 4u),
                                      vec2<u32>(x * 8u + 4u + 1u + y * 2u, y * 8u + 4u));
        SpdStore(vec2<i32>(workGroupID * 2u) + vec2<i32>(i32(x), i32(y)), v, mip, slice);
        // store to LDS
        // x x x x 0 ...
        // 0 ...
        SpdStoreIntermediate(x + y * 2u, 0u, v);
    }
}

fn SpdDownsampleMip_5(workGroupID: vec2<u32>, localInvocationIndex: u32, mip: u32, slice: u32) {
    if (localInvocationIndex < 1u) {
        // x x x x 0 ...
        // 0 ...
        let v = SpdReduceIntermediate(vec2<u32>(0u, 0u), vec2<u32>(1u, 0u), vec2<u32>(2u, 0u), vec2<u32>(3u, 0u));
        SpdStore(vec2<i32>(workGroupID), v, mip, slice);
    }
}

fn SpdDownsampleMips_6_7(x: u32, y: u32, mips: u32, slice: u32) {
    var tex = vec2<u32>(x * 4u + 0u, y * 4u + 0u);
    var pix = vec2<i32>(i32(x * 2u + 0u), i32(y * 2u + 0u));
    let v0 = SpdReduceLoad4Base(tex, slice);
    SpdStore(pix, v0, 6u, slice);

    tex = vec2<u32>(x * 4u + 2u, y * 4u + 0u);
    pix = vec2<i32>(i32(x * 2u + 1u), i32(y * 2u + 0u));
    let v1 = SpdReduceLoad4Base(tex, slice);
    SpdStore(pix, v1, 6u, slice);

    tex = vec2<u32>(x * 4u + 0u, y * 4u + 2u);
    pix = vec2<i32>(i32(x * 2u + 0u), i32(y * 2u + 1u));
    let v2 = SpdReduceLoad4Base(tex, slice);
    SpdStore(pix, v2, 6u, slice);

    tex = vec2<u32>(x * 4u + 2u, y * 4u + 2u);
    pix = vec2<i32>(i32(x * 2u + 1u), i32(y * 2u + 1u));
    let v3 = SpdReduceLoad4Base(tex, slice);
    SpdStore(pix, v3, 6u, slice);

    if (mips <= 7u) {
        return;
    }
    // no barrier needed, working on values only from the same thread

    let v = SpdReduce4(v0, v1, v2, v3);
    SpdStore(vec2<i32>(i32(x), i32(y)), v, 7u, slice);
    SpdStoreIntermediate(x, y, v);
}

fn SpdDownsampleNextFour(x: u32, y: u32, workGroupID: vec2<u32>, localInvocationIndex: u32, baseMip: u32, mips: u32, slice: u32) {
    if (mips <= baseMip) {
        return;
    }
    ffxSpdWorkgroupShuffleBarrier();
    SpdDownsampleMip_2(x, y, workGroupID, localInvocationIndex, baseMip, slice);

    if (mips <= baseMip + 1u) {
        return;
    }
    ffxSpdWorkgroupShuffleBarrier();
    SpdDownsampleMip_3(x, y, workGroupID, localInvocationIndex, baseMip + 1u, slice);

    if (mips <= baseMip + 2u) {
        return;
    }
    ffxSpdWorkgroupShuffleBarrier();
    SpdDownsampleMip_4(x, y, workGroupID, localInvocationIndex, baseMip + 2u, slice);

    if (mips <= baseMip + 3u) {
        return;
    }
    ffxSpdWorkgroupShuffleBarrier();
    SpdDownsampleMip_5(workGroupID, localInvocationIndex, baseMip + 3u, slice);
}

fn SpdThreadPosition(localInvocationIndex: u32) -> vec2<u32> {
    let sub_xy = ffxRemapForWaveReduction(localInvocationIndex % 64u);
    let x = sub_xy.x + 8u * ((localInvocationIndex >> 6u) % 2u);
    let y = sub_xy.y + 8u * ((localInvocationIndex >> 7u));
    return vec2<u32>(x, y);
}

// SpdDownsample up to the global atomic counter: mips 0 to 5 of one 64x64 tile.
fn SpdDownsampleTiles(workGroupID: vec2<u32>, localInvocationIndex: u32, mips: u32, slice: u32) {
    // compute MIP level 0 and 1
    let xy = SpdThreadPosition(localInvocationIndex);
    SpdDownsampleMips_0_1_LDS(xy.x, xy.y, workGroupID, localInvocationIndex, mips, slice);

    // compute MIP level 2, 3, 4, 5
    SpdDownsampleNextFour(xy.x, xy.y, workGroupID, localInvocationIndex, 2u, mips, slice);
}

// SpdDownsample after the global atomic counter: what the last workgroup does, from mip 5.
fn SpdDownsampleLastWorkgroup(localInvocationIndex: u32, mips: u32, slice: u32) {
    if (mips <= 6u) {
        return;
    }

    let xy = SpdThreadPosition(localInvocationIndex);

    // After mip 5 there is only a single workgroup left that downsamples the remaining up to 64x64 texels.
    // compute MIP level 6 and 7
    SpdDownsampleMips_6_7(xy.x, xy.y, mips, slice);

    // compute MIP level 8, 9, 10, 11
    SpdDownsampleNextFour(xy.x, xy.y, vec2<u32>(0u, 0u), localInvocationIndex, 8u, mips, slice);
}
