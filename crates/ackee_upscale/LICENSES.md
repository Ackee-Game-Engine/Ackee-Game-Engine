# Third-party licences in ackee_upscale

The upscalers in this crate include code ported from other projects. Each section below names
the files that carry ported code, where it came from, and the licence it came under.

## FidelityFX Super Resolution 1 (EASU and RCAS)

- Files: `src/shaders/fsr1_common.wgsl`, `src/shaders/fsr1_easu.wgsl`,
  `src/shaders/fsr1_rcas.wgsl`, and the constant set-up in `src/fsr1.rs`
  (`easu_con0`, `rcas_constant`).
- Source: AMD FidelityFX SDK v1.1.4, `sdk/include/FidelityFX/gpu/fsr1/ffx_fsr1.h` (the 32-bit
  paths of `ffxFsrPopulateEasuConstants`, `ffxFsrEasuFloat`, `FsrRcasCon` and `FsrRcasF`),
  `ffx_fsr1_easu.h`, `ffx_fsr1_rcas.h`, and the approximations in
  `sdk/include/FidelityFX/gpu/ffx_core_gpu_common.h`; the sharpness mapping follows
  `sdk/src/components/fsr1/ffx_fsr1.cpp`.
- Changes: ported from HLSL to WGSL fragment shaders; the gathers replaced with texel loads;
  loads clamped to the valid rectangle; the RCAS limiters made free of NaN; sRGB sources and
  targets handled with the exact sRGB curve. Each WGSL file lists its deviations in its header.
- Licence: MIT, reproduced below and in the header of each ported WGSL file.

## FidelityFX Super Resolution 3.1 (the upscaler)

- Files: every file in `src/shaders/fsr3/` and `src/fsr3/`:

  | Port | Ported from |
  |---|---|
  | `src/shaders/fsr3/common.wgsl` | `ffx_fsr3upscaler_common.h`, `ffx_fsr3upscaler_callbacks_hlsl.h`, `ffx_core_gpu_common.h`, `ffx_core_hlsl.h` |
  | `src/shaders/fsr3/spd.wgsl` | `spd/ffx_spd.h` |
  | `src/shaders/fsr3/prepare_inputs.wgsl` | `ffx_fsr3upscaler_prepare_inputs.h`, `ffx_fsr3upscaler_prepare_inputs_pass.hlsl` |
  | `src/shaders/fsr3/luma_pyramid.wgsl` | `ffx_fsr3upscaler_luma_pyramid.h`, `ffx_fsr3upscaler_luma_pyramid_pass.hlsl` |
  | `src/shaders/fsr3/shading_change_pyramid.wgsl` | `ffx_fsr3upscaler_shading_change_pyramid.h`, `ffx_fsr3upscaler_shading_change_pyramid_pass.hlsl` |
  | `src/shaders/fsr3/shading_change.wgsl` | `ffx_fsr3upscaler_shading_change.h`, `ffx_fsr3upscaler_shading_change_pass.hlsl` |
  | `src/shaders/fsr3/prepare_reactivity.wgsl` | `ffx_fsr3upscaler_prepare_reactivity.h`, `ffx_fsr3upscaler_prepare_reactivity_pass.hlsl` |
  | `src/shaders/fsr3/luma_instability.wgsl` | `ffx_fsr3upscaler_luma_instability.h`, `ffx_fsr3upscaler_luma_instability_pass.hlsl` |
  | `src/shaders/fsr3/accumulate.wgsl` | `ffx_fsr3upscaler_accumulate.h`, `ffx_fsr3upscaler_upsample.h`, `ffx_fsr3upscaler_reproject.h`, `ffx_fsr3upscaler_sample.h`, `ffx_fsr3upscaler_accumulate_pass.hlsl` |
  | `src/shaders/fsr3/rcas.wgsl` | `ffx_fsr3upscaler_rcas.h`, `ffx_fsr3upscaler_rcas_pass.hlsl`, `fsr1/ffx_fsr1.h` (`FsrRcasF`) |
  | `src/fsr3/constants.rs` | `ffx_fsr3upscaler.cpp` (`fsr3upscalerCreate`, `fsr3upscalerDispatch`, `setupDeviceDepthToViewSpaceDepthParams`), `spd/ffx_spd.h` (`ffxSpdSetup`), `fsr1/ffx_fsr1.h` (`FsrRcasCon`) |
  | `src/fsr3/resources.rs`, `src/fsr3/mod.rs` | `ffx_fsr3upscaler.cpp` (the internal resources, the pass order and what each frame binds) |

- Source: AMD FidelityFX SDK v1.1.4: `sdk/include/FidelityFX/gpu/fsr3upscaler/`,
  `sdk/include/FidelityFX/gpu/spd/`, `sdk/include/FidelityFX/gpu/fsr1/`,
  `sdk/include/FidelityFX/gpu/ffx_core*.h`, the pass shaders in
  `sdk/src/backends/dx12/shaders/fsr3upscaler/`, and the host code in
  `sdk/src/components/fsr3upscaler/ffx_fsr3upscaler.cpp`.
- Changes: ported from HLSL to WGSL compute shaders (the 32-bit paths, and SPD's
  workgroup-memory path) and from C++ to Rust; the SPD's last-workgroup step made a second
  dispatch; formats WebGPU cannot store replaced (with half-precision rounding where the SDK
  stores half floats) and the texture atomics made buffer atomics; bounds checks on every load
  and store; the arithmetic D3D defines and WGSL does not (NaN, `rcp(0)`, `pow(0, y)`) written
  out; indexed local arrays written out tap by tap. `src/fsr3/mod.rs` lists every deviation and
  why.
- Licence: MIT, reproduced below and in the header of each ported WGSL file.

## The FidelityFX SDK licence

```text
This file is part of the FidelityFX SDK.

Copyright (C) 2024 Advanced Micro Devices, Inc.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files(the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and /or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions :

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

## FidelityFX FSR 3 frame generation (frame interpolation and optical flow)

- Files: every file in `src/shaders/frame_generation/` except `blit.wgsl` (Ackee's own), and
  every file in `src/frame_generation/`; the pyramids also include the upscaler's
  `src/shaders/fsr3/spd.wgsl` unchanged:

  | Port | Ported from |
  |---|---|
  | `port_common.wgsl` | `ffx_core_gpu_common.h`, `ffx_core_hlsl.h` |
  | `of_common.wgsl`, `of_luma.wgsl` | `opticalflow/ffx_opticalflow_callbacks_hlsl.h`, `opticalflow/ffx_opticalflow_common.h` |
  | `of_prepare_luma.wgsl` | `ffx_opticalflow_prepare_luma.h`, `ffx_opticalflow_prepare_luma_pass.hlsl` |
  | `of_luma_pyramid.wgsl` | `ffx_opticalflow_compute_luminance_pyramid.h`, `ffx_opticalflow_compute_luminance_pyramid_pass.hlsl` |
  | `of_scd_histogram.wgsl` | `ffx_opticalflow_generate_scd_histogram.h`, `ffx_opticalflow_generate_scd_histogram_pass.hlsl` |
  | `of_scd_divergence.wgsl`, `of_scd_finish.wgsl` | `ffx_opticalflow_compute_scd_divergence.h`, `ffx_opticalflow_compute_scd_divergence_pass.hlsl` |
  | `of_search.wgsl` | `ffx_opticalflow_compute_optical_flow_v5.h`, `ffx_opticalflow_compute_optical_flow_advanced_pass_v5.hlsl` |
  | `of_filter.wgsl` | `ffx_opticalflow_filter_optical_flow_v5.h`, `ffx_opticalflow_filter_optical_flow_pass_v5.hlsl` |
  | `of_scale.wgsl` | `ffx_opticalflow_scale_optical_flow_advanced_v5.h`, `ffx_opticalflow_scale_optical_flow_advanced_pass_v5.hlsl` |
  | `fi_common.wgsl`, `fi_vector_field.wgsl`, `fi_spd_common.wgsl` | `frameinterpolation/ffx_frameinterpolation_callbacks_hlsl.h`, `frameinterpolation/ffx_frameinterpolation_common.h` |
  | `fi_reconstruct_and_dilate.wgsl` | `ffx_frameinterpolation_reconstruct_dilated_velocity_and_previous_depth.h`, `ffx_frameinterpolation_reconstruct_and_dilate_pass.hlsl` |
  | `fi_setup.wgsl` | `ffx_frameinterpolation_setup.h`, `ffx_frameinterpolation_setup_pass.hlsl` |
  | `fi_reconstruct_previous_depth.wgsl` | `ffx_frameinterpolation_reconstruct_previous_depth.h`, `ffx_frameinterpolation_reconstruct_previous_depth_pass.hlsl` |
  | `fi_game_motion_vector_field.wgsl` | `ffx_frameinterpolation_game_motion_vector_field.h`, `ffx_frameinterpolation_game_motion_vector_field_pass.hlsl` |
  | `fi_game_vector_field_inpainting_pyramid.wgsl` | `ffx_frameinterpolation_compute_game_vector_field_inpainting_pyramid.h` and its pass |
  | `fi_optical_flow_vector_field.wgsl` | `ffx_frameinterpolation_optical_flow_vector_field.h`, `ffx_frameinterpolation_optical_flow_vector_field_pass.hlsl` |
  | `fi_disocclusion_mask.wgsl` | `ffx_frameinterpolation_disocclusion_mask.h`, `ffx_frameinterpolation_disocclusion_mask_pass.hlsl` |
  | `fi_interpolation.wgsl` | `ffx_frameinterpolation.h`, `ffx_frameinterpolation_pass.hlsl` |
  | `fi_inpainting_pyramid.wgsl` | `ffx_frameinterpolation_compute_inpainting_pyramid.h` and its pass |
  | `fi_inpainting.wgsl` | `ffx_frameinterpolation_inpainting.h`, `ffx_frameinterpolation_inpainting_pass.hlsl`, the UI composition of `FrameInterpolationSwapchainUiComposition.hlsl` |
  | `src/frame_generation/constants.rs` | `ffx_frameinterpolation.cpp` (`frameinterpolationCreate`, `ffxFrameInterpolationPrepare`, `ffxFrameInterpolationDispatch`, `setupDeviceDepthToViewSpaceDepthParams`), `ffx_opticalflow.cpp` (`opticalflowCreate`, `dispatch`), `ffx_fsr3.cpp` (`ffxFsr3DispatchFrameGeneration`), `spd/ffx_spd.h` (`ffxSpdSetup`) |
  | `src/frame_generation/resources.rs`, `src/frame_generation/mod.rs` | the same host files (the internal resources, the pass order and what each frame binds) |

- Source: AMD FidelityFX SDK v1.1.4: `sdk/include/FidelityFX/gpu/frameinterpolation/`,
  `sdk/include/FidelityFX/gpu/opticalflow/`, `sdk/include/FidelityFX/gpu/spd/`,
  `sdk/include/FidelityFX/gpu/ffx_core*.h`, the pass shaders in
  `sdk/src/backends/dx12/shaders/frameinterpolation/` and `.../opticalflow/`, the UI composition
  shader in `sdk/src/backends/dx12/FrameInterpolationSwapchain/`, and the host code in
  `sdk/src/components/frameinterpolation/`, `sdk/src/components/opticalflow/` and
  `sdk/src/components/fsr3/`.
- Changes: ported from HLSL to WGSL compute shaders (the paths for GPUs without wave64 and
  accelerated `msad4`, with 32-bit floats and SPD's workgroup-memory path) and from C++ to Rust;
  the wave operations made workgroup reductions and the lockstep reductions given barriers; the
  last-workgroup steps (SPD's and the scene change's) made dispatches of their own; two races the
  SDK leaves to scheduling ordered (secondary vectors after primary ones, the scene change history
  committed after it is read); texture atomics and the formats WebGPU cannot store made storage
  buffers, with half-precision rounding where the SDK stores half floats; the output's in-place
  read and write replaced by an intermediate texture; bounds checks on every load and store; the
  arithmetic D3D defines and WGSL does not (NaN, `pow(0, y)`, `normalize(0)`) written out; the
  HUD-less UI restoration, distortion field, letterboxing and debug views not ported.
  `src/frame_generation/mod.rs` lists every deviation and why.
- Licence: MIT, the FidelityFX SDK licence reproduced above, and in the header of each ported
  WGSL file.
