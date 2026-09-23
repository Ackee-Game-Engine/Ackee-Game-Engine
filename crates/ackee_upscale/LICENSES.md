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
