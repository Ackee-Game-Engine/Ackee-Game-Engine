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

### 5. D3D12 opacity micromaps: `AccelerationStructure::raw_resource` and ray queries that allow them (the engine's own, 28h)

- **Files:** `src/dx12/mod.rs` (`impl AccelerationStructure { pub unsafe fn raw_resource(&self)
  -> &ID3D12Resource }`, with its safety notes; the private capability
  `ray_query_opacity_micromaps`); `src/dx12/adapter.rs` (the capability: raytracing tier 1.2,
  read through `D3D12_FEATURE_D3D12_OPTIONS5` as the value 12 since the `windows` crate has no
  `D3D12_RAYTRACING_TIER_1_2`, and Shader Model 6.9); `src/dx12/device.rs`
  (`Device::ray_query_allows_opacity_micromaps`, and the naga option below set from the
  capability in the pipeline layout's `hlsl::Options`).
- **Reason:** opacity micromaps ([ADR 0033](../docs/adr/0033-ray-scene.md), *Amendment: opacity
  micromaps*; ADR 0077) build a masked mesh's BLAS over an opacity micromap array with DXR 1.2,
  which wgpu has no API for. The engine records the builds into a raw command list (28e's
  `raw_command_list`) and needs the GPU virtual address of the `wgpu::Blas` it builds into, which
  is the address of the hal's resource; and a ray query honours a BLAS's micromaps only when it is
  declared `RayQuery<…, RAYQUERY_FLAG_ALLOW_OPACITY_MICROMAPS>` (Shader Model 6.9), which the
  engine's patched naga writes when the hal asks (below). The Vulkan side needs neither: wgpu-hal
  already exposes the raw handle (change 1), and Vulkan ray queries read micromaps without a flag.
- **Test:** `crates/ackee_render/tests/opacity_micromaps.rs` on D3D12 with DXC 1.9 and the
  Agility SDK 1.619 (`the_traversal_reads_the_bird_curve` and
  `the_traversal_reads_every_level_the_bake_writes`: a ray at every micro-triangle of levels 0 to
  9 answers as its state says, which it cannot unless the build reached the BLAS wgpu made and
  the query allows micromaps; and the equivalence tests).
- **Rebase notes:** `AccelerationStructure` keeps its `resource` field and its suballocation; if
  it moves to a placed resource with an offset, return the address with the offset instead of the
  resource. The capability goes where `PrivateCapabilities` is filled; the option where the
  pipeline layout builds `hlsl::Options` (both literal struct expressions: a new upstream field
  shows as a compile error there).
- **Drop when:** a wgpu release builds opacity micromaps itself, or exposes the D3D12 acceleration
  structure's resource and lets the caller choose `RayQuery`'s flags.

### 6. DXC compiles on several threads at once (the engine's own, 33b)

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
  pipelines in parallel*) builds its renderer in 9.0 s on the pool against 15.1 s on one thread.
- **Rebase notes:** the hooks are `CompilerContainer::compile`'s DXC arm, the two DXC
  constructors, and the in-memory cache lookup in `Device::load_shader`; if wgpu starts making a compiler per thread itself, or wraps its one in a lock,
  drop this. FXC (`D3DCompile`) is a function rather than an object and needs nothing.
- **Drop when:** a wgpu release compiles with DXC safely from several threads at once.

### 7. GL pipelines hold 32 textures across their stages (the engine's own, 63b)

- **Files:** `src/gles/mod.rs` (`MAX_TEXTURE_SLOTS` 16 to 32, and a new
  `MAX_TEXTURE_SLOTS_PER_STAGE` of 16); `src/gles/adapter.rs` (`max_sampled_textures_per_shader_stage`
  reports `MAX_TEXTURE_SLOTS_PER_STAGE`, so the limit wgpu validates against stays 16).
- **Reason:** wgpu-hal's GL backend gives every texture in a pipeline layout a texture unit of
  its own, counting across all the bind groups and both stages, and keeps them in a table of 16;
  the 17th texture indexes past the table and panics in `CommandEncoder::set_bind_group`
  (`command.rs`, "index out of bounds"). wgpu validates each stage against 16, which is GL's
  per-stage minimum, so a layout that passes validation can still overflow the table: the
  Downlevel VAT pipeline has 16 textures for its fragment stage (the frame's 9 and the material's
  7) and 2 for its vertex stage (the VAT's positions and normals), 18 units in all. GLES 3.0
  guarantees 32 combined texture units (`GL_MAX_COMBINED_TEXTURE_IMAGE_UNITS`), and desktop GL 3.3
  48, so 32 is what every GL device the engine runs on has. The dirty masks in `command.rs` are
  `u32` (`1 << slot`), which 32 slots fill exactly; the sampler table (`MAX_SAMPLERS`) is
  unchanged.
- **Test:** `crates/ackee_render/tests/vat.rs` with `WGPU_BACKEND=gl` (`a_vat_frame_matches_the_skinned_pose`,
  `ten_thousand_instances_are_one_draw`, `far_crowd_members_cross_to_an_impostor_without_a_gap`),
  which panicked in `set_bind_group` before this change.
- **Rebase notes:** look for `MAX_TEXTURE_SLOTS` in `gles/mod.rs` and its uses in `command.rs`
  (`texture_slots`, the `dirty_textures` masks), `device.rs` (`sampler_map`, the slot numbering in
  `create_pipeline_layout`) and `adapter.rs`. If upstream sizes the table from the context's
  combined unit count, or widens the masks, take that and drop this.
- **Drop when:** a wgpu release lets a GL pipeline use more than 16 texture units across its
  stages.

### 8. Swapchains with VK_NV_low_latency2's latency mode (the engine's own, ADR 0126)

- **Files:** `src/vulkan/swapchain/native.rs` (`NativeSurface::create_swapchain`: where the
  device was made with `VK_NV_low_latency2`, a `VkSwapchainLatencyCreateInfoNV` with
  `latencyModeEnable` true is chained into the swapchain's create info).
- **Reason:** NVIDIA Reflex on Vulkan ([ADR 0126](../docs/adr/0126-nvidia-reflex.md)) is the
  `VK_NV_low_latency2` extension, and every one of its calls takes a swapchain that was created
  with the latency mode enabled: without it `vkLatencySleepNV`'s semaphore is never signalled.
  wgpu creates the swapchain itself, inside `Surface::configure`, and has no way to add to its
  create info. The engine enables the extension on the device only where a low latency mode was
  asked for (`ackee_render::allow_low_latency`, the windowed player) and the driver offers it, so
  every other device's swapchains are created exactly as upstream creates them. The mode itself
  stays off until the engine sets it (`vkSetLatencySleepModeNV`); the flag alone changes nothing
  the engine could measure (`docs/perf.md`, *NVIDIA Reflex*).
- **Test:** `crates/ackee_engine/tests/reflex.rs` with `WGPU_BACKEND=vulkan` and
  `ACKEE_REQUIRE_REFLEX=1` (`scripts/ci-local.sh reflex`): the driver's sleep holds a window's
  frames to the least interval it was handed while the engine's own limiter stands aside, which
  it cannot unless the swapchain has the mode, and the driver's latency report comes back with
  whole frames.
- **Rebase notes:** the hook is where `create_swapchain` builds `vk::SwapchainCreateInfoKHR` and
  pushes its `ImageFormatListCreateInfo`; the device's extension list is
  `device.shared.enabled_extensions`. The structure must outlive `vkCreateSwapchainKHR`, so it is
  a local declared before the `push_next`. If wgpu adds a way to chain into the swapchain's
  create info, or a low latency API of its own, use that and drop this.
- **Drop when:** a wgpu release creates swapchains with the latency mode where the device has
  the extension, or lets the caller add to the swapchain's create info.

### 9. D3D12 opens without a debug layer that does not match the runtime (the engine's own, 2026-11-10)

- **Files:** `src/dx12/device_creation.rs` (`DeviceFactory::enable_debug_layer`: after
  `EnableDebugLayer`, a check that the default adapter still opens a device, and where it does
  not but does with the layer disabled again through `ID3D12Debug4::DisableDebugLayer`, a warning
  and no debug layer; `DeviceFactory::opens_a_device`), `src/dx12/mod.rs`
  (`D3D12Lib::would_create_device`: `D3D12CreateDevice` with a null `ppDevice`, which Microsoft
  documents as the check that creates nothing). Since 2026-11-11 `enable_debug_layer` also
  records what came of the layer (`DebugLayerState`: not asked, on, missing, mismatched; a
  process-wide atomic, read with `dx12::debug_layer_state()`, both re-exported from
  `src/dx12/mod.rs`), and the warning names the layer that has to match: Windows' for the
  system runtime, the SDK's own for the Agility SDK's.
- **Reason:** the debug layer (`d3d12SDKLayers.dll`, Windows' optional feature "Graphics Tools")
  has to match the D3D12 runtime. A Windows update can move the runtime and leave the layer
  (found 2026-11-10: `D3D12Core.dll` 10.0.26100.9818 beside `d3d12SDKLayers.dll` 10.0.26100.1),
  and then `D3D12CreateDevice` fails with `E_INVALIDARG` for every adapter while the layer is on.
  Upstream skips each adapter that fails, so a debug build, which asks for validation, reports
  "dx12 found no adapters": the editor and games fall to another backend or fail to start, and
  every D3D12 test skips without a word. With this change such a machine runs D3D12 without
  validation and the log says so and names what to update. A machine whose layer matches takes
  one extra device check an instance and is otherwise as upstream; nothing changes where
  validation is not asked for (release builds). The recorded state is there because running
  unvalidated is otherwise silent: the Agility SDK's runtime takes its debug layer from its own
  directory and from nowhere else, so with `D3D12Core.dll` alone in `D3D12\` every debug build
  on it ran without validation (measured 2026-11-11: `Missing` with the runtime alone, `On`
  with the same package's `d3d12SDKLayers.dll` beside it, `Mismatched` on the system runtime of
  the machine above). `ackee_render::backend::d3d12_validation` reads it for the renderer's
  log and for the tests, and `scripts/fetch-agility.ps1 -DebugLayer` puts the layer there.
- **Test:** `crates/ackee_render/tests/d3d12_debug_layer.rs`: an instance that asks for
  validation finds the D3D12 adapter an instance that does not ask finds, twice in one process.
  On a machine with a matching layer that holds that the check takes nothing away; on one
  without, it is the fallback itself. `crates/ackee_render/tests/d3d12_validation.rs`: on the
  Agility SDK with its own debug layer the state is `On` and a device opens; on the runtime
  alone D3D12 still opens and the remedy names the script.
- **Rebase notes:** the hook is straight after `debug_controller.EnableDebugLayer()` in
  `enable_debug_layer`, before GPU-based validation is set (which is skipped with the layer).
  Both factory kinds are covered: `Legacy` asks `D3D12CreateDevice`, `Independent` (the Agility
  SDK) asks its `ID3D12DeviceFactory`. `note_debug_layer` is called on each way out of the
  function (the two failures to get the debug interface, the fallback, and once after
  `EnableDebugLayer`). If upstream reports a device-creation failure under the
  debug layer in a way the engine can act on, or retries without it, use that and drop this.
- **Drop when:** a wgpu release opens D3D12 without the debug layer where the layer stops every
  device from opening.

### 10. Early depth tests on Metal (the engine's own, 100A2)

- **Files:** `src/metal/adapter.rs` (`SHADER_EARLY_DEPTH_TEST` among the features every Metal
  adapter reports); `src/metal/device.rs` (`load_shader`: a fragment entry point whose
  `early_depth_test` is `Force` has `[[early_fragment_tests]]` put in front of its definition in
  naga's MSL, by `force_early_fragment_tests`).
- **Reason:** the same as entry 4's on D3D12. Texture streaming's feedback writes a storage
  buffer from the forward pass's fragment shaders, and Metal runs the depth test after such a
  shader unless it carries `[[early_fragment_tests]]`, which every Metal fragment function may.
  wgpu 30's Metal back end neither reports `SHADER_EARLY_DEPTH_TEST` nor carries
  `@early_depth_test(force)` into MSL (naga's MSL writer drops it). On an Apple M2 the late
  test lost the bottom row of every quad the forward pass drew over the pre-pass's depth.
- **Test:** `crates/ackee_render/tests/texture_streaming.rs`
  (`a_settled_scene_draws_the_fully_resident_frame`, over the pre-pass) on Metal;
  `crates/ackee_render/tests/metal.rs` prints that the adapter reports the feature.
- **Rebase notes:** the hook is after `msl::write_string` in `load_shader`'s naga path, keyed on
  the naga module's entry point and the name the writer reported (`entry_point_names`); it
  looks for the first top-level `fragment ` line naming the function. If naga's MSL writer
  starts emitting `[[early_fragment_tests]]`, drop the device half; if wgpu's Metal adapter
  reports the feature, the adapter half.
- **Drop when:** a wgpu release supports `SHADER_EARLY_DEPTH_TEST` on Metal.

### 11. Metal presents with a minimum duration (the engine's own, 100A12)

- **Files:** `Cargo.toml` (objc2-metal's `objc2-core-foundation` feature, which the method
  needs); `src/metal/mod.rs` (`Surface::min_present_duration`, an atomic; `SurfaceTexture`
  carries it from the acquire; `Queue::present` calls
  `presentDrawable:afterMinimumDuration:` where it is above 0, and `presentDrawable:` as before
  otherwise); `src/metal/surface.rs` (`Surface::set_min_present_duration` and
  `min_present_duration`, which the engine reaches through `wgpu::Surface::as_hal`).
- **Reason:** a frame rate limit below the display's rate (30 on 60 Hz) started every frame on
  the display link's tick, yet reached the screen in pairs one refresh and three apart: Metal
  shows a drawable at the first refresh after its command buffer completes, and the GPU
  finished either side of a refresh from one frame to the next. Asking each frame to stay on
  screen at least the limit's interval less half a refresh keeps every frame on the refresh the
  limit means it for. wgpu 30 has no way to ask for a minimum duration.
- **Test:** `crates/ackee_engine/src/frame_pacing.rs`
  (`a_frame_stays_on_screen_the_refreshes_the_limit_gives_it_less_half_of_one`) for the
  duration the engine asks; the measured run on the Mac is in `docs/perf.md`, under *Frame
  pacing on the Mac*.
- **Rebase notes:** the field and the branch in `Queue::present` are all of it; a present with
  a transaction (`presentsWithTransaction`) is untouched.
- **Drop when:** wgpu lets a surface ask for a minimum present duration or a present time.

### 12. An interposer between the engine and the graphics API (the engine's own, 117a)

- **Files:** `src/vulkan/instance.rs` (`Instance::init_with_entry`: `init_with_callback` through
  entry points the caller loaded; `init_with_callback` loads the system's and calls it);
  `src/dx12/mod.rs` (`Interposer`, `Instance::set_interposer`; the instance, its adapters and its
  window surfaces carry it; `Queue::_made_by` and `Device::_queue_made_by`; a window's swapchain is
  made by the interposer's proxy of the factory); `src/dx12/adapter.rs` (`open` tells the
  interposer of the device and makes the command queue through its proxy of it);
  `src/dx12/device.rs`, `src/dx12/instance.rs` (the fields passed on).
- **Reason:** NVIDIA Streamline ([ADR 0149](../docs/adr/0149-nvidia-streamline.md)) stands between
  a program and its graphics API. On Vulkan that is its own `vkGetInstanceProcAddr`, so the
  instance, the device and the swapchain are made and presented through it, and it adds the
  extensions, features and queues it needs itself. On D3D12 it replaces the two interfaces it
  watches, the device that makes the queue and the factory that makes the swapchain, with
  proxies; everything else calls D3D12 directly. wgpu 30 always loads the system's Vulkan loader
  and offers no way to replace either D3D12 interface. An instance with no interposer runs exactly
  what upstream runs.
- **The two extra device fields** are there because Streamline's queue proxy points back at its
  device proxy without holding a reference: with the device proxy released, making the swapchain
  crashed. They are declared after the queue they keep valid, so they are dropped after it.
- **Test:** `crates/ackee_engine/tests/streamline.rs` (a window on each backend whose generated
  frames come out of the proxied swapchain, resized and with generation switched off and on), with
  `ACKEE_REQUIRE_STREAMLINE=1`.
- **Rebase notes:** Vulkan: where `init_with_callback` loads `ash::Entry`. D3D12: every
  constructor of `Instance`, `Adapter`, `Surface`, `Device` and `Queue`, `CreateCommandQueue` in
  `Adapter::open`, and `CreateSwapChainForHwnd` in `Surface::configure`. Only the window handle
  target goes through the interposer; the composition targets do not.
- **Drop when:** a wgpu release takes an `ash::Entry` for its Vulkan instance and lets a caller
  replace the D3D12 device and factory its queue and swapchain are made by.

## naga 30.0.1

- **Source:** the crates.io package `naga` 30.0.1 (upstream commit
  `40f4a34ebaf56f9a046231f54125ad046239d3f3`, the same as wgpu-hal's, recorded in
  `.cargo_vcs_info.json`), copied unchanged apart from the list below; the package's `Cargo.lock`
  and `.cargo/config.toml` were left out. Licence: MIT OR Apache-2.0 (`LICENSE.MIT`,
  `LICENSE.APACHE`).
- **Also carried by:** `ackee package --static`, through the same `[patch.crates-io]` section
  `crates/ackee_cli/src/static_player.rs` repeats.
- **Drop the directory when** every change below is dropped.

### 1. HLSL ray queries that allow opacity micromaps (the engine's own, 28h)

- **Files:** `src/back/hlsl/mod.rs` (`Options::ray_query_allow_opacity_micromaps`, false by
  default); `src/back/hlsl/writer.rs` (`TypeInner::RayQuery` is written
  `RayQuery<RAY_FLAG_NONE, RAYQUERY_FLAG_ALLOW_OPACITY_MICROMAPS>` where the option is set and the
  shader model is 6.9 or above, and `RayQuery<RAY_FLAG_NONE>` as before otherwise).
- **Reason:** DXR 1.2 has a ray query traverse a BLAS's opacity micromaps only when the
  `RayQuery` object is declared with Shader Model 6.9's second template argument; naga 30
  hard-codes `RayQuery<RAY_FLAG_NONE>`. The patched wgpu-hal (change 5 above) sets the option on
  a device of raytracing tier 1.2 compiling Shader Model 6.9, so no other device's HLSL changes.
- **Test:** as wgpu-hal's change 5. Without the flag the D3D12 ray queries ignore the micromaps
  altogether: with the option forced off, the layout proof found 81 of its 170 micro-triangles
  answered against their state, every one of them hit as a candidate (checked 2026-10-03 on the
  RTX 4070 with the Agility SDK 1.619.6 and DXC 1.9).
- **Rebase notes:** the `RayQuery` arm of `write_value_type`; if naga grows constant ray flags,
  the template's first argument may become something other than `RAY_FLAG_NONE`, and this
  argument follows it.
- **Drop when:** a naga release writes `RAYQUERY_FLAG_ALLOW_OPACITY_MICROMAPS` (or lets the caller
  ask for it), and the engine moves to it.
