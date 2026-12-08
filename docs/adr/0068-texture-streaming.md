# ADR 0068: Texture streaming by feedback, per mip level, under a budget; sampler feedback measured and left out

- **Status:** Accepted (Phase 28i)
- **Date:** 2026-10-03

## Context
Fogbound's presets do not fit the cards they are for. High uses 6.8 GB against its 6.2 GB budget
and Medium 6.6 GB against 4.2 GB (`docs/perf.md`, *Veilwood's frame*, *Memory*), and textures are
the larger share. `texture_quality` (ADR 0071) halves every texture everywhere; what a scene
needs is each texture at the size the frames draw it — the near wall's finest levels, the far
hillside's tails — under a budget the preset sets.

wgpu has no sparse (tiled) textures and no way to make a level of a live texture appear or
disappear, and a pack entry is read whole. Every material sample goes through
`material_map` (`common/material.wgsl`) with explicit, biased gradients, so the level a pixel
samples can be worked out where it is sampled. Virtual geometry (ADR 0036) already streams pages
from GPU requests read back a frame or two late, and holds a fixed-step run to the frame counter
(`Renderer::set_deterministic_streaming`). D3D12 has sampler feedback (`MIN_MIP` feedback maps
written by `WriteSamplerFeedback`, decoded by `ResolveSubresourceRegion`), which the roadmap asked
to try as an accelerator for the feedback pass, kept only if it measured cheaper.

Everything that does not ask for streaming has to draw what it drew, byte for byte; a run that
must reproduce itself has to stream the same levels on the same frames, synchronous or with the
render thread, on one worker or many; the Downlevel tier does not stream.

## Decision

### The format: a tail inline, the levels above it as side entries
`ACKTEXTR` version 2 is a streamed texture: its size, encoding, the levels of 128 texels a side
and under inline (the **tail**), and the byte size and content hash of each level above it. Those
levels are side entries of the pack, `<texture>.m<level>`, or `<model>.i<image>.m<level>` for an
image inside a cooked model (image kind 2). The cook writes it for every material texture at least
`stream_min_size` (256) on its larger side (`[cook] stream_textures`, on by default); a smaller
texture, or one that would not keep whole BC blocks at the top of its tail, is version 1 as it
always was. `PackWriter` stores two identical entries once, both index rows pointing at one copy,
so a kit's atlas inside every piece, or a level of detail's textures beside its model, cost one
copy of each level. `TextureData::Streamed` carries the tail and a `MipSource`: the pack's side
entries, or levels already in memory — what a loose PNG or a texture cooked at load streams from.

### Residency: whole textures, swapped under the same handle
A streamed texture is a real wgpu texture holding its levels from a resident **top** down to 1×1.
A change of residency makes a new texture of the new run: the levels just read and the tail are
written into it at once (no frame reads a texture made a moment ago), the levels it keeps are
copied out of the texture it replaces by the frame that carries the swap
(`GpuWrites::copy_texture`), and the new texture takes the old one's place in the pool under the
same handle. A per-texture reverse index (`TextureUsers`) builds again the materials that sample
it, since a bind group holds its view; the ray scene's table follows the pool. At most sixteen
swaps a frame. Rejected: one texture with every level and a clamped `min_lod` (or a view of the
levels wanted) saves nothing — the memory is the texture's — and per-tile residency needs the
sparse textures wgpu does not have.

The tail is never evicted, so a material always samples something. The Downlevel tier, a GPU
without BC textures and the editor do not stream: the texture loads whole. `texture_quality` and
the device's size limit are a **floor** the streamer never reads above.

### Feedback: the finest level per texture, from the main camera's forward pass
The material uniform carries, per map, the texture's streamer slot and resident top. Built with
`TEXTURE_FEEDBACK` (only once something streams; until then the shaders are the text they were),
the forward pass's fragment shaders work out, for one pixel in sixteen (a different one each
frame, turned per 4×4 block), the level each streamed map is sampled at — from the same biased
gradients the sample uses, with 16× anisotropy modelled as the sampler's whole number of taps
(the ratio of the footprint's axes, rounded up, a twentieth forgiven) — and write `32 - level`
with an `atomicMax` (after an `atomicLoad`) into one word per texture. A quarter of a level finer
is asked for. Only the main camera's frame uniform turns it on; shadows, probes and reflections
never write. The words are cleared as a frame starts, copied out at its end into a ring of four
readback buffers and mapped after the submit; the assets half takes frame F's words while it reads
frame F + 2.

A fragment shader that writes a storage buffer has its depth test moved after it unless it says
otherwise, which over the pre-pass's depth (`depth_reuse`) would shade hidden fragments and read
in hidden surfaces' textures. The pipelines that draw over the pre-pass's depth therefore use
entry points with `@early_depth_test(force)` (`fs_main_early` and the rest), which write no depth
and so draw the same picture; Vulkan has the attribute, and D3D12 has it through the vendored
wgpu-hal (`third_party/PATCHES.md` entry 4). Forced early depth needs `SHADER_EARLY_DEPTH_TEST`,
which the renderer asks for where the adapter has it; the feedback buffer is a ninth storage
buffer in the fragment stage, which the renderer asks for up to sixteen of.

### Decisions: the streamer
`TextureStreamer` (`texture_streaming.rs`) is free of wgpu. Per update it takes the feedback (each
texture's wanted level, clamped to its floor and tail), finishes the reads that arrived, evicts to
the budget, starts reads and returns the swaps due:

- **reads** go to the texture furthest from what it wants, weighted by how many of the last eight
  updates saw it, then the most recently seen, then by slot; a texture must want a finer level for
  two updates running (hysteresis); at most sixteen reads in flight and 48 MiB started an update;
  a read that cannot have everything takes as many levels as fit;
- **evictions** take one level at a time: levels finer than their texture now wants first, then
  the least recently seen texture's top, never a texture being read, never a tail;
- **the budget** counts resident levels as they will be after the evictions decided, reads in
  flight, and reads arrived and waiting for their swap.

Every decision walks slots in order and breaks ties by slot. With deterministic streaming, the
update waits for frame F - 2's feedback and for the reads it starts, so a fixed-step run streams
the same levels on the same frames however the disk, the GPU or the workers ran; the render thread
draws with the same feedback the synchronous renderer does, since frame F - 2's draw has finished
when F is read.

### The setting
`texture_budget_mb` among the scalability settings (0, the default, streams nothing), by name with
the read-only `texture_resident_mb` and `texture_streaming_active`, without an ABI minor (the
named-settings table is data). Turning it on or off takes hold at the next scene load (the render
cache reloads textures across the change, as for `texture_quality`); a new budget over one that is
on applies at the next frame. `Renderer::settle_texture_streaming` finishes what is in flight for
tools and tests; `Renderer::texture_bytes` and `render.stats` report what textures take.

### Sampler feedback: measured, and left out
`examples/sampler_feedback_probe.rs` measures it on raw D3D12 (wgpu has no feedback textures):
sixteen 1024² textures on a floor seen in perspective, the plain draw, the portable pass, and
`WriteSamplerFeedbackGrad` into `MIN_MIP` maps with their clears, resolves and copies, on an RTX
4070 (tier 0.9). At 1920×1080 the portable pass cost 0.016 ms over the plain draw and sampler
feedback 0.097 ms (0.041 in the draw, 0.056 after it); at 3840×2160 0.044 ms against 0.190 ms;
writing every pixel, 0.042 against 0.137 ms. The CPU's side was 0.012-0.016 ms against
0.054-0.068 ms. The two agreed on the level 90% of the time at 1080p and 93% at 4K, the portable
pass finer in nine of ten of the rest and, with its quarter-level margin, never coarser. The bar was 0.15 ms or 30% cheaper on
the GPU, at most 0.1 ms more on the CPU and the same level 99% of the time; sampler feedback is
slower, and the levels cannot agree to 99% because the hardware's anisotropic level is its own.
The portable pass stays on every backend; the probe stays as the measurement.

## Consequences
- With no budget, nothing changes: the shaders, the uploads and every frame are what they were
  (`tests/texture_streaming.rs`, and parity). Packs cooked from now on split their large textures;
  a reader from before Phase 28i refuses them (version 2, image kind 2) rather than drawing them
  without their levels.
- With a budget, a texture's finest levels arrive two to four frames after a frame first samples
  it, so a cut to a close-up is soft for a moment. A texture seen only in a reflection, a probe or a
  shadow keeps its tail until the main view draws it.
- The first texture to stream builds every pipeline again with the feedback (once a run: 6.4-7.2 s
  on Vulkan with the pipeline cache warm, 23 s on D3D12 with DXC's cache cold for the new shaders).
- Settled, the feedback costs the forward pass 0.01-0.03 ms of GPU at 1080p and 4K. A swap is a
  texture made and its materials built again: 0.05-0.2 ms of the main thread a frame on average
  while a camera flies through a scene, with frames up to about 1.1 ms (`docs/perf.md`).
- Per mip level, not per tile: a terrain-sized texture seen at one corner keeps its whole level.
  Sparse residency waits for a wgpu that has it.
