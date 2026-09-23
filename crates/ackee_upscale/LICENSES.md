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
