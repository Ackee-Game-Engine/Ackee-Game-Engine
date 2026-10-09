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
  caught on the machine it breaks on.

A machine with no GPU of the Full tier (Vulkan, Direct3D 12 or Metal with compute shaders) runs
everything on the CPU. A device that is lost mid-job, or a shader that does not build, falls back
to the CPU for that task, with the reason in the log. Software adapters (llvmpipe, WARP) are
used only with `ACKEE_GPU_SOFTWARE=1`: they are slow, but they check the shaders on a machine
without a GPU.

## What has a GPU path

| Task | GPU path | Promise | `auto` takes it |
| --- | --- | --- | --- |
| Mip chains (box filter, sRGB or linear) | an integer compute kernel with the CPU's sRGB table | the same bytes | yes |
| Block compression (BC7, BC5, BC6H) | `block_compression`'s compute encoders, the same algorithm as its CPU ones | every level within 45 dB PSNR of the CPU's decoded texels | no |

The measured distance from the CPU on the samples' textures (llvmpipe): BC7 51.1 dB at worst
(the blaster ship), BC5 57.2 dB, BC6H the same bytes (the studio sky).

Everything else on the Phase 57 list still runs on the CPU: the IBL prefilter and SH
projection, the sky-exposure and puddle maps, the navmesh's voxelization, opacity micromaps,
terrain generation, scatter and impostors, and baking maps from a high-poly mesh. The
roadmap says which of them is next and why.

## The framework

Every GPU path goes through `ackee_gpu_jobs`:

- One headless device of the Full tier, shared by every tool in a process.
- A kernel is WGSL that starts with `KERNEL_PRELUDE`. It computes item `slice.offset + id.x`
  over a range that the framework splits across dispatches, each waited for, so that no one
  packet of work runs near a driver's timeout. A job split across many dispatches gives the
  bytes of one dispatch, and the tests hold it to that.
- Each task names its `Equivalence`: `Identical`, `Within(tolerance)` in its own measure, or
  `Unverified`. `run` picks the device from the setting and the equivalence. It falls back with
  the reason and, under `--verify`, compares the two results.

The cook cache (`[cook]`'s virtual geometry, micromaps and sky exposure) holds only CPU results
so far: none of the cached tasks has a GPU path yet. A task that gains one adds the device to
its key, so that a GPU cook never serves a CPU parity run.
