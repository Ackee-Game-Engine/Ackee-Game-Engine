# GPU tools

The cook's heavy work can run on the GPU (Phase 57). The CPU stays the reference: it is what a
default cook uses wherever its output is committed, hashed or compared between languages, and
every GPU path is held to it.

## Choosing the device

| Where | How |
| --- | --- |
| `ackee.toml` | `[tools] device = "auto" \| "gpu" \| "cpu"`, `verify = true` |
| `ackee cook`, `ackee package` | `--gpu`, `--cpu`, `--verify` |
| `ackee nav bake` | `--gpu`, `--cpu`, `--verify` (and the bake's time) |
| `ackee pcg run` | `--gpu`, `--cpu`, `--verify` for a [point graph](point-graphs.md) |
| `ackee bake --reflections` | `--gpu`, `--cpu`, `--verify` for the captured cubes' prefilter |
| The editor | `Editor::tool_device`: terrain dabs, the import dialog's previews, packing and mesh maps, captured probes |
| A game | the `ImpostorBaking` resource bakes its models' impostors through the jobs |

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
| Mip chains (box filter, sRGB or linear) | an integer compute kernel with the CPU's sRGB table, a level streamed in bands of 64 MB | the same bytes | yes |
| The import dialog's texture previews | the mip kernel down to 256 texels a side, streamed in bands, so a 16K texture never needs a buffer its size | the same bytes | yes |
| Texture-set packing (ORM, opacity into alpha) | integer channel moves and nearest-texel sampling, the output in bands with only the source rows each reads; a floating-point source stays on the CPU (its sRGB encoding is `powf` in doubles) | the same bytes | yes |
| Block compression (BC7, BC5, BC6H) | `block_compression`'s compute encoders, the same algorithm as its CPU ones | every level within 45 dB PSNR of the CPU's decoded texels | no |
| Sky: GGX prefilter, SH irradiance, an HDRI's sun and lux calibration | `gpu_sky`'s kernels, the CPU's algorithm sample for sample; an HDRI streamed in bands | specular within 1e-4 of the sky's brightest (a few seam texels within 2%), SH within 1e-4 of the largest, the sun within 0.05°, sums within 0.2% | no |
| Sky-exposure maps (rays against the bake's BVH) | one invocation a ray: each box and triangle decision in the GPU's floats where certain, in exact soft floats where not | the same bytes | yes (with DXC on D3D12) |
| Opacity micromaps (each micro-triangle's alpha range) | integer geometry on fixed-point corners, one invocation a micro-triangle; the floats stay on the CPU | the same bytes | yes |
| Baking maps from a high-poly mesh (normal, AO, thickness, curvature, position), from a cage mesh where one is given | one invocation a texel, every ray in the GPU's floats | normals within 0.5° and AO and thickness within two rays on all but 0.5% of texels | no |
| Octahedral impostors (colour and coverage, normal and depth) | one ray a texel against the model's BVH, cut-out texels passed over, textures sampled trilinearly from their mips | colour, normal and depth within 3, 3 and 1 steps of 255 on all but 0.5% of covered texels | no |
| A captured reflection probe's prefilter | the sky's GGX prefilter and SH projection (above); the cube is drawn by the renderer either way | the sky's tolerances | no |
| A generator graph over a whole terrain (noise, erosion, rivers) | Phase 51b's kernels over every sample at once, the water routed on the CPU | every height within 1/256 of the range | no |
| Terrain height dabs (raise, lower, smooth, flatten) | one invocation a vertex, in exact soft floats; the CPU keeps the tiles and the undo | the same heights | no: the editor's `tool_device` must be `Gpu` |
| A point graph's point-wise nodes | one invocation a point, in exact soft floats | the same bytes | no: measured slower than the worker pool; `--gpu` takes it |
| Navmesh rasterization (heightfield spans) | one invocation per triangle of a tile, in exact soft floats (`SOFT_F32`) | the same bytes | no: measured no faster than the worker pool; `--gpu` takes it |
| Navmesh filters (low obstacles, ledges, low ceilings) | one invocation a column of a batch of tiles, in integers | the same bytes | no: the pool filters faster than the spans reach the GPU; `--gpu` takes it |

The measured distance from the CPU on an RTX 4070 (worst level, decoded texels; BC6H over its
whole range, as `log2(1 + v)`): BC7 58.1 dB (D3D12) and 65.1 dB (Vulkan) on the blaster
nebula, BC5 62.5 dB on the portrait's normal map, BC6H 66.7 dB on the studio sky. The full
table, with times, is in the roadmap's Phase 57b.

Everything else on the Phase 57 list still runs on the CPU: the puddle mask, the navmesh's
regions, contours and polygons, meshlets and virtual geometry (measured, and not worth moving
or not identical), Poisson-disk scatter (sequential and turning on `sinf`, so it could not be
the same bytes), and the noise, ramp and paint brushes. The roadmap's Phase 57 says why for
each. A navmesh bake is mostly regions, contours, polygons and detail: on a 4 × 4 km terrain
rasterizing and filtering are 8% of the CPU's bake, so no GPU can make the whole bake more than
about 1.08 times faster while those stay on the CPU.

Kernels of exact arithmetic (the navmesh, the sky-exposure map, terrain dabs) and the block,
mesh-map and impostor encoders need DXC on Direct3D 12; with FXC they fall back to the CPU at
once.

## Impostors and probes

An impostor's atlas is baked by the renderer when its model loads (Phase 51g), or, with the
`ImpostorBaking` resource, by `ackee_bake::impostor` from the model's file -- on the CPU, the
reference, or on the GPU with `gpu` -- and handed to the renderer with
`Renderer::impostor_from_atlas`, which makes its mips as its own bake does. The two bakes lay the
atlas out the same way and agree to within a texel along the silhouette (8 of 45,698 texels on
the test tree, none of the rest more than three steps apart). An entity drawn from levels of
detail keeps the renderer's bake, which is the only one with its last level.

A captured reflection probe is drawn by the renderer from the probe's centre on either device:
there is no CPU renderer to hold it to, and the capture is meant to be the scene as the
renderer draws it. Its prefilter into a cooked environment is the tool job: `ackee bake
--reflections --gpu` prefilters on the GPU and `--verify` holds it to the CPU's, whose bytes
are written.

## Maps from a high-poly mesh

The mesh-map baker is offered in two places besides the library call:

- **The import dialog.** A model's settings have *Bake maps from a high-poly mesh*: the
  high-poly model (read with the import's scale and up axis), an optional cage mesh (the model
  moved out round the high-poly one, the same vertices and triangles), the size, the ray
  distance when there is no cage, the occlusion rays and which maps. The import writes
  `<name>_normal.png`, `_ao.png`, `_thickness.png`, `_curvature.png` and `_position.png` (16-bit,
  over the box the notes give) beside the model, and `<name>_baked.material.ron` wearing the
  normal and occlusion maps over the model's base colour. The settings file records it, so a
  reimport bakes again. It runs on the editor's tool device: the CPU by default, the GPU about
  twenty times faster with `gpu`.
- **The character creator.** `BakeOptions::level_maps` bakes each level of detail a normal map
  of the full-detail mesh onto its own UVs, so what the simplifier took out of the shape comes
  back as shading. It is baked on the CPU, so a character stays byte-identical.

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

The cook's caches never let a GPU cook serve a CPU parity run. Built virtual geometry, micromaps,
sky exposure and navigation are cached without the device, because every GPU path among them gives
the CPU's bytes; the incremental cook's cache of whole files adds the GPU's name to its keys under
`gpu`.
