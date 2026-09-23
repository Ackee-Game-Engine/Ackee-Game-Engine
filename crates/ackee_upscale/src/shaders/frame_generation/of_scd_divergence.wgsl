// FSR 3 frame generation, WGSL port for Ackee: the optical flow's scene change detection (the
// divergence between this frame's region histograms and the last frame's). Ported from
// ffx_opticalflow_compute_scd_divergence.h and ffx_opticalflow_compute_scd_divergence_pass.hlsl
// from the AMD FidelityFX SDK v1.1.4. See crates/ackee_upscale/LICENSES.md.
//
// Differences, all of them about what WGSL does not promise:
// - The SDK's reductions below 64 lanes rely on a wave running in lockstep and have no barriers;
//   here every step has one. The sums are the same.
// - The last workgroup to finish (found with a global atomic counter) turns the three shifts'
//   results into the scene change value and the history bits, reading what the other
//   workgroups wrote; WGSL promises no coherence between workgroups, so that is cs_scd_finish,
//   a dispatch of its own after this one, with the same arithmetic.
// - The SDK's workgroups for the unshifted histogram overwrite the previous histogram and clear
//   the histogram while the workgroups for the other two shifts may still be reading them, a
//   race whose result depends on scheduling. Here this pass writes the new previous histogram
//   to a second half of the buffer and cs_scd_finish commits it and clears the histogram, which
//   is the order the SDK means.
// - The divergence against a previous histogram of zero (the first frame after a reset) is
//   0 * log(0), a NaN that D3D carries through the sums and converts to 0 when it makes the
//   result an integer; WGSL may assume there are no NaNs, so the case is tested for and gives 0.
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

// The histograms: 9 regions of 256 bins.
const SCD_HISTOGRAM_SIZE: u32 = 2304u;

@group(0) @binding(1) var<storage, read> rw_optical_flow_scd_histogram: array<u32>;
// The previous frame's filtered histograms, then (from SCD_HISTOGRAM_SIZE) this frame's, which
// cs_scd_finish makes the previous ones.
@group(0) @binding(2) var<storage, read_write> rw_optical_flow_scd_previous_histogram: array<f32>;
// OpticalFlowSCDOutput (scene change value, history bits, completed workgroups) followed by
// OpticalFlowSCDTemp (one sum per shift).
@group(0) @binding(3) var<storage, read_write> rw_optical_flow_scd: array<atomic<u32>>;

const Factor: f32 = 1000000.0;
const HistogramCount: i32 = 3 * 3;

var<workgroup> sourceHistogram: array<f32, 256>;
var<workgroup> filteredHistogram: array<f32, 256>;
var<workgroup> tempBuffer: array<f32, 256>;
var<workgroup> tempBuffer2: array<vec2<f32>, 256>;
// Whether the lane's divergence is D3D's NaN (see the header).
var<workgroup> tempUndefined: array<u32, 256>;

fn Kernel(i: i32) -> f32 {
    switch (i) {
        case 0: { return 0.0088122291; }
        case 1: { return 0.027143577; }
        case 2: { return 0.065114059; }
        case 3: { return 0.12164907; }
        case 4: { return 0.17699835; }
        default: { return 0.20056541; }
    }
}

fn SourceAt(index: i32) -> f32 {
    return sourceHistogram[ffxClamp(index, 0, 255)];
}

@compute @workgroup_size(256, 1, 1)
fn cs_scd_divergence(@builtin(global_invocation_id) iGlobalId: vec3<u32>, @builtin(local_invocation_index) localIndex: u32) {
    let iLocalIndex = i32(localIndex);

    sourceHistogram[localIndex] = f32(rw_optical_flow_scd_histogram[iGlobalId.x]);
    workgroupBarrier();

    let kernelShift = -5;
    let indexToRead = iLocalIndex + kernelShift;

    var val = 0.0;
    val += Kernel(0) * SourceAt(indexToRead + 0);
    val += Kernel(1) * SourceAt(indexToRead + 1);
    val += Kernel(2) * SourceAt(indexToRead + 2);
    val += Kernel(3) * SourceAt(indexToRead + 3);
    val += Kernel(4) * SourceAt(indexToRead + 4);
    val += Kernel(5) * SourceAt(indexToRead + 5);
    val += Kernel(4) * SourceAt(indexToRead + 6);
    val += Kernel(3) * SourceAt(indexToRead + 7);
    val += Kernel(2) * SourceAt(indexToRead + 8);
    val += Kernel(1) * SourceAt(indexToRead + 9);
    val += Kernel(0) * SourceAt(indexToRead + 10);

    val += 1.0;

    if (iGlobalId.y == 0u) {
        if (iLocalIndex == 0) {
            filteredHistogram[255] = 1.0;
        } else {
            filteredHistogram[iLocalIndex - 1] = val;
        }
    } else if (iGlobalId.y == 1u) {
        filteredHistogram[iLocalIndex] = val;
    } else if (iGlobalId.y == 2u) {
        if (iLocalIndex == 255) {
            filteredHistogram[0] = 1.0;
        } else {
            filteredHistogram[iLocalIndex + 1] = val;
        }
    }
    workgroupBarrier();

    tempBuffer[localIndex] = filteredHistogram[localIndex];
    workgroupBarrier();

    for (var stride = 128u; stride > 0u; stride = stride >> 1u) {
        if (localIndex < stride) {
            tempBuffer[localIndex] += tempBuffer[localIndex + stride];
        }
        workgroupBarrier();
    }

    filteredHistogram[localIndex] /= tempBuffer[0];

    let currentFilteredHistogramsValue = filteredHistogram[localIndex];
    let previousHistogramsValue = rw_optical_flow_scd_previous_histogram[iGlobalId.x];

    // The filtered values are at least 1 / sum and never zero; the previous ones are zero only
    // after a reset, where D3D's second term is 0 * log(0).
    if (previousHistogramsValue > 0.0) {
        tempBuffer2[localIndex] = vec2<f32>(
            currentFilteredHistogramsValue * log(currentFilteredHistogramsValue / previousHistogramsValue),
            previousHistogramsValue * log(previousHistogramsValue / currentFilteredHistogramsValue));
        tempUndefined[localIndex] = 0u;
    } else {
        tempBuffer2[localIndex] = vec2<f32>(0.0);
        tempUndefined[localIndex] = 1u;
    }
    workgroupBarrier();

    for (var stride = 128u; stride > 1u; stride = stride >> 1u) {
        if (localIndex < stride) {
            tempBuffer2[localIndex] += tempBuffer2[localIndex + stride];
            tempUndefined[localIndex] |= tempUndefined[localIndex + stride];
        }
        workgroupBarrier();
    }

    if (localIndex == 0u) {
        let sum = tempBuffer2[0] + tempBuffer2[1];
        var resUInt = 0u;
        if ((tempUndefined[0] | tempUndefined[1]) == 0u) {
            let resFloat = 1.0 - exp(-(abs(sum.x) + abs(sum.y)));
            resUInt = u32((resFloat / f32(HistogramCount)) * Factor);
        }
        atomicAdd(&rw_optical_flow_scd[SCD_TEMP_SLOT + iGlobalId.y], resUInt);
    }

    if (iGlobalId.y == 1u) {
        rw_optical_flow_scd_previous_histogram[SCD_HISTOGRAM_SIZE + iGlobalId.x] = currentFilteredHistogramsValue;
    }
}
