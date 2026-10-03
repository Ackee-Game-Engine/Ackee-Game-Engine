# Vendored and patched third-party crates

Crates here are copies of published crates with the smallest changes the engine needs and cannot
wait for, wired in through `[patch.crates-io]` in the workspace `Cargo.toml`. They are excluded
from the workspace (`exclude = ["third_party"]`), so `cargo fmt`, clippy and the engine's tests
leave them as upstream wrote them, apart from the changes listed here. Each keeps its upstream
licence files.

The rule for adding to this list (amended 2026-10-03, roadmap 28e; it was "backports only"): a
change is **a backport, or the engine's own change where no wgpu release has it**. The engine does
not contribute to wgpu upstream; it carries what it needs here, rebases it on each wgpu release it
moves to, and drops a change only when a release does the same thing. In either case:

- the copy is of the exact version `Cargo.lock` resolved, and changes nothing but what is listed;
- every changed site in the source is marked with a comment starting `// Ackee:` (or `//! Ackee:`
  for a file of the engine's own) that names this file, so `grep -rn "Ackee:"` finds them all;
- every entry lists the **files**, the **reason**, the **test** that holds the change to what it
  promises, **rebase notes** (what to look for when the upstream code moves) and **drop when**
  (the release or condition that retires it).

## wgpu-hal 30.0.1

- **Source:** the crates.io package `wgpu-hal` 30.0.1 (upstream commit
  `40f4a34ebaf56f9a046231f54125ad046239d3f3`, recorded in `.cargo_vcs_info.json`), copied
  unchanged apart from the list below. `Cargo.lock` from the package was left out (a path
  dependency's lock file is not read). Licence: MIT OR Apache-2.0 (`LICENSE.MIT`,
  `LICENSE.APACHE`).
- **Also carried by:** `ackee package --static`, whose player builds in a workspace of its own and
  so would not see the patch: `crates/ackee_cli/src/static_player.rs` repeats the engine's
  `[patch.crates-io]` in the manifest it writes, with the paths made absolute.
- **Drop the directory when** every change below is dropped: delete it, the `[patch.crates-io]`
  entry and the `exclude`.

### 1. Vulkan `AccelerationStructure::raw_handle` (backport)

- **Files:** `src/vulkan/mod.rs` (`impl AccelerationStructure { pub unsafe fn raw_handle(&self)
  -> vk::AccelerationStructureKHR }`, with its safety notes).
- **Reason:** RTX Mega Geometry ([ADR 0063](../docs/adr/0063-rtx-mega-geometry.md)) builds the
  ray scene's TLAS with raw Vulkan, because its instances name cluster BLAS that wgpu cannot
  build, and needs the `VkAccelerationStructureKHR` behind the `wgpu::Tlas` to build into. wgpu 30
  keeps that handle private.
- **Upstream:** backported from [gfx-rs/wgpu#10187](https://github.com/gfx-rs/wgpu/pull/10187)
  ("add raw_handle to Vulkan AccelerationStructure", merged 2026-08-30 for wgpu 31).
- **Test:** `crates/ackee_render/tests/mega_geometry.rs`.
- **Rebase notes:** a one-method `impl`; wgpu 31 has the same method, so nothing to carry.
- **Drop when:** the engine moves to wgpu 31 or later.

### 2. D3D12 `CommandEncoder::raw_command_list` (the engine's own, 28e)

- **Files:** `src/dx12/mod.rs` (`impl CommandEncoder { pub unsafe fn raw_command_list(&self) ->
  Option<&ID3D12GraphicsCommandList> }` after the struct, with its safety notes).
- **Reason:** DLSS on D3D12 records NVIDIA NGX's evaluations (Super Resolution, Ray
  Reconstruction, Frame Generation) into a command list wgpu submits, spliced into the frame
  between the renderer's own command buffers, instead of submitting the frame up to the upscaler
  early and NGX's work on a list of the shim's own
  ([ADR 0076](../docs/adr/0076-the-engines-own-changes-to-wgpu-hal.md)). The Vulkan encoder has
  always had the equivalent `raw_handle`; the D3D12 one keeps its list private. A proposal for the
  accessor upstream (gfx-rs/wgpu#9613) was closed without it; no wgpu release has it.
- **Test:** `crates/ackee_upscale/tests/dlss.rs`
  (`spliced_dlss_draws_what_submitting_dlss_draws_on_d3d12`) and the renderer's
  `tests/upscaling.rs`, `tests/ray_reconstruction.rs` and `tests/frame_generation.rs` (the
  `*splices*` tests on D3D12): the spliced path draws byte for byte what the submitting one does.
- **Rebase notes:** the encoder's recording list is the field `list:
  Option<ID3D12GraphicsCommandList>`, set in `begin_encoding` and taken in `end_encoding`; if it is
  renamed or becomes a newer interface (`ID3D12GraphicsCommandList7` and so on), return it cast to
  the base interface. wgpu-core's rule that an encoder is raw or wgpu's, never both
  (`EncodingApi`), is what keeps NGX's state changes from leaking into wgpu's.
- **Drop when:** a wgpu release exposes the D3D12 encoder's command list.

### 3. A cache of DXC's output across runs (the engine's own, 28e)

- **Files:** `src/dx12/dxc_cache.rs` (new: the directory and identity-salt settings, the key, the
  entry format, the stats); `src/dx12/shader_compilation.rs` (the dynamic and static DXC
  compilers own a cache; `compile` looks the shader up before DXC and stores what DXC produced
  after; DXC's arguments are built once, by `dxc_arguments`, for both the key and the compile;
  `dxc_version` and `dxc_commit` read DXC's identity); `src/dx12/mod.rs` (the module and its
  re-exports `set_dxc_cache_directory`, `dxc_cache_directory`, `DxcCacheStats` and the
  `#[doc(hidden)]` `set_dxc_cache_identity_salt`); `src/dx12/device.rs`
  (`Device::dxc_cache_stats`); `Cargo.toml` (the `dx12` feature adds the `windows` crate's
  `Win32_Security_Cryptography`, `Win32_System_Com` and `Win32_System_LibraryLoader` bindings:
  the same crate and version, no new dependency).
- **Reason:** wgpu 30 compiles every pipeline's HLSL with DXC whenever a pipeline is made and keeps
  nothing between runs, which made D3D12's cold start 30–45 s against Vulkan's 1.1–1.5 s and is
  what kept Vulkan the Windows default (ADR 0066). The cache keeps DXC's DXIL under the directory
  the engine names before it creates the instance, keyed by the SHA-256 (Windows' BCrypt) of a
  format tag, DXC's identity (version, commit, validator version, and the size and modification
  time of `dxcompiler.dll` and the `dxil.dll` beside it), every compile argument and the HLSL; an
  entry's header (magic, key, payload SHA-256, length) is checked before use, writes go through a
  temporary file renamed into place, and compile errors and FXC output are never cached
  ([ADR 0076](../docs/adr/0076-the-engines-own-changes-to-wgpu-hal.md)).
- **Test:** `crates/ackee_render/tests/dxc_cache.rs` (a first instance misses and writes one entry
  per shader; a second compiles nothing and draws a byte-identical frame; a salted identity
  misses everything; a flipped byte is rejected, compiled again and rewritten; no directory, no
  cache) and the unit tests in `dxc_cache.rs` (the SHA-256 test vector, the header checks).
  `scripts/ci-local.sh d3d12` runs the whole suite and parity with the cache in
  `target/dxc-cache`, so its second D3D12 parity run, byte-identical to the first, draws from it.
- **Rebase notes:** the hook is `CompilerContainer::compile`'s DXC arm and `new_dynamic_dxc` /
  `new_static_dxc`; if wgpu changes DXC's arguments, change them in `dxc_arguments` only (the key
  follows), and if it changes what `CompiledShader` holds, a hit must still become a
  `CompiledShader` the pipeline code accepts (`Precompiled` today). Bump `FORMAT_TAG` and
  `FORMAT_DIR` together whenever the key or the entry layout changes.
- **Drop when:** a wgpu release caches D3D12 shader compilation across runs itself (a pipeline
  cache or a DXIL cache), measured to give the same warm start.

### 4. Early depth tests on D3D12 (the engine's own, 28i)

- **Files:** `src/dx12/adapter.rs` (`SHADER_EARLY_DEPTH_TEST` among the features every D3D12
  adapter reports); `src/dx12/device.rs` (`load_shader`: a fragment entry point whose
  `early_depth_test` is `Force` has `[earlydepthstencil]` put in front of its definition in
  naga's HLSL, by `force_early_depth`).
- **Reason:** texture streaming's feedback (Phase 28i, [ADR 0068](../docs/adr/0068-texture-streaming.md))
  writes a storage buffer from the forward pass's fragment shaders. A pixel shader with a UAV
  write has its depth test moved after it unless it says otherwise, so the forward pass drawn
  over the pre-pass's depth (`depth_reuse`) may shade fragments the pre-pass hid, and writes
  feedback for them: the textures of hidden surfaces are read in (in the bench's six stacked
  layers, 80.6 MiB resident against the top layer's 74.6), and a GPU that runs the depth test
  after such a shader shades them all. WGSL's `@early_depth_test(force)` says otherwise; Vulkan
  has it (`EarlyFragmentTests`, wgpu's `SHADER_EARLY_DEPTH_TEST`), and wgpu 30's D3D12 back end
  neither reports the feature nor carries the attribute into HLSL (naga's HLSL writer drops
  it). Every D3D12 pixel shader may carry `[earlydepthstencil]`, so the adapter reports the
  feature and the device writes the attribute. A conservative-depth hint
  (`@early_depth_test(less_equal)` and the like) is accepted and ignored, which a hint may be.
- **Test:** `crates/ackee_render/tests/texture_streaming.rs`
  (`a_settled_scene_draws_the_fully_resident_frame`, its lit pass over the pre-pass's depth: the
  forced entry points draw byte for byte what the plain ones draw) on D3D12, and
  `examples/texture_streaming_bench.rs --layers 6`: with the attribute the streamed textures the
  six stacked layers ask for are the top layer's alone (74.6 MiB, as on Vulkan, against 80.6
  without it) and the forward pass costs what it does without feedback.
- **Rebase notes:** the hook is after `hlsl::Writer::write` in `load_shader`, keyed on the naga
  module's entry point and on the name the writer reported (`entry_point_names`); it looks for
  the first top-level line containing ` <name>(`. If naga's HLSL writer starts emitting
  `[earlydepthstencil]` itself, drop the device half; if wgpu's D3D12 adapter starts reporting
  the feature, drop the adapter half.
- **Drop when:** a wgpu release supports `SHADER_EARLY_DEPTH_TEST` on D3D12.

### 5. DXC compiles on several threads at once (the engine's own, 33b)

- **Files:** `src/dx12/shader_compilation.rs` (`CompilerPool`: the dynamic and static DXC
  compilers hold a pool of `IDxcCompiler3` objects instead of one; `compile` takes an idle one,
  or makes another through `new_dxc_compiler` when every one is busy, and gives it back after);
  `src/dx12/device.rs` and `src/dx12/mod.rs` (`load_shader`: the device's in-memory shader cache
  also records which shaders a thread is compiling, by their key's hash, and a second thread asking
  for one waits on `Device::shader_compiled` and takes it from the cache rather than compiling it
  again).
- **Reason:** the renderer builds its start's pipelines on the worker pool (Phase 33b), and wgpu
  creates a pipeline on whatever thread asks, compiling its HLSL with DXC there. DXC's objects are
  not thread-safe -- `DxcCreateInstance` is, the objects it makes are not, and two compiles on one
  `IDxcCompiler3` at once can crash ([DirectXShaderCompiler#79](https://github.com/microsoft/DirectXShaderCompiler/issues/79),
  the DXC wiki's "Using dxc.exe and dxcompiler.dll") -- while wgpu 30 keeps one compiler per
  device and calls it from every thread. A pool keeps one compile on one object; a single thread
  compiling one shader after another only ever uses the first, as before. Many pipelines share a
  vertex stage, so without the wait two threads would compile the same HLSL at once, each a miss in
  the DXC output cache (3), doing the work twice; with it a shader is compiled once a device, as a
  serial build does. The output cache is otherwise safe to share: its counters are atomic and its
  writes go through a temporary file renamed into place.
- **Test:** `crates/ackee_render/tests/parallel_pipelines.rs` with `WGPU_BACKEND=dx12`: a renderer
  whose pipelines were compiled on the pool, cold, has the same pipelines as one built on a single
  thread and draws the same frames byte for byte; `tests/dxc_cache.rs` still writes one cache entry
  for every shader DXC compiled, with the pipelines built on the pool; `scripts/ci-local.sh d3d12` runs every D3D12
  test and parity sample that way. The villa's cold D3D12 start (`docs/perf.md`, *Startup
  pipelines in parallel*) builds its renderer in 18.9 s on the pool against 72.8 s on one thread.
- **Rebase notes:** the hooks are `CompilerContainer::compile`'s DXC arm, the two DXC
  constructors, and the in-memory cache lookup in `Device::load_shader`; if wgpu starts making a compiler per thread itself, or wraps its one in a lock,
  drop this. FXC (`D3DCompile`) is a function rather than an object and needs nothing.
- **Drop when:** a wgpu release compiles with DXC safely from several threads at once.
