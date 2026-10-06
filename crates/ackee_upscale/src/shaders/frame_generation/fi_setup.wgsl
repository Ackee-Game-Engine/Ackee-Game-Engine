// FSR 3 frame generation, WGSL port for Ackee: the frame interpolation's setup pass (clears the
// surfaces the later passes write with atomics, and counts the frames since the last reset or
// scene change). Ported from ffx_frameinterpolation_setup.h and
// ffx_frameinterpolation_setup_pass.hlsl from the AMD FidelityFX SDK v1.1.4. See
// crates/ackee_upscale/LICENSES.md.
//
// Differences: the vector fields are storage buffers (the game field's X and Y two of them, Y
// the last binding; the optical flow field's X and Y interleaved in one), and the pass covers
// the whole of each surface rather than the render size, so an entry written at a larger render
// size earlier cannot outlive it. The SDK's SPD counter is not kept: SPD's last workgroup is a
// dispatch of its own here. The original notice:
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

@group(0) @binding(1) var<storage, read> r_optical_flow_scd: array<u32>;
@group(0) @binding(2) var<storage, read_write> rw_game_motion_vector_field_x: array<u32>;
@group(0) @binding(3) var<storage, read_write> rw_optical_flow_motion_vector_field: array<u32>;
@group(0) @binding(4) var<storage, read_write> rw_counters: array<u32>;
@group(0) @binding(5) var rw_disocclusion_mask: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(6) var<storage, read_write> rw_game_motion_vector_field_y: array<u32>;

fn HasSceneChanged() -> bool {
    // Report that the scene is changed if the change was detected in any of the
    // 4 previous frames (0xfu - covers 4 history bits).
    return (r_optical_flow_scd[1] & 0xfu) != 0u;
}

@compute @workgroup_size(8, 8, 1)
fn cs_setup(@builtin(global_invocation_id) globalId: vec3<u32>) {
    let iPxPos = vec2<i32>(globalId.xy);

    // Update reset counters
    if (all(iPxPos == vec2<i32>(0, 0))) {
        if (Reset() || HasSceneChanged()) {
            rw_counters[COUNTER_FRAME_INDEX_SINCE_LAST_RESET] = 0u;
        } else {
            let counter = rw_counters[COUNTER_FRAME_INDEX_SINCE_LAST_RESET];
            rw_counters[COUNTER_FRAME_INDEX_SINCE_LAST_RESET] = counter + 1u;
        }
    }

    // Reset resources
    if (InBounds(iPxPos, GetMaxRenderSize())) {
        let index = MaxRenderIndex(iPxPos);
        rw_game_motion_vector_field_x[index] = 0u;
        rw_game_motion_vector_field_y[index] = 0u;
    }

    if (InBounds(iPxPos, vec2<i32>(cbFI.uOpticalFlowFieldSize))) {
        let index = 2u * OpticalFlowFieldIndex(iPxPos);
        rw_optical_flow_motion_vector_field[index] = 0u;
        rw_optical_flow_motion_vector_field[index + 1u] = 0u;
    }

    if (InBounds(iPxPos, GetMaxRenderSize())) {
        textureStore(rw_disocclusion_mask, iPxPos, vec4<f32>(0.0, 0.0, 0.0, 0.0));
    }
}
