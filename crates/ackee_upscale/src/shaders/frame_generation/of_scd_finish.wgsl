// FSR 3 frame generation, WGSL port for Ackee: the end of the optical flow's scene change
// detection, which the SDK's divergence pass runs in its last workgroup to finish: the scene
// change value and history bits from the three shifts' sums, and (for the port) committing this
// frame's filtered histograms as the previous ones and clearing the histograms, which the SDK
// does inside the divergence pass. Ported from ffx_opticalflow_compute_scd_divergence.h from
// the AMD FidelityFX SDK v1.1.4; of_scd_divergence.wgsl says why it is a pass of its own. See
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

// #include port_common.wgsl
// #include of_common.wgsl

const SCD_HISTOGRAM_SIZE: u32 = 2304u;
const Factor: f32 = 1000000.0;

@group(0) @binding(1) var<storage, read_write> rw_optical_flow_scd_histogram: array<u32>;
@group(0) @binding(2) var<storage, read_write> rw_optical_flow_scd_previous_histogram: array<f32>;
@group(0) @binding(3) var<storage, read_write> rw_optical_flow_scd: array<u32>;

@compute @workgroup_size(256, 1, 1)
fn cs_scd_finish(@builtin(global_invocation_id) iGlobalId: vec3<u32>) {
    let x = iGlobalId.x;
    if (x < SCD_HISTOGRAM_SIZE) {
        // StoreSCDPreviousHistogram(x, currentFilteredHistogramsValue); StoreSCDHistogram(x, 0).
        rw_optical_flow_scd_previous_histogram[x] = rw_optical_flow_scd_previous_histogram[SCD_HISTOGRAM_SIZE + x];
        rw_optical_flow_scd_histogram[x] = 0u;
    }

    if (x == 0u) {
        let res0 = rw_optical_flow_scd[SCD_TEMP_SLOT + 0u];
        let res1 = rw_optical_flow_scd[SCD_TEMP_SLOT + 1u];
        let res2 = rw_optical_flow_scd[SCD_TEMP_SLOT + 2u];
        let sceneChangeValue = f32(min(res0, min(res1, res2))) / Factor;

        var history = rw_optical_flow_scd[SCD_OUTPUT_HISTORY_BITS_SLOT] << 1u;
        if (CrossedSceneChangeThreshold(sceneChangeValue)) {
            history |= 1u;
        }
        rw_optical_flow_scd[SCD_OUTPUT_SCENE_CHANGE_SLOT] = bitcast<u32>(sceneChangeValue);
        rw_optical_flow_scd[SCD_OUTPUT_HISTORY_BITS_SLOT] = history;
        rw_optical_flow_scd[SCD_OUTPUT_COMPLETED_WORKGROUPS_SLOT] = 0u;

        // ResetSCDTemp().
        rw_optical_flow_scd[SCD_TEMP_SLOT + 0u] = 0u;
        rw_optical_flow_scd[SCD_TEMP_SLOT + 1u] = 0u;
        rw_optical_flow_scd[SCD_TEMP_SLOT + 2u] = 0u;
    }
}
