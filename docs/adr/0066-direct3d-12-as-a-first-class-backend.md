# ADR 0066: Direct3D 12 as a first-class backend

- **Status:** Accepted (Phase 28); DXC's output is cached across runs since [ADR 0076](0076-the-engines-own-changes-to-wgpu-hal.md), and Vulkan is still the Windows default
- **Date:** 2026-09-29

## Context
The renderer runs on wgpu ([ADR 0003](0003-wgpu-renderer.md)), which on Windows offers Vulkan and
Direct3D 12. Until Phase 28 the engine used D3D12 without treating it as a backend of its own:
`WGPU_BACKEND` picked, unset wgpu made Vulkan's instance first and a discrete GPU there won, so
every player, test and parity run on Windows was on Vulkan. D3D12 had no game setting, no CI
step and a handful of `docs/perf.md` rows. The Phase 28 audit
(`crates/ackee_render/examples/dx12_ultimate_probe.rs`, RTX 4070, driver 617.14) found the
hardware reports the whole DirectX 12 Ultimate feature set on both APIs and wgpu 30 reaches the
parts the engine uses — inline ray queries, mesh shaders, bindless arrays — on both, **provided
D3D12 has DXC**. wgpu's default D3D12 compiler, `Dx12Compiler::Auto`, loads `dxcompiler.dll` by
the DLL search and silently falls back to FXC, which stops at Shader Model 5.1: no ray queries, no
mesh shaders, and nothing said. Two statements in the tree still claimed D3D12 could not do what it
did.

## Decision
**D3D12 is a backend the engine tests, measures and lets a game choose, and the Windows default is
whichever the measurements say.**

1. **DXC is named, not hoped for** (28b, `crates/ackee_render/src/backend.rs`). The renderer looks
   for `dxcompiler.dll` and `dxil.dll` together beside the executable, then in `ACKEE_DXC_DIR`,
   then in the Windows SDK's redistributables, and hands the pair to wgpu by path
   (`Dx12Compiler::DynamicDxc`), with `dxil.dll` loaded first by its full path so DXC finds it by
   name. Where there is none the compiler is FXC by name, and a D3D12 device says once that ray
   tracing and mesh shaders are off and why (`RenderCaps::why_no_ray_query`,
   `RenderCaps::why_no_mesh_shaders`). A `DynamicDxc` that cannot load fails the whole D3D12
   instance in wgpu 30, which is why it is only named where both files exist.
   `WGPU_DX12_COMPILER` still overrides; `ACKEE_DXC=off` takes FXC for tests.
2. **The Agility SDK is optional equipment.** A `D3D12\D3D12Core.dll` beside the executable (or
   under `ACKEE_AGILITY_DIR`) is handed to wgpu's Independent Devices support
   (`Dx12BackendOptions::agility_sdk`) with the SDK version read from the file's
   `D3D12SDKVersion` export, parsed out of the PE image rather than loaded — loading it would put
   a second `D3D12Core.dll` in the process. wgpu falls back to the system runtime where it will
   not load. `scripts/fetch-agility.ps1` takes it from the `Microsoft.Direct3D.D3D12` NuGet
   package at a pinned version with its licence, `ackee package` carries both, never the debug
   layer, and nothing Microsoft's is committed.
3. **The backend is a setting** (28c). `[window] backend = "auto" | "vulkan" | "dx12"` in
   `ackee.toml` and `game.toml`, `--backend` on the player, and the `backend` graphics setting by
   name, which a game's options menu writes and which is kept in `player_settings.ron` for the
   next start: a device cannot change backend while it runs. A window tries the chosen backend,
   the other, then GL, each on an instance of its own, and says what did not come up
   (`Renderer::backend_outcome`); `WGPU_BACKEND` overrides everything. **Only a window reads the
   setting**: headless runs, parity, the editor and tests keep what `WGPU_BACKEND` and wgpu's
   defaults give them, so no screenshot or report in the repository moves with it. No ABI change:
   the by-name path (ABI 1.11) carries it.
4. **The hardware's tiers are reported, not acted on** (28d). `RenderCaps::native` holds what the
   raw `ID3D12Device` (feature level, shader model, raytracing, VRS, mesh shader and sampler
   feedback tiers, enhanced barriers) or the Vulkan physical device (the equivalent extensions)
   reports, asked once when a device is made. `dx12_ultimate` is feature level 12_2 on D3D12 and
   every equivalent on Vulkan. It is in the log and `render.stats`; no feature switches on it.
5. **Tested like Vulkan** (28a). `scripts/ci-local.sh d3d12` runs the renderer and upscaler tests
   with `WGPU_BACKEND=dx12`, every parity sample on D3D12 twice (byte-identical run to run: the
   backend's own output is deterministic), and a third parity run on Vulkan to compare with.
   Parity keeps comparing C++ with Rust **on the same backend**. D3D12 against Vulkan is two
   shader compilers and two drivers, so it is a tolerance test (`compare_frames`: mean SSIM over
   8×8 luminance windows, as the villa's tiers are compared, and the mean error in 8-bit levels,
   as `tests/meshlets_d3d12.rs` does), and the run reports, which the GPU must not change, are
   compared byte for byte.

### The Windows default
**Vulkan stays the default on Windows** (`backend::WINDOWS_DEFAULT`). The rule the roadmap set was
that D3D12 becomes the default only if it is at parity and no slower on the reference scenes. It is
at parity in what it draws; it is not in what it costs to start, and it is not faster once running
(the numbers are in `docs/perf.md`, *Direct3D 12 beside Vulkan*):

| RTX 4070, release, 2026-09-29 (a busy machine) | Vulkan | D3D12 |
|---|---|---|
| The villa's GPU frame, 1080p | 4.07–4.57 ms | 3.98–4.03 ms |
| The settled storm's GPU frame, 1080p | 4.09–4.36 ms | 4.26–4.76 ms |
| Fogbound's Main Street, GPU frame, 1600×900 | 4.60–5.15 ms | 4.59–4.71 ms |
| The storm's whole frame (median) | 9.59–11.27 ms | 11.15–12.06 ms |
| Cold start to the villa's first frame | 1.1–1.5 s | 30–45 s |

One scene a little cheaper on D3D12, one dearer (its forward pass, by about a sixth), one the
same; and a start thirty times slower, every time, because wgpu compiles every pipeline's HLSL with
DXC when it is made and keeps nothing between runs, where Vulkan's SPIR-V is cheap to make and the
driver caches what it compiles from it. That is what a player would meet first.

A player can still choose D3D12, and the rule is kept for the next measurement: D3D12 becomes the
default when its cold start is within a small factor of Vulkan's — which needs DXC's output cached
across runs, in a patched wgpu-hal or upstream — and its frame is no slower on the villa, the storm
and a Fogbound map.

## Consequences
- A game on D3D12 without DXC says what it lost. A packaged game carries DXC; a developer's
  checkout finds the Windows SDK's.
- Every renderer test and parity sample has a D3D12 run, and it is slow because the cold start is
  paid by every renderer a test makes: `cargo test -p ackee_render` took three hours on D3D12, a
  parity run 44–49 minutes against Vulkan's 9. The step runs on the reference machine, not on
  every commit.
- **What the first full run found (2026-09-29):** every renderer and upscaler test passes on D3D12,
  DLSS Super Resolution, Ray Reconstruction and frame generation included; every parity sample
  matches C++ against Rust on D3D12 exactly where it does on Vulkan (the seasons' packaged runs
  lose their weather on both backends, a packaging fault of their own); two D3D12 parity runs are
  byte-identical; and against Vulkan the 77 screenshots are within SSIM 0.9973 and a mean error of
  2.3 levels (the seasons under FSR; everything else under 0.2), 12 of them byte-identical, with
  all 75 run reports byte-identical — no backend changes what a game computes.
- **Gaps found and left**, recorded in the roadmap's 28a: the cold start, which wants DXC's output
  cached across runs (a wgpu-hal change, 28e's kind of work); the storm's forward pass, about a
  sixth dearer on D3D12 and not yet explained; and one access violation in `tests/ray_tracing.rs`
  on the first D3D12 run, while another agent's Phase 23 edits were in the tree, that three reruns
  (one serial, two parallel) on the committed code did not repeat. The Agility SDK path is built
  and tested only against the system runtime's own file: nothing was downloaded.
- Features later in Phase 28 read `RenderCaps::native` instead of asking again.

*Update 2026-12-08:* the player's `backend` setting is kept in `device_settings.ron`, beside
`player_settings.ron`, since 2026-11-27.

## Alternatives considered
- **Make D3D12 the default because it is the platform's own API.** Rejected by the measurement:
  a thirty-fold slower cold start is what every player would see first, for no frame-time gain.
- **Keep `Dx12Compiler::Auto` and put DXC on `PATH`.** What the tests did. It works only where
  someone remembered, and the failure is silent.
- **Load the Agility SDK's DLL to ask its version.** Puts a second `D3D12Core.dll` in the process
  beside the one the runtime loads by the same name; the export is read from the file instead.
- **Choose the backend for headless runs too.** Would move parity's screenshots and every test's
  output with a game setting; a tool is pointed at a backend with `WGPU_BACKEND`, as before.
