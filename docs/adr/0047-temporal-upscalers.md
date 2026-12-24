# ADR 0047: Temporal upscalers: one pass where the frame changes size, and a port we own

- **Status:** Accepted; the extra submission a DLSS frame made superseded by
  [ADR 0076](0076-the-engines-own-changes-to-wgpu-hal.md)
- **Superseded in part by [ADR 0149](0149-nvidia-streamline.md):** DLSS and Ray Reconstruction go
  through NVIDIA Streamline, and the `ackee_ngx` shim described here is gone
- **Date:** 2026-09-23

## Context
Phase 22: the renderer stops drawing every pixel it shows.

Before this the renderer had `render_scale` (Phase 19, ABI 1.11), and below 1 the composite
stretched the frame to the window with a linear filter. TAA resolved at the render size before
that stretch, so a scene drawn at two thirds of the window was a TAA frame at two thirds,
blurred up. Shipped games do something else: they draw at a fraction of the output with a
jitter that moves every frame, and a temporal upscaler reconstructs the output from the
jittered frames, their depth and their motion. Three such upscalers matter — AMD's FSR, which
is open source and runs on any GPU; NVIDIA's DLSS, which is closed and runs on RTX GPUs; and
Intel's XeSS — and every engine that ships one ships at least two of them.

Four things constrain how Ackee takes one on, and they pull in different directions.

**The determinism promise.** A scene replays: same input, same bytes, C++ against Rust,
dynamic against packaged ([ADR 0014](0014-physics-snapshots-and-determinism.md)). An upscaler
keeps a history, and a history is state the frame depends on. If that state is ours, a frame
drawn twice is the same frame twice and the upscaler can take part in parity. If it is a
vendor's, it cannot: DLSS's output belongs to the driver and its trained model and can change
with either.

**The free-tools rule.** Samples, content and the tools the engine depends on are free
(the roadmap's rules for Phase 6 onward). The DLSS SDK costs nothing but is closed, and its
libraries come under NVIDIA's licence. It can be optional; it cannot be required.

**wgpu owns the device.** Every vendor SDK is written against D3D12 or Vulkan objects. wgpu 30
hands those out through `as_hal`, and it does not let raw commands and its own share a command
encoder.

**Two tiers and a wasm check.** A Downlevel (WebGL2-class) device has no compute and no storage
buffers, and every runtime crate must build for `wasm32-unknown-unknown`.

## Decision

### One crate, one interface, the engine's conventions
`ackee_upscale` holds every upscaler and depends on wgpu and nothing of the engine's, so the
renderer chooses one without the upscalers knowing about render graphs, materials or tiers.
Each takes the same `UpscaleInputs` and records into the caller's command encoder
(`Upscaler::record(device, queue, encoder, inputs)`):

- **Colour**: linear HDR `Rgba16Float` at the render size, before exposure and tonemapping,
  drawn with the jittered projection.
- **Depth**: device depth in `R32Float`, 0 near and 1 far, not reversed.
- **Motion**: `Rg16Float` NDC, current minus previous, jitter removed, +y up.
- **Jitter**: the projection's offset in render pixels, +y up.
- **Reactive and transparency masks**: `R8Unorm`, optional.
- **Output**: `Rgba16Float` at the output size, still linear HDR.

These are the renderer's own conventions, and each upscaler converts them to what its
algorithm expects: FSR's motion is `motion * (-0.5, 0.5)` in UV, NGX's is
`motion * (-render_width / 2, +render_height / 2)` in pixels with its jitter's y negated. The
tests feed each upscaler the wrong sign on purpose and require it to score worse, because a
sign convention that is off by one flip still produces a picture.

`Quality` is Native (1×), Quality (1.5×), Balanced (1.7×), Performance (2×) and Ultra
Performance (3×) per axis. `jitter_phases` is `8 × (output / render)²`, eight at the output size,
as both the FSR and the DLSS integration guides ask; `mip_bias` is `log2(render / output)`. A
plain bilinear stretch sits beside them as the reference the others are measured against.

`Upscaler` asks for `MaybeSend` rather than `Send`: `Send` on native targets and nothing on
wasm32, where wgpu's WebGPU objects are not `Send`. That keeps the crate in the wasm check
while the renderer can still hand an upscaler across threads wherever wgpu lets it.

### FSR 3.1, ported to WGSL rather than linked
The portable path is AMD's FidelityFX FSR 3.1 upscaler, from the FidelityFX SDK 1.1.4 (MIT),
ported to WGSL compute: the SDK's passes in the SDK's order — prepare inputs, luma pyramid,
shading change pyramid, shading change, prepare reactivity, luma instability, accumulate (or its
sharpening variant) and RCAS — with the SDK's per-frame host arithmetic in Rust. It runs on
every GPU the Full tier runs on, NVIDIA, AMD and Intel alike, through Vulkan and D3D12 with the
same code.

**It is our shader and our history.** That is the whole reason for porting rather than linking,
and it is what parity needs: two renderers draw identical FSR frames, a reset equals a fresh
instance, and `villa_fsr` in `samples/parity.toml` is byte-identical between C++ and Rust,
dynamic and packaged.

The port follows the SDK's arithmetic and changes only what WGSL makes it change, and
`crates/ackee_upscale/src/fsr3/mod.rs` lists each change with its reason:

- **SPD takes its non-wave path, and its last-workgroup step is a second dispatch.** The SDK
  hands the tiles' results to whichever workgroup finishes last through an atomic counter and a
  `globallycoherent` texture; WGSL promises no coherence between workgroups in a dispatch.
- **Formats WebGPU cannot store are widened** and the values rounded to half precision in the
  shader where the SDK keeps half floats, so the arithmetic sees the numbers the SDK's would.
- **The depth `InterlockedMin` on a texture is an `atomicMax` on a buffer** of the distance
  below 1.0: WebGPU has no texture atomics, the flipped value orders the same, and a zeroed
  buffer is the SDK's clear value.
- **Every load and store is bounds-checked**, because D3D reads zero and drops writes outside a
  resource and WGSL leaves both to the implementation; the arithmetic D3D defines and WGSL does
  not (`rcp(0)`, `pow(0, y)`, `log(0)`, a NaN that fails every comparison) is written out.
- **The Lanczos kernels are the ones the SDK compiles for every GPU but wave32/64 AMD ones**,
  which get a lookup table instead.
- **A reset rebuilds the context**, as destroying and re-creating the SDK's would.

Against an 8×8 supersampled truth, Quality scores SSIM 0.947 (bilinear 0.832) and Performance
0.914 (0.626), with no trail behind a moving disk. It costs 2.42 ms from 1440p to 4K and 0.61 ms
from 720p to 1080p on the RTX 4070; in the renderer, against native TAA at Quality, it scores
SSIM 0.9932 (the bilinear stretch 0.9848) and the upscale pass costs 0.62 ms at 1080p.

**One workaround belongs to naga, not to FSR.** naga 30's HLSL backend writes a
`NagaRWDimensions2D` helper once per storage *format* but names it by element *type*, so two
storage formats sharing one (`rg32float` and `rgba16float`) define it twice, and FSR 3's
prepare-inputs pass failed to compile under FXC and DXC alike. No shader in the FSR 3 or frame
generation ports asks a storage texture its size any more: each write is bounds-checked against
the size its constants already carry. The Vulkan outputs are byte for byte what they were, and
`crates/ackee_upscale/tests/dx12_pipelines.rs` creates every pipeline of FSR 3, frame generation
and FSR 1 on D3D12 with FXC and with DXC, so the next such bug is a test failure rather than a
black window.

### FSR 1 on Downlevel, after the tonemap
A WebGL2-class device cannot run a temporal upscaler: it has no compute and no storage. It gets
FSR 1 instead — EASU, an edge-adaptive spatial upscale, and RCAS, a contrast-adaptive sharpen —
as two fragment passes ported from the SDK's 32-bit paths. EASU reads its twelve texels with
`textureLoad`, because GLSL ES 3.00 has no `textureGather`; RCAS runs with denoise on, as the
SDK's pass does; the constants are set up on the CPU.

FSR 1 is not an `Upscaler`: it keeps no history and needs no depth, motion or jitter, and its
filters expect perceptual colour in 0 to 1. So it runs on the tonemapped image. On Downlevel —
and on a Full device that cannot run a temporal upscaler — `anti_aliasing` FSR or DLSS draws the
scene at the quality mode's scale **with TAA**, and FSR 1 replaces the composite's stretch. That
scores SSIM 0.942 against native where the stretch scores 0.914, restores 86 % of the edge
contrast at 0.67 scale where the stretch keeps 60 %, matches a CPU copy of the SDK code within
one step of 1/255, and costs about 0.1 ms from 720p to 1080p.

### DLSS through a shim loaded at run time
DLSS Super Resolution, DLAA, Ray Reconstruction and Frame Generation reach NGX through
`ackee_ngx`, a `cdylib` with a C interface of Ackee's own (`crates/ackee_ngx/include/ackee_ngx.h`).
When `DLSS_SDK` names NVIDIA's DLSS SDK at build time, its C++ half is compiled against the SDK's
headers and linked with the SDK's `nvsdk_ngx_d.lib` (the `/MD` build, matching Rust's C
runtime); without it the crate builds as a stub whose `ackee_ngx_version()` is 0. **No NVIDIA
header, library or DLL is in the repository.**

`ackee_upscale::dlss` loads the shim with `libloading` from `ACKEE_DLSS_DIR` or beside the
executable, and the shim's NGX finds `nvngx_dlss.dll` (and `nvngx_dlssd.dll`, `nvngx_dlssg.dll`)
beside it. `scripts/fetch-dlss.ps1` copies the production libraries and the SDK's licence out of
an SDK the user downloaded; `ackee package` carries them into Windows games when they are there.
The shim's interface is versioned and additive — 1 is Super Resolution and DLAA, 2 adds Ray
Reconstruction, 3 adds Frame Generation (4 to 6 came later: the game's project id, the render
presets, and ADR 0076's D3D12 evaluations into a list the caller gives) — so a caller checks the version before looking the newer
functions up and an older shim still serves what it has.

**A shim rather than a Rust FFI over NGX**, because NGX is not a C library with an import
library. Its entry points come from a static library that finds the driver's NGX core, and its
evaluation helpers are inline C++ in its headers that fill parameter maps by name. Binding that
from Rust would mean re-implementing both; compiling sixteen hundred lines of C++ against the
real headers means NVIDIA's code does what NVIDIA's code does.

**What the shim costs a player's machine.** As built, `ackee_ngx.dll` imports `msvcp140.dll` and
`vcruntime140_1.dll` — from NVIDIA's static library, since the shim's own code uses nothing of
the C++ standard library — so DLSS needs the Microsoft Visual C++ Redistributable, which a Rust
executable alone does not. Where it is missing the shim does not load, and the game upscales with
FSR as it would on any other machine.

### One extra submission a frame
*Update 2026-12-08:* no longer: since [ADR 0076](0076-the-engines-own-changes-to-wgpu-hal.md)
(2026-10-03) NGX's commands are recorded into a command buffer of their own that is spliced into the
frame, so a DLSS frame is one submission. What follows is the path kept for a shim older than
interface 6 on D3D12 and for `ACKEE_DLSS_SPLICE=off`.

wgpu 30 cannot interleave raw backend commands with its own in one encoder, and its D3D12
encoder has no accessor for the raw command list. So a DLSS `record`:

1. records a one-workgroup compute pass into the caller's encoder that binds the inputs as
   sampled textures and the output as a storage texture — the only way to make wgpu leave them
   in the states NGX requires, since wgpu leaves a resource in its last use's state;
2. swaps the caller's encoder for a fresh one and submits the old one;
3. evaluates — on D3D12 into a command list of the shim's own executed on wgpu's queue, on
   Vulkan into the raw command buffer of a separate wgpu encoder (`as_hal_mut`) that is then
   submitted; NGX restores every resource's state, so wgpu's tracking stays true;
4. records the same compute pass into the fresh encoder, so wgpu's next submission is the last
   use of the textures and none is freed while NGX may still read it.

The caller's work recorded before the upscale is submitted early. That is one extra queue
submission a frame and changes nothing else. At 1080p Quality the DLSS upscale costs 0.78 ms
with that submission included, against FSR 3's 0.62 ms.

### DLSS is asked for, never assumed
A renderer only goes near the shim when the process asked for DLSS before creating it:
`ackee_render::allow_dlss(true)`, which the windowed player calls for the game on screen, or
`ACKEE_DLSS=on`. The editor, headless runs, `ackee render`, screenshots, parity and every test
that does not ask create their instance and device exactly as a machine without the shim does,
and load nothing.

Two reasons, and the second was learned the hard way. **On Vulkan, DLSS changes how the device
is made**: NGX needs instance and device extensions that can only be enabled at creation, so a
renderer that might run DLSS is a different renderer from birth, and a shim that happens to sit
beside a test binary must not change what a test draws. **And creation must never stall.** A
first version built a throwaway instance to look at the adapter before making the real one for
DLSS; with every renderer beside the shim taking that path, the parallel test suite — ten tests
creating renderers at once — hung for good in most runs. The throwaway instance is gone, a
renderer that did not ask stays off the path altogether, and everything that calls into the shim
or creates a Vulkan instance or device for NGX takes one process-wide lock. On D3D12 NGX takes
wgpu's device as it is, so asking only lets the capability be probed.

`RenderCaps::dlss` is a capability axis on top of Full, like ray queries: asked for, the Full
tier, an NVIDIA adapter on Vulkan or D3D12, the shim loadable, and on Vulkan a device carrying
NGX's extensions. `ACKEE_DLSS=off` refuses it and `why_no_dlss` says in the log what was
missing. The editor, which never asks, answers "could the player run DLSS here" for its
Upscaling card from the adapter and the shim alone, without a device.

### DLSS draws at NGX's size, and falls back rather than fails
DLSS draws at the render size NGX recommends for the quality mode (427×240 for Quality at
640×360) unless a scale was set by name, which has the last word up to 1. The feature is created
at the recommended size and evaluated at whatever size inside the mode's range the renderer drew
at. The exposure goes in as a 1×1 `R32Float` texture, which NVIDIA's programming guide prefers to
DLSS's own metering. `sharpness` is ignored: NGX's sharpening is deprecated.

If DLSS cannot be created the renderer falls back to FSR 3 **for good** and says so once; if a
frame fails, it draws with the bilinear stretch until the mode changes. A player who asked for
DLSS on a machine without it gets the portable FSR, and `upscaler_available_dlss` is there to
tell a menu so beforehand.

DLSS is checked against golden images with a tolerance, never byte parity: SSIM 0.9993 against
native TAA at Quality and 0.9997 for DLAA, on Vulkan and on D3D12.

### The render and output sizes split at the upscale
In upscale mode — `anti_aliasing` FSR or DLSS on a device that can run a temporal upscaler —
the frame is two frames:

- **At the render size:** the depth and motion pre-pass, which is forced on; shadows, the
  forward pass, ambient occlusion, reflections, volumetrics, subsurface scattering, depth of
  field and motion blur.
- **The upscale**, in place of TAA's resolve. TAA does not run and its history is left alone,
  so switching back finds it as it was.
- **At the output size:** bloom, the exposure meter, the composite (tonemap, grade, film
  effects), FXAA if asked for, and the UI. The upscale writes an output-size HDR texture that
  these read one to one.

What the upscaler needs that a TAA frame does not have, the renderer makes
(`ackee_render::upscaling`):

- **A vector at every pixel.** The pre-pass writes motion only where geometry was drawn; the
  sky's camera motion is filled in after the lens effects.
- **Reactive and transparency masks.** Particles, precipitation, hair strands and `Transparent`
  materials are drawn after the opaque scene with no motion vectors of their own, and an
  upscaler that reprojected them by the surface behind them would smear them into trails. So the
  forward pass is **split after the opaque scene and its sky**, a copy of that colour is kept,
  and after the hair's resolve the two masks are derived from what the transparent passes
  changed. No emitter, material or pass had to learn to write a mask.
- **A mip bias.** Textures are sampled as sharply as they would be at the output size:
  `log2(render / output)` rides in the engine's own `vec4` after the global material parameters
  (`EngineParameters`), so a change is four floats and rebuilds no bind group. **Shadow maps
  are not biased**: they are drawn at their own resolution, which the output size has nothing
  to do with.
- **A longer jitter.** The Halton cycle grows with the ratio, as `jitter_phases` says.

**The camera effects run before the upscale, at the render size.** Depth of field and motion
blur read the pre-pass's depth and motion, which are at the render size; after the upscale they
would be reading render-sized depth against an output-sized frame. Unreal runs its depth of field
before TSR too. Its motion blur runs after, at the output size, and that is left for later here.

**Settings.** `AntiAliasing` gains `Fsr` and `Dlss` rather than becoming a new `Upscaler` enum
beside it: an upscaler *replaces* TAA, so "TAA with FSR" would be a pair of settings that
contradict each other, and `anti_aliasing` was already a setting by name, 0 to 2, that saved
options and recorded replays mean something by. It takes 3 and 4 now. `upscaler_quality` and
`sharpness` (0.8 by default, the FidelityFX samples') are blended settings like it, so a render
volume can change them; scenes and volume profiles carry them with defaults that are left out of
the file, so every scene, profile and report written before stays byte for byte what it was.
`upscaler_available_fsr` and `upscaler_available_dlss` are read-only. **No ABI minor**: ABI
1.11's settings by name carry all of it.

### Ray Reconstruction replaces the denoiser and the upscaler together
Where DLSS draws the frame and reflections are traced, the renderer hands NVIDIA's Ray
Reconstruction the noisy rays instead of denoising them. The trace runs at the render size
rather than Phase 16's half, the Phase 16 denoiser is skipped, and the raw rays fill the target
the forward shader already reads, so shading does not change.

Ray Reconstruction wants guides a forward renderer does not otherwise keep. The pre-pass writes
diffuse albedo, reflectance at normal incidence and a second depth on the vertex and meshlet
paths (the `RR_GUIDES` define), and a compute pass turns them into NGX's guides: the specular
albedo through NVIDIA's own approximation (as WGSL), the hit distance with 65504 for a miss,
and the specular motion: the trace's own reflection motion (how the image in the reflection
moved, the target TAA reads) where a ray was traced, the surface's motion where none was, and
zero for the sky, all in the pre-pass's convention, which NGX scales as it scales the motion. The
trace writes that motion whether or not the denoiser runs, measured against the camera it traced
from last frame; a frame Ray Reconstruction denoised forgets the denoiser's history but keeps that
camera, or every such frame would hand NGX a motion of zero (as it did until 2026-09-30).
The pre-pass's octahedral normal and roughness are decoded by a small pass in the crate, and that
shader is only built where DLSS can run, which keeps it out of the wasm build.

Those extra targets need more of the device than any frame did before: devices now ask for up to
**eight colour attachments and 64 bytes a sample**, capped by what the adapter offers. No frame
changes for it. Nothing is built before the first frame that uses Ray Reconstruction, and a
failure switches it off for good.

On a rough metallic floor the frame-to-frame variance falls from 0.115 under Super Resolution and
the Phase 16 denoiser to 0.042, on Vulkan and D3D12; after a 40-frame camera move the frame
matches the converged view at SSIM 0.9971 (0.9881 before); the mirror sphere stays sharp where
the denoiser blurred it. It costs **2.7 ms at 1080p Quality against 0.96 ms** for Super Resolution and the denoiser
it replaces, nearly all of it
NGX's own pass.

`RenderCaps::ray_reconstruction` needs DLSS, ray queries and a shim of interface 2;
`ACKEE_RAY_RECONSTRUCTION=off` keeps Super Resolution and the engine's denoiser.
`ray_reconstruction` is a blended setting by name, on by default and not in the scene format, and
`upscaler_available_ray_reconstruction` says whether it can run.

## Consequences

**A frame that does not upscale is untouched.** None, FXAA and TAA are byte-identical to before on
both tiers, with and without the shim beside the binary (72 frames compared at full and 0.75
scale), and every mode but Ray Reconstruction's draws byte-identical frames with it built (108
compared). That is what let the phase land without an existing parity report or golden image
moving.

**FSR is in parity, DLSS never will be.** The portable FSR is compared byte for byte like
everything else; DLSS is compared to golden images with a tolerance, because the model is the
driver's.

**The engine has an optional closed dependency.** Built without the SDK, run without the shim or
on another vendor's GPU, the engine behaves exactly as it does with none of this. With it, a
packaged Windows game carries NVIDIA's libraries, the SDK's licence and the Visual C++ runtime
requirement, and the release checklist in the roadmap carries the conditions.

**DLSS costs a submission, and interop is fragile.** The encoder swap is one extra submission a
frame, and `as_hal` is the part of wgpu most likely to change in an upgrade.

**The Downlevel tier has no temporal upscaler.** It gets TAA at the render size and FSR 1 on the
tonemapped image, which is sharper than the stretch and still spatial.

## Not done

- **FSR 4.** It needs RDNA 4 hardware that is not here to verify it on.
- **XeSS.** Nothing in the interface stands in its way; nothing has been written.
- **Motion blur at the output size**, after the upscale, as Unreal does it.
- **FSR's own reactive-mask generator and its debug view pass** are not ported; the renderer's
  masks come from the opaque copy instead.
- **Virtual geometry, terrain, foliage and hair give Ray Reconstruction neutral albedos**: they do
  not draw through the pre-pass paths that write the guides, so NGX sees mid-grey diffuse and no
  specular there.
- **The seasons island at frame 405 does not repeat at FSR Quality.** Three runs of one build gave
  two pictures and five single-threaded runs gave five, while TAA at the same render size and FSR
  at Native repeat. What sets Quality apart is the negative mip bias and the longer jitter cycle,
  which points at streamed detail that only a finer mip samples rather than at FSR's own passes.
  `seasons_fsr` compares frame 300 until it is found.
- **Quality at 1.6× native TAA at 4K.** The roadmap asked for it; on the RTX 4070 the villa at
  Quality is 1.34× on the frame and 1.47× on the GPU with FSR (1.33× and 1.48× with DLSS), and the
  seasons storm, mostly the CPU's frame, 1.13×. The upscale pass at 4K, 2.4 to 2.5 ms against TAA's
  0.72 ms, is the difference ([`docs/perf.md`](../perf.md)).

## Alternatives considered

- **The FidelityFX SDK's own DLLs.** The same algorithm, maintained by AMD. But the SDK's backends
  are native D3D12 and Vulkan, so each would need its own interop through `as_hal`; they do not
  exist for WebGPU; they compile different code for different GPUs (wave operations, and a
  lookup table on AMD); and the output would be a library's rather than ours, which is exactly
  what parity cannot compare. The port is about three thousand lines of WGSL that the renderer's
  tests can hold to the bit.
- **A Rust FFI written against NGX directly.** Fewer moving parts on paper; in practice NGX's
  loader is a static C++ library and its helpers are inline C++, so the Rust side would have been
  a re-implementation of NVIDIA's code rather than a call into it.
- **Streamline for DLSS.** NVIDIA's recommended route, and it wants to interpose on presentation,
  which wgpu owns, and brings Reflex and another set of libraries with it. NGX directly does
  everything this phase needs (and Reflex itself needs no Streamline either:
  [ADR 0126](0126-nvidia-reflex.md)). (Frame generation is the same question, and
  [ADR 0048](0048-frame-generation-and-presentation.md) answers it the same way.)
- **Recording NGX's commands into the caller's encoder.** wgpu 30 forbids it.
- **DLSS for every renderer that finds the shim.** Simpler, and it made tests draw differently
  depending on what sat beside the binary and hung the parallel suite.
- **A separate `upscaler` setting beside `anti_aliasing`.** Two settings with a combination
  that means nothing, and every saved option menu reinterpreted.
- **TAA then a better spatial filter, on every tier.** What Downlevel gets, because it is all
  Downlevel can run. On Full it throws away the jitter's information: FSR 3 at Quality scores
  0.947 against an 8×8 truth where the stretch scores 0.832.
- **Depth of field and motion blur after the upscale.** Cheaper to reason about, and it has them
  reading render-sized depth and motion against an output-sized frame.
