# GPU tools

The cook's heavy work can run on the GPU (Phase 57). The CPU stays the reference: it is what a
default cook uses wherever its output is committed, hashed or compared between languages, and
every GPU path is held to it.

## Choosing the device

| Where | How |
| --- | --- |
| `ackee.toml` | `[tools] device = "auto" \| "gpu" \| "cpu"`, `verify = true` |
| `ackee cook`, `ackee package` | `--gpu`, `--cpu`, `--verify` |

- **`auto`** (the default) takes the GPU for a task whose GPU path gives the CPU's bytes, and
  the CPU for the rest. A default cook is therefore the same pack on every machine, with a GPU
  or without one.
- **`gpu`** takes the GPU for every task with a GPU path, including those held to the CPU only
  within a tolerance. The pack's bytes and hashes then depend on the machine, so a project's
  parity runs and committed hashes keep the default.
- **`cpu`** never touches the GPU.
- **`--verify`** runs both, fails the cook where the GPU's result is further from the CPU's
  than the task allows, and packs the CPU's result. It is how a driver that breaks a path is
  caught on the machine it breaks on. A verification whose GPU half did not run -- no GPU, a
  device lost, a shader the driver rejects, a job too large for the device -- fails too, saying
  it compared nothing: it is never reported as a pass.

A machine with no GPU of the Full tier (Vulkan, Direct3D 12 or Metal with compute shaders) runs
everything on the CPU. A device that is lost mid-job, a shader that does not build, or a job
larger than the device's largest buffer falls back to the CPU for that task, with the reason in
the log. On Direct3D 12 the block encoders need DXC (`WGPU_DX12_COMPILER=dxc`, or
`dxcompiler.dll` where Windows finds it): with FXC, wgpu's fallback, textures stay on the CPU.
Software adapters (llvmpipe, WARP) are used only with `ACKEE_GPU_SOFTWARE=1`: they are slow, but they check the shaders on a machine
without a GPU.

## What has a GPU path

| Task | GPU path | Promise | `auto` takes it |
| --- | --- | --- | --- |
| Mip chains (box filter, sRGB or linear) | an integer compute kernel with the CPU's sRGB table | the same bytes | yes |
| Block compression (BC7, BC5, BC6H) | `block_compression`'s compute encoders, the same algorithm as its CPU ones | every level within 45 dB PSNR of the CPU's decoded texels | no |
| Sky: GGX prefilter, SH irradiance, an HDRI's sun and lux calibration | `gpu_sky`'s kernels, the CPU's algorithm sample for sample; an HDRI streamed in bands | specular within 1e-4 of the sky's brightest (a few seam texels within 2%), SH within 1e-4 of the largest, the sun within 0.05°, sums within 0.2% | no |
| Sky-exposure maps (rays against the bake's BVH) | one invocation a ray: each box and triangle decision in the GPU's floats where certain, in exact soft floats where not | the same bytes | yes (with DXC on D3D12) |
| Opacity micromaps (each micro-triangle's alpha range) | integer geometry on fixed-point corners, one invocation a micro-triangle; the floats stay on the CPU | the same bytes | yes |
| Baking maps from a high-poly mesh (normal, AO, thickness, curvature, position) | one invocation a texel, every ray in the GPU's floats | normals within 0.5° and AO and thickness within two rays on all but 0.5% of texels | no |
| A generator graph over a whole terrain (noise, erosion, rivers) | Phase 51b's kernels over every sample at once, the water routed on the CPU | every height within 1/256 of the range | no |
| Terrain height dabs (raise, lower, smooth, flatten) | one invocation a vertex, in exact soft floats; the CPU keeps the tiles and the undo | the same heights | no: the editor's `tool_device` must be `Gpu` |
| Navmesh rasterization (heightfield spans) | one invocation per triangle of a tile, in exact soft floats (`SOFT_F32`) | the same bytes | no: measured no faster than the worker pool; `--gpu` takes it |

The measured distance from the CPU on an RTX 4070 (worst level, decoded texels; BC6H over its
whole range, as `log2(1 + v)`): BC7 58.1 dB (D3D12) and 65.1 dB (Vulkan) on the blaster
nebula, BC5 62.5 dB on the portrait's normal map, BC6H 66.7 dB on the studio sky. The full
table, with times, is in the roadmap's Phase 57b.

Everything else on the Phase 57 list still runs on the CPU: the puddle mask, the navmesh's
filters, regions and polygons, meshlets and virtual geometry (measured, and not worth moving or
not identical), Poisson-disk scatter, and the noise, ramp and paint brushes. Impostors and
captured reflection probes already render on the GPU through the renderer. The roadmap's
Phase 57 says why for each.

Kernels of exact arithmetic (the navmesh, the sky-exposure map, terrain dabs) and the block and
mesh-map encoders need DXC on Direct3D 12; with FXC they fall back to the CPU at once.

## The framework

Every GPU path goes through `ackee_gpu_jobs`:

- One headless device of the Full tier, shared by every tool in a process.
- A kernel is WGSL that starts with `KERNEL_PRELUDE`. It computes item `slice.offset + id.x`
  over a range that the framework splits across dispatches, each waited for and timed: the next
  dispatch of a kernel is sized to take about 100 ms at the rate the last one ran, so that no
  one packet of work runs near a driver's timeout (two seconds on Windows). A job split across
  many dispatches gives the bytes of one dispatch, and the tests hold it to that.
- Buffers are checked against the device's limits before they are made, and everything a job
  makes is under error scopes, so a job the device cannot take is a fallback, not a crash.
- `SOFT_F32` is IEEE single precision in WGSL's integer operations, for a path that must give
  the CPU's bytes: a GPU's own floats fuse multiplies and adds, divide to 2.5 ulp and may flush
  subnormals, so the same arithmetic in them is close but not the same. It is held to the
  CPU's bits on half a million pairs of values for every operation.
- Each task names its `Equivalence`: `Identical`, `Within(tolerance)` in its own measure, or
  `Unverified`. `run` picks the device from the setting and the equivalence. It falls back with
  the reason and, under `--verify`, compares the two results.

The cook cache (`[cook]`'s virtual geometry, micromaps and sky exposure) holds only CPU results
so far: none of the cached tasks has a GPU path yet. A task that gains one adds the device to
its key, so that a GPU cook never serves a CPU parity run.
