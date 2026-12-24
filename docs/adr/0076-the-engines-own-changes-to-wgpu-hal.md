# ADR 0076: The engine's own changes to wgpu-hal: DLSS spliced into the frame, DXC's output kept

- **Status:** Accepted (Phase 28e)
- **Since [ADR 0149](0149-nvidia-streamline.md):** the `ackee_ngx` shim is gone, and with it the path
  that submitted DLSS's work on its own; NVIDIA Streamline records into the same command lists
- **Date:** 2026-10-03

## Context
The engine renders through wgpu 30 ([ADR 0003](0003-wgpu-renderer.md)) and has carried a vendored
copy of `wgpu-hal` since RTX Mega Geometry ([ADR 0063](0063-rtx-mega-geometry.md)), under a rule
that the copy holds backports only: changes merged upstream that a later wgpu release would bring
anyway (`third_party/PATCHES.md`). On 2026-10-03 the owner decided the engine does not contribute
to wgpu upstream at all. Two D3D12 problems the roadmap's 28e named then had nowhere to go but the
vendored copy:

1. **DLSS submitted the frame early.** wgpu 30 takes an encoder's commands from wgpu or from raw
   backend calls, never both (wgpu-core's `EncodingApi`), and its D3D12 encoder keeps its
   `ID3D12GraphicsCommandList` private. So the `ackee_ngx` shim recorded each D3D12 evaluation —
   Super Resolution, Ray Reconstruction, Frame Generation — into a command list of its own and
   executed it on wgpu's queue itself, which meant the upscaler first submitted everything the
   frame had recorded so far. The render graph had to know: a `submitting` group made everything
   before it go to the GPU first and everything from it on record serially on one thread
   (Phase 23). Vulkan did the same, though its evaluations already recorded into a wgpu encoder's
   raw command buffer, because the two paths were kept alike.
2. **D3D12's cold start.** wgpu 30 compiles every pipeline's HLSL with DXC when the pipeline is
   made and keeps nothing between runs, so every start paid for every shader: 30–45 s to the
   villa's first frame against Vulkan's 1.1–1.5 s, the reason ADR 0066 kept Vulkan the Windows
   default.

## Decision
**The vendored wgpu-hal may carry the engine's own changes where no wgpu release has them**, each
listed in `third_party/PATCHES.md` with its files, reason, test, rebase notes and the release that
retires it, and each site marked `// Ackee:`. Two such changes go in.

1. **`dx12::CommandEncoder::raw_command_list()`** returns the list the encoder is recording into,
   the D3D12 twin of the Vulkan encoder's `raw_handle()`. The shim's **interface 6** adds
   `ackee_ngx_d3d12_evaluate_{dlss,rr,fg}_on_list`, which record an evaluation into a list the
   caller gives and submit nothing (the bodies are shared with the submitting entry points, now
   helpers). `ackee_upscale` records each evaluation into a fresh wgpu encoder — through
   `raw_command_list()` on D3D12 and `raw_handle()` on Vulkan — and hands the finished command
   buffer to the caller's **`FrameCommands::splice`** (new; `Upscaler::record_into`,
   `FrameGenerator::record_into` and `DlssRayReconstruction::record_into` take it), which puts it
   in the frame straight after what was recorded so far. The renderer's `PassContext` implements
   `FrameCommands` with the render graph's existing `splice` (Mega Geometry's), so a DLSS frame is
   one submission in recording order, as an FSR frame is, and the upscale and frame generation
   groups no longer submit. The prepare pass before (which puts the textures in the states NGX
   wants) and the keep-alive pass after are unchanged. The **submitting path stays** for an
   interface-5 or older shim on D3D12 and for `ACKEE_DLSS_SPLICE=off` on both APIs
   (`Upscaler::submits` says when, and the graph still honours `RecordingGroup::submitting`); the
   features' release and the contexts' destruction now wait for wgpu's queue on D3D12 too, since
   the shim cannot wait for lists that are wgpu's.
2. **A cache of DXC's output** (`dx12/dxc_cache.rs`). Keyed by the SHA-256, from Windows' BCrypt,
   of a format tag, DXC's identity (version, commit, validator version, and the size and
   modification time of `dxcompiler.dll` and its `dxil.dll`), every compile argument and the HLSL.
   An entry, `<dir>/v1/<hh>/<hash>.dxil`, starts with a header (magic, key, the payload's SHA-256,
   its length) that is checked before the DXIL is used; a damaged entry is refused, compiled again
   and rewritten. Writes go through a temporary file renamed into place, so concurrent processes
   and crashes never leave half an entry. Compile errors and FXC's output are never cached. Each
   instance counts hits, misses, rejections and write failures (`Device::dxc_cache_stats`,
   `ackee_render::backend::dxc_cache_stats`). **The engine chooses the directory** before the D3D12
   instance is made (`backend::equip_d3d12`): `ACKEE_DXC_CACHE=off` turns it off; else an
   application's `backend::set_dxc_cache_directory`; else `ACKEE_DXC_CACHE_DIR`; else the
   pipeline-cache directory's `dxc` folder, which the editor (`%LOCALAPPDATA%\ackee\pipelines\
   editor`) and each game's player (`...\pipelines\<title>`) already set for Vulkan's pipeline
   cache. `scripts/ci-local.sh d3d12` keeps it in `target/dxc-cache`.

Variable-rate shading, the third of 28e's changes, is deferred with 28f.

## Consequences
- **Nothing a frame contains changes.** The spliced DLSS path draws byte for byte what the
  submitting one did, for Super Resolution (DLSS and DLAA), Ray Reconstruction and Frame
  Generation, on Vulkan and D3D12 (`ackee_upscale/tests/dlss.rs`, and the renderer's
  `tests/upscaling.rs`, `tests/ray_reconstruction.rs`, `tests/frame_generation.rs`), and a frame
  drawn from cached DXIL is byte-identical to one drawn from DXC's (`tests/dxc_cache.rs`).
- **The cold start.** On the RTX 4070 (a busy machine), a D3D12 renderer from instance to its first
  frame read back took 71.4 s with an empty cache and 4.06 s from a warm one, 208 shaders
  compiled the first time and none the second (`tests/dxc_cache.rs`). The villa's start to its
  first frame (`--frames 1`, the process's wall clock, `dev` profile, runs swinging tenfold on
  that machine): a median of 51.5 s cold (fastest 22.5 s) and 9.4 s warm (fastest 3.9 s), against
  Vulkan's 9.2 s (fastest 7.4 s) in the same session, every warm screenshot byte-identical to the
  cold one (`docs/perf.md`, *D3D12's start with DXC's output cached*). What is left of the warm start is naga's HLSL and the driver's pipeline creation, which a
  follow-up (an `ID3D12PipelineLibrary`, or Phase 33b's startup pipelines in parallel) can take
  on; whether D3D12 becomes the Windows default is ADR 0066's rule, measured again on a quiet
  machine.
- **DLSS frames are one submission.** No early submit means no serial recording from the upscaler
  on: the post-processing and UI groups record on the worker pool with the rest, as they do under
  FSR. Queue writes staged by the passes after the upscaler, which used to land between the two
  submissions, now land before the frame's one, as they always did under FSR; the audit found no
  buffer written after the upscaler that a pass before it reads.
- A game shipping DLSS should ship the interface-6 shim; an older one keeps working, with the
  extra submission, and says nothing.
- The vendored crate is now ours to rebase on every wgpu release: three changes, each with its
  drop condition, and `grep -rn "Ackee:" third_party/wgpu-hal` finds every site.

## Alternatives considered
- **Contribute both changes upstream and wait.** Ruled out by the owner: the engine carries what it
  needs and does not submit to wgpu.
- **Per-pass D3D12 VRS through `raw_command_list()`.** The roadmap's shortcut does not work: a
  wgpu 30 encoder is raw or wgpu's, render passes are replayed into the hal at their end, and
  D3D12's shading-rate state does not carry across lists. Variable-rate shading goes through a
  vendored wgpu-core when it is picked up (28e's VRS part and 28f, deferred).
- **Cache naga's HLSL as well, or whole pipeline state objects** (`ID3D12PipelineLibrary`). The
  DXIL is where the time went and is a pure function of its key; a PSO library is keyed by driver
  and root signature and is the next step if the warm start needs it, not a replacement.
- **Key on DXC's version alone.** Two builds of one version can differ, and so can a swapped
  `dxil.dll`; the files' sizes and times are cheap and catch both. A false miss costs a compile; a
  false hit could hand the driver DXIL from another compiler.
- **A hash crate for SHA-256.** Windows' BCrypt is already there through the `windows` crate
  wgpu-hal uses, so nothing is added to the build.

## A DXC compiler a thread (Phase 33b, 2026-10-03)
Phase 33b builds the renderer's start-up pipelines on the worker pool, and wgpu compiles a D3D12
pipeline's HLSL with DXC on whatever thread made it. DXC's objects are not thread-safe while wgpu
30 keeps one `IDxcCompiler3` a device, so the vendored wgpu-hal's DXC compilers hold a pool of
them: a compile takes an idle one or makes another, and gives it back (`third_party/PATCHES.md`,
change 6). One thread compiling serially only ever uses the first, as before. The device's
in-memory shader cache also records which shaders are being compiled, so a second thread wanting
one waits for it rather than compiling it again (and missing the DXC output cache twice). With
both the villa's cold D3D12 renderer builds in 9.0 s rather than 15.1 s on a quiet machine
(`docs/perf.md`, *Startup pipelines in parallel*).
