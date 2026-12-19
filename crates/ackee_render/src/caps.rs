//! What the GPU can do, reduced to two tiers every rendering feature is written against.
//!
//! - [`Tier::Full`]: WebGPU-class. Compute shaders, storage buffers in every stage, indirect
//!   draws. Desktop Vulkan, Metal and D3D12, and WebGPU in browsers.
//! - [`Tier::Downlevel`]: WebGL2-class. No compute, no storage buffers; data goes through
//!   uniform buffers and textures. wgpu's GL backend, WebGL2 and old mobile GPUs.
//!
//! Features state what they do on each tier. `ACKEE_RENDER_TIER=downlevel` forces the
//! Downlevel tier on a capable GPU, for testing.
//!
//! Ray tracing is not a third tier: [`RenderCaps::ray_query`] is a capability axis on top of
//! Full, like compressed textures. A feature that uses it says what it does on Full without it
//! and on Downlevel, and the Downlevel output is unchanged either way. `ACKEE_RAY_TRACING=off`
//! forces the fallbacks on a GPU that has ray queries, for tests.
//!
//! Mesh shaders are the same kind of axis. [`RenderCaps::gpu_driven`] says the GPU can cull
//! meshlets in a compute pass and draw them through indirect arguments it wrote itself, which
//! every Full GPU can; [`RenderCaps::mesh_shaders`] says it can also do it with task and mesh
//! shaders, which skips the indirect arguments where it exists and draws the same frame where
//! it does not. `ACKEE_MESH_SHADERS=off` takes the second away, leaving the compute path, and
//! `ACKEE_GPU_DRIVEN=off` takes both away, leaving the vertex path a Downlevel GPU draws with.
//!
//! DLSS is one more (Phase 22). [`RenderCaps::dlss`] says NVIDIA's upscaler can be driven on
//! this device: DLSS asked for when the renderer was made ([`crate::allow_dlss`], which the
//! windowed player calls, or `ACKEE_DLSS=on`), the Full tier, an NVIDIA GPU on the Vulkan or
//! D3D12 backend, the `ackee_ngx` shim built with the DLSS SDK beside the executable, and on
//! Vulkan a device created with the extensions NGX needs. Asking for DLSS without it draws with
//! the portable FSR, and `ACKEE_DLSS=off` forces that on a machine that has it.
//!
//! DLSS Ray Reconstruction sits on top of both DLSS and ray queries (Phase 22f):
//! [`RenderCaps::ray_reconstruction`] says NVIDIA's denoiser can take the traced reflections'
//! raw rays in place of Phase 16's denoiser. It needs [`RenderCaps::dlss`],
//! [`RenderCaps::ray_query`] and a shim of interface 2; `ACKEE_RAY_RECONSTRUCTION=off` keeps
//! Super Resolution and the engine's own denoiser on a machine that has it.
//!
//! RTX Mega Geometry is one more on top of ray queries (Phase 23, ADR 0063):
//! [`RenderCaps::mega_geometry`] says the ray scene can build its acceleration structures from
//! virtual geometry's clusters, which needs the renderer's device made with
//! `VK_NV_cluster_acceleration_structure` on Vulkan ([`crate::mega_geometry::allow_mega_geometry`],
//! which the windowed player calls, or `ACKEE_MEGA_GEOMETRY=on`). Everywhere else the ray scene
//! is exactly what it was.

/// A rendering capability tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tier {
    Full,
    Downlevel,
}

impl Tier {
    /// The shader define for this tier (`TIER_FULL` or `TIER_DOWNLEVEL`).
    pub fn define(self) -> &'static str {
        match self {
            Self::Full => "TIER_FULL",
            Self::Downlevel => "TIER_DOWNLEVEL",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Downlevel => "downlevel",
        }
    }
}

/// The capabilities rendering features check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderCaps {
    pub tier: Tier,
    pub compute_shaders: bool,
    pub storage_buffers: bool,
    pub indirect_draws: bool,
    pub max_texture_size: u32,
    /// BC1-7 textures upload as they are (`TEXTURE_COMPRESSION_BC`); without it, cooked
    /// textures are decoded to RGBA8 on the CPU. Independent of the tier.
    pub compressed_textures: bool,
    /// ASTC LDR textures upload as they are (`TEXTURE_COMPRESSION_ASTC`): every Apple GPU, and
    /// the phones'. Without it, a phone's cook decodes on the CPU (Phase 100A11).
    pub astc_textures: bool,
    /// 32-bit float color targets (`R32Float`) can be rendered to. Without them (some WebGL2
    /// devices, llvmpipe's GLES context), the screen-space passes pack depth into 8-bit
    /// channels instead. Independent of the tier.
    pub float_render_targets: bool,
    /// Shaders can trace acceleration structures (`EXPERIMENTAL_RAY_QUERY`). Needs the Full
    /// tier and an adapter that offers the feature; see [`RenderCaps::why_no_ray_query`] for
    /// what to do when a card that should have it does not. `ACKEE_RAY_TRACING=off` clears it.
    pub ray_query: bool,
    /// Material textures can be bound as one partially bound array indexed non-uniformly, so a
    /// traced hit can read the material it landed on. Needs the Full tier.
    pub bindless_materials: bool,
    /// Static meshes are culled per meshlet in compute passes and drawn through indirect
    /// arguments the GPU wrote, instead of being culled per object on the CPU. Compute
    /// shaders, storage buffers and indirect draws, which is what the Full tier is — so this
    /// is on wherever Full is, and is its own field so the meshlet paths read as what they
    /// need rather than as the name of a tier.
    pub gpu_driven: bool,
    /// Meshlets can be drawn by task and mesh shaders (`EXPERIMENTAL_MESH_SHADER`) rather than
    /// by a compute cull writing indirect arguments. Needs [`RenderCaps::gpu_driven`], the
    /// feature, and limits at least as high as wgpu's recommended minimums.
    /// `ACKEE_MESH_SHADERS=off` clears it.
    pub mesh_shaders: bool,
    /// Shaders can `atomicMax` a 64-bit word in a storage buffer (`SHADER_INT64` and
    /// `SHADER_INT64_ATOMIC_MIN_MAX`), which virtual geometry's compute rasterizer writes a
    /// pixel's depth and id with in one pass rather than two (Phase 86e). Needs
    /// [`RenderCaps::gpu_driven`].
    pub wide_atomics: bool,
    /// NVIDIA DLSS can run here: asked for when the renderer was made ([`crate::allow_dlss`]
    /// or `ACKEE_DLSS=on`; off otherwise), the Full tier, an NVIDIA adapter on the Vulkan or D3D12
    /// backend, a loadable `ackee_ngx` shim of interface 1 or later, and on Vulkan a device
    /// created with NGX's extensions. [`RenderCaps::detect`] answers the adapter's part and the
    /// renderer narrows it to its device; see [`RenderCaps::why_no_dlss`] for the reason when
    /// it is off. `ACKEE_DLSS=off` clears it.
    pub dlss: bool,
    /// DLSS Ray Reconstruction can denoise and upscale the traced reflections in one pass:
    /// [`RenderCaps::dlss`], [`RenderCaps::ray_query`], and an `ackee_ngx` shim of interface 2
    /// (whether the driver and `nvngx_dlssd.dll` agree is only known once the feature is made
    /// on the device, and a renderer that finds they do not clears this). See
    /// [`RenderCaps::why_no_ray_reconstruction`] for the reason when it is off.
    /// `ACKEE_RAY_RECONSTRUCTION=off` clears it.
    pub ray_reconstruction: bool,
    /// The ray scene builds virtual models' acceleration structures from their clusters (RTX
    /// Mega Geometry): [`RenderCaps::ray_query`], bindless materials and the GPU-driven path,
    /// and a Vulkan device made with `VK_NV_cluster_acceleration_structure`, which happens only
    /// where it was asked for ([`crate::mega_geometry::allow_mega_geometry`] or
    /// `ACKEE_MEGA_GEOMETRY=on`). The adapter cannot answer it; the renderer sets it from its
    /// device. [`crate::Renderer::set_mega_geometry`] turns its use off and on.
    pub mega_geometry: bool,
    /// Not a capability but a build choice the caps carry to the shader builder, as
    /// [`RenderCaps::float_render_targets`] is: whether the material shaders write texture
    /// streaming's feedback (Phase 28i, `TEXTURE_FEEDBACK`). The renderer turns it on when its
    /// first texture streams, on the Full tier, and every pipeline is built again; a renderer
    /// that streams nothing never builds it.
    pub texture_feedback: bool,
    /// Fragment shaders can force the depth test before they run (`@early_depth_test(force)`,
    /// wgpu's `SHADER_EARLY_DEPTH_TEST`): Vulkan's own, and D3D12's through the vendored
    /// wgpu-hal (`[earlydepthstencil]`). Texture streaming's feedback writes a storage buffer
    /// from the forward pass, which would otherwise make a GPU run the depth test after the
    /// shader and shade every hidden fragment of a pass drawn over the pre-pass's depth; with
    /// this the test still runs first there (Phase 28i).
    pub early_depth_test: bool,
    /// A fragment shader that says its own depth can promise it lies behind its triangle's
    /// (`@early_depth_test(greater_equal)`), so the GPU still drops what is hidden before the
    /// shader runs. Vulkan's `DepthGreater`; D3D12's shaders are written without the promise.
    pub conservative_depth: bool,
    /// Masked meshes trace through opacity micromaps baked from their alpha (Phase 28h): asked
    /// for when the renderer was made ([`crate::opacity_micromap::allow_opacity_micromaps`] or
    /// `ACKEE_OPACITY_MICROMAPS=on`), [`RenderCaps::ray_query`] and bindless materials, and a
    /// Vulkan device made with `VK_EXT_opacity_micromap` or a D3D12 device of raytracing tier
    /// 1.2 compiling Shader Model 6.9 (DXC 1.9 and the Agility SDK 1.619). The renderer sets it
    /// from its device; [`RenderCaps::why_no_opacity_micromaps`] says why it is off.
    /// [`crate::Renderer::set_opacity_micromaps`] turns its use off and on.
    pub opacity_micromaps: bool,
    /// What the driver reports underneath wgpu: D3D12's feature level, shader model and
    /// raytracing, variable-rate shading, mesh shader and sampler feedback tiers, or Vulkan's
    /// equivalents (Phase 28d). Asked once when a renderer's device is made; **descriptive
    /// only** — no feature switches on it, each checks its own axis above.
    pub native: crate::native_caps::NativeCaps,
}

impl RenderCaps {
    /// Storage buffers per shader stage the Full tier relies on (WebGPU guarantees 8).
    pub(crate) const FULL_STORAGE_BUFFERS: u32 = 8;

    /// Sampled textures per shader stage the Full tier's forward pass binds (WebGPU guarantees
    /// 16, which the Downlevel tier keeps to; `tests/binding_budget.rs` counts both). Desktop
    /// GPUs and Apple's from the A13 on offer 96 or more; the iOS Simulator's GPU offers 23
    /// (Phase 100A7), and runs Downlevel.
    pub const FULL_SAMPLED_TEXTURES: u32 = 32;

    /// What the Full tier's shaders use beyond WebGPU's floor: cube map arrays (the
    /// reflection probes) and comparison samplers (shadows). The iOS Simulator's GPU has
    /// neither.
    pub const FULL_DOWNLEVEL_FLAGS: wgpu::DownlevelFlags =
        wgpu::DownlevelFlags::CUBE_ARRAY_TEXTURES.union(wgpu::DownlevelFlags::COMPARISON_SAMPLERS);

    /// Limits a test device has: wgpu's defaults with an Apple-class 96 sampled textures a
    /// stage, so that the Full tier is there to choose.
    #[cfg(test)]
    pub(crate) fn full_test_limits() -> wgpu::Limits {
        wgpu::Limits {
            max_sampled_textures_per_shader_stage: 96,
            ..Default::default()
        }
    }

    /// What an adapter must have for [`RenderCaps::ray_query`]. The geometry arena keeps
    /// positions as `Float32x3`, which every ray-tracing adapter accepts as BLAS input, so
    /// `EXTENDED_ACCELERATION_STRUCTURE_VERTEX_FORMATS` is asked for where it exists but is
    /// not required here.
    pub const RAY_QUERY_FEATURES: wgpu::Features = wgpu::Features::EXPERIMENTAL_RAY_QUERY;

    /// What an adapter must have for [`RenderCaps::mesh_shaders`]. Task and mesh shaders are
    /// one feature in wgpu; multiview and point output are separate ones the engine does not
    /// use. `PRIMITIVE_INDEX` too: virtual geometry's mesh raster hands each triangle's id to
    /// the fragment stage as its primitive index (`virtual_mesh.wgsl`). Every GPU with mesh
    /// shaders has it — it is the geometry-shader feature on Vulkan, and always there on D3D12.
    pub const MESH_SHADER_FEATURES: wgpu::Features =
        wgpu::Features::EXPERIMENTAL_MESH_SHADER.union(wgpu::Features::PRIMITIVE_INDEX);

    /// What an adapter must have for [`RenderCaps::wide_atomics`]: 64-bit integers in shaders,
    /// and `atomicMin` and `atomicMax` on them in storage buffers.
    pub const WIDE_ATOMIC_FEATURES: wgpu::Features =
        wgpu::Features::SHADER_INT64.union(wgpu::Features::SHADER_INT64_ATOMIC_MIN_MAX);

    /// What an adapter must have for [`RenderCaps::bindless_materials`]: an array of textures
    /// in a binding, indexed by a value that differs between the lanes of a wave, with holes
    /// where a material has no map of that kind.
    pub const BINDLESS_FEATURES: wgpu::Features = wgpu::Features::TEXTURE_BINDING_ARRAY
        .union(wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING)
        .union(wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY);

    /// Whether `ACKEE_RAY_TRACING` asks for the fallbacks. Anything but `off`, `0` or `false`
    /// leaves ray tracing to the adapter.
    pub fn ray_tracing_forced_off() -> bool {
        forced_off("r.ray_tracing")
    }

    /// Whether `ACKEE_MESH_SHADERS` asks for the compute culling path on a GPU that has mesh
    /// shaders. The two paths draw the same frame, which is how the tests compare them on one
    /// machine.
    pub fn mesh_shaders_forced_off() -> bool {
        forced_off("r.mesh_shaders")
    }

    /// Whether `ACKEE_GPU_DRIVEN` asks for the vertex path on a GPU that can drive itself.
    /// The meshlet path draws the same frame as the vertex one, and this is how a frame that
    /// looks wrong is narrowed down to which of the two drew it.
    pub fn gpu_driven_forced_off() -> bool {
        forced_off("r.gpu_driven")
    }

    /// Whether `ACKEE_DLSS` asks for the portable FSR on a machine that could run DLSS. It also
    /// keeps the renderer's instance and device exactly as a machine without DLSS makes them,
    /// whatever [`crate::allow_dlss`] asked for.
    pub fn dlss_forced_off() -> bool {
        forced_off("r.dlss")
    }

    /// Whether `ACKEE_RAY_RECONSTRUCTION` asks for Super Resolution and the engine's own
    /// reflection denoiser on a machine that could run Ray Reconstruction.
    pub fn ray_reconstruction_forced_off() -> bool {
        forced_off("r.ray_reconstruction")
    }

    /// Why DLSS Ray Reconstruction cannot run with `caps` (a renderer's, already narrowed to
    /// its device) on `adapter`, or `None` when it can, which is what
    /// [`RenderCaps::ray_reconstruction`] is. The shim is only asked where DLSS already runs.
    pub fn why_no_ray_reconstruction(adapter: &wgpu::Adapter, caps: &RenderCaps) -> Option<String> {
        Self::why_no_ray_reconstruction_from_parts(
            Self::ray_reconstruction_forced_off(),
            caps.dlss,
            caps.ray_query,
            || {
                ackee_upscale::dlss::DlssRayReconstruction::available(&adapter.get_info())
                    .map_err(|error| why(&error))
            },
        )
    }

    /// [`Self::why_no_ray_reconstruction`] over its parts, so it can be tested without a GPU:
    /// the override, whether DLSS runs, whether the device traces, and -- asked last, since it
    /// loads the shim -- whether the shim offers Ray Reconstruction.
    pub fn why_no_ray_reconstruction_from_parts(
        forced_off: bool,
        dlss: bool,
        ray_query: bool,
        probe: impl FnOnce() -> Result<(), String>,
    ) -> Option<String> {
        if forced_off {
            return Some("ACKEE_RAY_RECONSTRUCTION asks for the engine's denoiser".to_owned());
        }
        if !dlss {
            return Some("Ray Reconstruction needs DLSS".to_owned());
        }
        if !ray_query {
            return Some(
                "Ray Reconstruction denoises ray-traced reflections; there are no ray queries"
                    .to_owned(),
            );
        }
        probe().err()
    }

    /// Why masked meshes trace without opacity micromaps on `device`, or `None` where they can
    /// trace with them. `caps` are the renderer's, narrowed to the device.
    pub fn why_no_opacity_micromaps(device: &wgpu::Device, caps: &RenderCaps) -> Option<String> {
        Self::why_no_opacity_micromaps_from_parts(
            crate::opacity_micromap::forced_off(),
            crate::opacity_micromap::asked_for(),
            caps.ray_query && caps.bindless_materials,
            device.adapter_info().backend,
            || crate::opacity_micromap::device_supports(device),
        )
    }

    /// [`Self::why_no_opacity_micromaps`] over its parts, so it can be tested without a GPU: the
    /// override, whether micromaps were asked for when the renderer was made, whether the ray
    /// scene is there at all, the backend, and -- asked last, since it reads the device --
    /// whether the device builds them.
    pub fn why_no_opacity_micromaps_from_parts(
        forced_off: bool,
        asked_for: bool,
        traced: bool,
        backend: wgpu::Backend,
        device: impl FnOnce() -> Result<(), String>,
    ) -> Option<String> {
        if forced_off {
            return Some("ACKEE_OPACITY_MICROMAPS asks for the fallback".to_owned());
        }
        if !asked_for {
            return Some(
                "opacity micromaps were not asked for when the renderer was made \
                 (ackee_render::opacity_micromap::allow_opacity_micromaps, or \
                 ACKEE_OPACITY_MICROMAPS=on)"
                    .to_owned(),
            );
        }
        if !traced {
            return Some("there is no ray scene: micromaps need ray queries".to_owned());
        }
        if !matches!(backend, wgpu::Backend::Vulkan | wgpu::Backend::Dx12) {
            return Some(format!(
                "the {backend:?} backend has no opacity micromaps (Vulkan and D3D12 do)"
            ));
        }
        device().err()
    }

    /// Why DLSS cannot run on a renderer's adapter and device, or `None` when it can (which is
    /// what [`RenderCaps::dlss`] is). `tier` is the tier the renderer draws on. Where DLSS was
    /// not asked for ([`crate::allow_dlss`]), the shim is not loaded to answer.
    pub fn why_no_dlss(
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        tier: Tier,
    ) -> Option<String> {
        Self::why_no_dlss_from_parts(
            tier,
            Self::dlss_forced_off(),
            crate::dlss_device::dlss_asked_for(),
            || ackee_upscale::dlss::probe(&adapter.get_info()).map_err(|error| why(&error)),
            || crate::dlss_device::ngx_extensions_enabled(adapter, device),
        )
    }

    /// [`Self::why_no_dlss`] over its parts, so it can be tested without a GPU: the tier, the
    /// override, whether DLSS was asked for when the renderer was made, what
    /// [`ackee_upscale::dlss::probe`] says of the adapter (its vendor, backend and the shim) and
    /// -- asked last, since it reads the device -- whether the device has the Vulkan extensions
    /// NGX needs (always fine on D3D12). The last two are only asked when everything before
    /// them is fine.
    pub fn why_no_dlss_from_parts(
        tier: Tier,
        forced_off: bool,
        asked_for: bool,
        probe: impl FnOnce() -> Result<(), String>,
        extensions: impl FnOnce() -> Result<(), String>,
    ) -> Option<String> {
        if forced_off {
            return Some("ACKEE_DLSS asks for the fallback".to_owned());
        }
        if !asked_for {
            return Some(
                "DLSS was not asked for when the renderer was made (ackee_render::allow_dlss, \
                 or ACKEE_DLSS=on)"
                    .to_owned(),
            );
        }
        if tier != Tier::Full {
            return Some("DLSS needs the Full tier".to_owned());
        }
        probe().and_then(|()| extensions()).err()
    }
    /// Whether some limits reach what a mesh pipeline needs: wgpu's recommended minimums,
    /// which are the lowest values any desktop implementation offers. A GPU with the feature
    /// but smaller limits (the Intel Macs cap a mesh workgroup low enough that mesh shaders
    /// stop being worth it) takes the compute path, at the cost of a little throughput.
    /// Whether a *device* built to these limits can run the meshlet cull, whose bind group is
    /// eight storage buffers in one compute stage — exactly the floor the Full tier is detected
    /// against, and twice wgpu's downlevel default.
    ///
    /// [`RenderCaps::detect`] answers from the adapter, which is what the adapter *could* give;
    /// this is what was actually asked for. A device built below it while the caps say
    /// `gpu_driven` is a validation error waiting for the first frame that culls.
    pub fn gpu_driven_limits(limits: &wgpu::Limits) -> bool {
        limits.max_storage_buffers_per_shader_stage >= Self::FULL_STORAGE_BUFFERS
    }

    pub fn mesh_shader_limits(limits: &wgpu::Limits) -> bool {
        let wanted =
            wgpu::Limits::downlevel_defaults().using_recommended_minimum_mesh_shader_values();
        // Only the mesh-shader limits; the rest of `wanted` is the baseline the device is
        // already created against.
        [
            (
                wanted.max_task_workgroup_total_count,
                limits.max_task_workgroup_total_count,
            ),
            (
                wanted.max_task_workgroups_per_dimension,
                limits.max_task_workgroups_per_dimension,
            ),
            (
                wanted.max_mesh_workgroup_total_count,
                limits.max_mesh_workgroup_total_count,
            ),
            (
                wanted.max_mesh_workgroups_per_dimension,
                limits.max_mesh_workgroups_per_dimension,
            ),
            (
                wanted.max_task_invocations_per_workgroup,
                limits.max_task_invocations_per_workgroup,
            ),
            (
                wanted.max_task_invocations_per_dimension,
                limits.max_task_invocations_per_dimension,
            ),
            (
                wanted.max_mesh_invocations_per_workgroup,
                limits.max_mesh_invocations_per_workgroup,
            ),
            (
                wanted.max_mesh_invocations_per_dimension,
                limits.max_mesh_invocations_per_dimension,
            ),
            (wanted.max_task_payload_size, limits.max_task_payload_size),
            (
                wanted.max_mesh_output_vertices,
                limits.max_mesh_output_vertices,
            ),
            (
                wanted.max_mesh_output_primitives,
                limits.max_mesh_output_primitives,
            ),
        ]
        .iter()
        .all(|&(wanted, have)| have >= wanted)
    }

    /// Why an adapter that looks like it should trace does not, or `None` when there is
    /// nothing to explain.
    ///
    /// Worth a sentence because the answer is not where anyone looks for it. wgpu's D3D12
    /// backend implements ray queries through DXR, but the feature is Shader Model 6.5 and
    /// wgpu compiles HLSL with FXC unless DXC is there to be found, and FXC stops at Shader
    /// Model 5.1. So a card with hardware raytracing reports the feature missing, and the
    /// backend gets the blame for the compiler's limit.
    pub fn why_no_ray_query(adapter: &wgpu::Adapter) -> Option<&'static str> {
        Self::why_no_ray_query_from_parts(
            adapter.features(),
            adapter.get_info().backend,
            Self::ray_tracing_forced_off(),
        )
    }

    /// [`Self::why_no_ray_query`] over its parts, so it can be tested without a GPU.
    pub fn why_no_ray_query_from_parts(
        features: wgpu::Features,
        backend: wgpu::Backend,
        forced_off: bool,
    ) -> Option<&'static str> {
        if forced_off {
            return Some("ACKEE_RAY_TRACING asks for the fallback");
        }
        if features.contains(Self::RAY_QUERY_FEATURES) {
            return None;
        }
        if backend == wgpu::Backend::Dx12 {
            return Some(concat!(
                "the D3D12 backend needs DXC for Shader Model 6.5: put dxcompiler.dll ",
                "and dxil.dll beside the executable",
            ));
        }
        Some("the adapter does not offer ray queries")
    }

    /// Why an adapter that could draw meshlets with mesh shaders does not, or `None` when there
    /// is nothing to explain. On D3D12 mesh shaders are Shader Model 6.5, like ray queries, so a
    /// missing DXC turns them off too and the compute cull draws the same frame instead.
    pub fn why_no_mesh_shaders(adapter: &wgpu::Adapter) -> Option<&'static str> {
        Self::why_no_mesh_shaders_from_parts(
            adapter.features(),
            &adapter.limits(),
            adapter.get_info().backend,
            Self::mesh_shaders_forced_off() || Self::gpu_driven_forced_off(),
        )
    }

    /// [`Self::why_no_mesh_shaders`] over its parts, so it can be tested without a GPU.
    pub fn why_no_mesh_shaders_from_parts(
        features: wgpu::Features,
        limits: &wgpu::Limits,
        backend: wgpu::Backend,
        forced_off: bool,
    ) -> Option<&'static str> {
        if forced_off {
            return Some("ACKEE_MESH_SHADERS or ACKEE_GPU_DRIVEN asks for the fallback");
        }
        if backend == wgpu::Backend::Metal {
            return Some(METAL_MESH_SHADERS);
        }
        if features.contains(Self::MESH_SHADER_FEATURES) {
            return (!Self::mesh_shader_limits(limits))
                .then_some("the adapter's mesh shader limits are below the renderer's floor");
        }
        if backend == wgpu::Backend::Dx12 {
            return Some(concat!(
                "the D3D12 backend needs DXC for Shader Model 6.5: put dxcompiler.dll ",
                "and dxil.dll beside the executable",
            ));
        }
        Some("the adapter does not offer mesh shaders")
    }

    /// The capabilities of an adapter, honouring `ACKEE_RENDER_TIER` and `ACKEE_RAY_TRACING`.
    pub fn detect(adapter: &wgpu::Adapter) -> Self {
        let requested = ackee_core::cvar::text_given("r.render_tier");
        let float_targets = adapter
            .get_texture_format_features(wgpu::TextureFormat::R32Float)
            .allowed_usages
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT);
        let forced_off = Self::ray_tracing_forced_off();
        let detected = Self::from_parts(
            &adapter.get_downlevel_capabilities(),
            &adapter.limits(),
            adapter.features(),
            adapter.get_info().backend,
            requested.as_deref(),
        );
        Self {
            float_render_targets: float_targets,
            ray_query: detected.ray_query && !forced_off,
            gpu_driven: detected.gpu_driven && !Self::gpu_driven_forced_off(),
            mesh_shaders: detected.mesh_shaders
                && !Self::gpu_driven_forced_off()
                && !Self::mesh_shaders_forced_off(),
            wide_atomics: detected.wide_atomics && !Self::gpu_driven_forced_off(),
            // The adapter's part; the renderer narrows it by the device's extensions.
            // Only where DLSS was asked for is the shim loaded to answer.
            dlss: detected.tier == Tier::Full
                && crate::dlss_device::dlss_asked_for()
                && ackee_upscale::dlss::probe(&adapter.get_info()).is_ok(),
            // Answered by the renderer once DLSS and ray queries are narrowed to its device
            // ([`RenderCaps::why_no_ray_reconstruction`]).
            ray_reconstruction: false,
            // A property of the device the renderer makes, which it sets.
            mega_geometry: false,
            opacity_micromaps: false,
            ..detected
        }
    }

    /// The capabilities from their parts; `requested` is the `ACKEE_RENDER_TIER` value. Float
    /// render targets are assumed.
    pub fn from_parts(
        downlevel: &wgpu::DownlevelCapabilities,
        limits: &wgpu::Limits,
        features: wgpu::Features,
        backend: wgpu::Backend,
        requested: Option<&str>,
    ) -> Self {
        let flags = downlevel.flags;
        let compute_shaders = flags.contains(wgpu::DownlevelFlags::COMPUTE_SHADERS);
        let storage_buffers = limits.max_storage_buffers_per_shader_stage
            >= Self::FULL_STORAGE_BUFFERS
            && flags.contains(wgpu::DownlevelFlags::VERTEX_STORAGE);
        let indirect_draws = flags.contains(wgpu::DownlevelFlags::INDIRECT_EXECUTION);
        let textures = limits.max_sampled_textures_per_shader_stage >= Self::FULL_SAMPLED_TEXTURES
            && flags.contains(Self::FULL_DOWNLEVEL_FLAGS);
        let capable =
            compute_shaders && storage_buffers && textures && backend != wgpu::Backend::Gl;
        let tier = match requested.map(str::to_ascii_lowercase).as_deref() {
            Some("downlevel") => Tier::Downlevel,
            Some("full") if !capable => {
                tracing::warn!(
                    "ACKEE_RENDER_TIER=full, but the GPU only supports the downlevel tier"
                );
                Tier::Downlevel
            }
            Some("full") | None | Some("") => {
                if capable {
                    Tier::Full
                } else {
                    Tier::Downlevel
                }
            }
            Some(other) => {
                tracing::warn!(
                    value = other,
                    "unknown ACKEE_RENDER_TIER (expected full or downlevel)"
                );
                if capable { Tier::Full } else { Tier::Downlevel }
            }
        };
        // Downlevel features never use what the tier doesn't promise, even if it's there.
        let full = tier == Tier::Full;
        Self {
            tier,
            compute_shaders: full && compute_shaders,
            storage_buffers: full && storage_buffers,
            indirect_draws: full && indirect_draws,
            max_texture_size: limits.max_texture_dimension_2d,
            compressed_textures: features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
            astc_textures: features.contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC),
            float_render_targets: true,
            // The adapter's answer, not a backend list. wgpu 30 traces on Vulkan and on D3D12
            // (DXR 1.1, raytracing tier 1.1 and Shader Model 6.5), and its D3D12 backend only
            // reports the feature where DXC compiles for it: with FXC it is missing on hardware
            // that has it, which [`RenderCaps::why_no_ray_query`] explains (Phase 28b names
            // DXC rather than hoping for it, `crate::backend`).
            ray_query: full && features.contains(Self::RAY_QUERY_FEATURES),
            bindless_materials: full && features.contains(Self::BINDLESS_FEATURES),
            // The Full tier is compute, storage buffers and indirect draws, which is exactly
            // what a GPU-driven path needs. Spelled out rather than written as `full` so a
            // later change to the tier has to say what it means for meshlets.
            gpu_driven: full && compute_shaders && storage_buffers && indirect_draws,
            mesh_shaders: full
                && compute_shaders
                && storage_buffers
                && indirect_draws
                && features.contains(Self::MESH_SHADER_FEATURES)
                && Self::mesh_shader_limits(limits)
                && backend != wgpu::Backend::Metal,
            wide_atomics: full
                && compute_shaders
                && storage_buffers
                && indirect_draws
                && features.contains(Self::WIDE_ATOMIC_FEATURES),
            // The parts say nothing of the vendor or the shim, which [`RenderCaps::detect`]
            // asks the adapter about.
            dlss: false,
            ray_reconstruction: false,
            mega_geometry: false,
            texture_feedback: false,
            early_depth_test: full && features.contains(wgpu::Features::SHADER_EARLY_DEPTH_TEST),
            conservative_depth: full
                && backend == wgpu::Backend::Vulkan
                && features.contains(wgpu::Features::SHADER_EARLY_DEPTH_TEST),
            opacity_micromaps: false,
            // Asked of the device, not the adapter, by the renderer that makes one.
            native: crate::native_caps::NativeCaps::default(),
        }
    }
}

/// An upscaler's reason, without the "unavailable:" its `Display` puts in front.
pub(crate) fn why(error: &ackee_upscale::UpscaleError) -> String {
    match error {
        ackee_upscale::UpscaleError::Unavailable(why)
        | ackee_upscale::UpscaleError::Failed(why) => why.clone(),
    }
}

/// Whether an environment variable asks for a capability's fallback. Anything but `off`, `0`
/// or `false` leaves the answer to the adapter.
/// Whether console variable `name` (Phase 85b; its old `ACKEE_*` name still works) is `off`.
/// Why Metal draws meshlets with the compute cull (Phase 100A2). wgpu offers task and mesh
/// shaders on Apple GPUs from the M2 on, but the frames it draws with them on an M2 are wrong:
/// the clustered lights' market (`tests/clustered.rs`) loses every meshlet-drawn model and its
/// lighting, where the compute cull draws the frame the Downlevel tier does. Until that is
/// found in the vendored wgpu, Metal takes the compute path, which draws the same frame.
const METAL_MESH_SHADERS: &str = "wgpu's mesh shaders on Metal draw wrong frames (Phase 100A2); \
                                  the compute cull draws Metal's meshlets";

fn forced_off(name: &str) -> bool {
    ackee_core::cvar::forced_off(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_follow_capabilities_and_the_override() {
        let full = wgpu::DownlevelCapabilities::default();
        let limits = RenderCaps::full_test_limits();
        let webgl = wgpu::DownlevelCapabilities {
            flags: wgpu::DownlevelFlags::empty(),
            ..Default::default()
        };
        let webgl_limits = wgpu::Limits::downlevel_webgl2_defaults();
        let bc = wgpu::Features::TEXTURE_COMPRESSION_BC;
        let caps = |d, l, b, r| RenderCaps::from_parts(d, l, bc, b, r);

        let vulkan = caps(&full, &limits, wgpu::Backend::Vulkan, None);
        assert_eq!(vulkan.tier, Tier::Full);
        assert!(vulkan.compute_shaders && vulkan.storage_buffers && vulkan.compressed_textures);
        let no_bc = RenderCaps::from_parts(
            &full,
            &limits,
            wgpu::Features::empty(),
            wgpu::Backend::Vulkan,
            None,
        );
        assert!(!no_bc.compressed_textures);

        assert_eq!(
            caps(&webgl, &webgl_limits, wgpu::Backend::Gl, None).tier,
            Tier::Downlevel
        );
        // The GL backend stays Downlevel even when it reports compute.
        assert_eq!(
            caps(&full, &limits, wgpu::Backend::Gl, None).tier,
            Tier::Downlevel
        );

        let forced = caps(&full, &limits, wgpu::Backend::Vulkan, Some("downlevel"));
        assert_eq!(forced.tier, Tier::Downlevel);
        assert!(!forced.compute_shaders && !forced.storage_buffers && !forced.indirect_draws);
        assert_eq!(
            caps(&webgl, &webgl_limits, wgpu::Backend::Gl, Some("full")).tier,
            Tier::Downlevel,
            "Full can't be forced on a GPU without it"
        );
        assert_eq!(
            caps(&full, &limits, wgpu::Backend::Metal, Some("bogus")).tier,
            Tier::Full
        );
        assert_eq!(Tier::Downlevel.define(), "TIER_DOWNLEVEL");
    }

    /// The iOS Simulator's GPU (Phase 100A7): compute and storage buffers, but 23 sampled
    /// textures a stage and no cube map arrays or comparison samplers. Full's pipelines fail
    /// validation there, so it runs Downlevel; an iPhone's GPU runs Full.
    #[test]
    fn a_gpu_short_of_fulls_textures_runs_downlevel() {
        let caps = |flags, textures| {
            let downlevel = wgpu::DownlevelCapabilities {
                flags,
                ..Default::default()
            };
            let limits = wgpu::Limits {
                max_sampled_textures_per_shader_stage: textures,
                ..Default::default()
            };
            let bc = wgpu::Features::empty();
            RenderCaps::from_parts(&downlevel, &limits, bc, wgpu::Backend::Metal, None).tier
        };
        let all = wgpu::DownlevelFlags::all();
        let simulator = all
            - wgpu::DownlevelFlags::INDIRECT_EXECUTION
            - wgpu::DownlevelFlags::BASE_VERTEX
            - wgpu::DownlevelFlags::CUBE_ARRAY_TEXTURES
            - wgpu::DownlevelFlags::COMPARISON_SAMPLERS;
        assert_eq!(caps(simulator, 23), Tier::Downlevel, "the Simulator");
        assert_eq!(caps(all, 23), Tier::Downlevel, "too few textures");
        assert_eq!(caps(simulator, 96), Tier::Downlevel, "no cube map arrays");
        assert_eq!(caps(all, 96), Tier::Full, "an iPhone 14");
        assert_eq!(caps(all, RenderCaps::FULL_SAMPLED_TEXTURES), Tier::Full);
    }

    #[test]
    fn ray_queries_are_an_axis_on_top_of_full() {
        let downlevel = wgpu::DownlevelCapabilities::default();
        let limits = RenderCaps::full_test_limits();
        let ray = RenderCaps::RAY_QUERY_FEATURES | RenderCaps::BINDLESS_FEATURES;
        let caps = |features, requested| {
            RenderCaps::from_parts(
                &downlevel,
                &limits,
                features,
                wgpu::Backend::Vulkan,
                requested,
            )
        };

        let traced = caps(ray, None);
        assert!(traced.ray_query && traced.bindless_materials);
        // The two axes are read separately; the renderer is what insists on having both.
        assert!(!caps(RenderCaps::BINDLESS_FEATURES, None).ray_query);
        assert!(!caps(RenderCaps::RAY_QUERY_FEATURES, None).bindless_materials);
        assert!(
            !caps(
                RenderCaps::BINDLESS_FEATURES - wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY,
                None
            )
            .bindless_materials
        );
        // It is an axis on top of Full, so forcing Downlevel takes it away with everything else.
        let forced = caps(ray, Some("downlevel"));
        assert!(!forced.ray_query && !forced.bindless_materials);
    }

    /// Mesh shaders need the feature *and* limits that make a mesh pipeline worth compiling,
    /// and the GPU-driven path underneath them needs neither.
    #[test]
    fn mesh_shaders_are_an_axis_on_top_of_the_gpu_driven_path() {
        let downlevel = wgpu::DownlevelCapabilities::default();
        let webgl = wgpu::DownlevelCapabilities {
            flags: wgpu::DownlevelFlags::empty(),
            ..Default::default()
        };
        let big = RenderCaps::full_test_limits().using_recommended_minimum_mesh_shader_values();
        let plain = RenderCaps::full_test_limits();
        let mesh = RenderCaps::MESH_SHADER_FEATURES;
        let caps = |downlevel, limits, features, requested| {
            RenderCaps::from_parts(
                downlevel,
                limits,
                features,
                wgpu::Backend::Vulkan,
                requested,
            )
        };

        // Every Full GPU drives itself; mesh shaders want the feature as well.
        let full = caps(&downlevel, &plain, wgpu::Features::empty(), None);
        assert!(full.gpu_driven && !full.mesh_shaders);
        let with_mesh = caps(&downlevel, &big, mesh, None);
        assert!(with_mesh.gpu_driven && with_mesh.mesh_shaders);

        // The feature without the limits is a GPU the compute path has to carry.
        assert!(!caps(&downlevel, &plain, mesh, None).mesh_shaders);
        assert!(!RenderCaps::mesh_shader_limits(&plain));
        assert!(RenderCaps::mesh_shader_limits(&big));
        // One limit short of the minimum is short of it.
        let short = wgpu::Limits {
            max_mesh_output_vertices: 64,
            ..big.clone()
        };
        assert!(!RenderCaps::mesh_shader_limits(&short));

        // Both are axes on top of Full: Downlevel has neither, forced or detected.
        let forced = caps(&downlevel, &big, mesh, Some("downlevel"));
        assert!(!forced.gpu_driven && !forced.mesh_shaders);
        let webgl2 = caps(
            &webgl,
            &wgpu::Limits::downlevel_webgl2_defaults(),
            mesh,
            None,
        );
        assert!(!webgl2.gpu_driven && !webgl2.mesh_shaders);
    }

    /// A D3D12 adapter without ray queries is usually a missing compiler rather than a card
    /// that cannot trace, and the message has to say so: FXC stops at Shader Model 5.1 and
    /// ray queries are 6.5, so wgpu reports the feature missing on hardware that has it.
    #[test]
    fn a_dx12_adapter_without_ray_queries_is_told_about_dxc() {
        let why = |features, backend, forced| {
            RenderCaps::why_no_ray_query_from_parts(features, backend, forced)
        };
        let ray = RenderCaps::RAY_QUERY_FEATURES;
        let none = wgpu::Features::empty();

        assert_eq!(why(ray, wgpu::Backend::Dx12, false), None, "nothing to say");
        assert_eq!(why(ray, wgpu::Backend::Vulkan, false), None);

        let dx12 = why(none, wgpu::Backend::Dx12, false).expect("D3D12 has an explanation");
        assert!(dx12.contains("dxcompiler.dll"), "it names the file: {dx12}");
        assert!(dx12.contains("dxil.dll"), "and the other one: {dx12}");

        // Vulkan has no such excuse, and a forced fallback is not the adapter's doing.
        let vulkan = why(none, wgpu::Backend::Vulkan, false).expect("an explanation");
        assert!(!vulkan.contains("dxcompiler.dll"), "{vulkan}");
        let forced = why(ray, wgpu::Backend::Dx12, true).expect("an explanation");
        assert!(forced.contains("ACKEE_RAY_TRACING"), "{forced}");
    }

    /// Mesh shaders on D3D12 hang on DXC exactly as ray queries do, and say so.
    #[test]
    fn a_dx12_adapter_without_mesh_shaders_is_told_about_dxc() {
        let big = RenderCaps::full_test_limits().using_recommended_minimum_mesh_shader_values();
        let plain = RenderCaps::full_test_limits();
        let mesh = RenderCaps::MESH_SHADER_FEATURES;
        let none = wgpu::Features::empty();
        let why = |features, limits, backend, forced| {
            RenderCaps::why_no_mesh_shaders_from_parts(features, limits, backend, forced)
        };
        assert_eq!(why(mesh, &big, wgpu::Backend::Dx12, false), None);
        let dx12 = why(none, &big, wgpu::Backend::Dx12, false).expect("an explanation");
        assert!(
            dx12.contains("dxcompiler.dll") && dx12.contains("dxil.dll"),
            "{dx12}"
        );
        let vulkan = why(none, &big, wgpu::Backend::Vulkan, false).expect("an explanation");
        assert!(!vulkan.contains("dxcompiler.dll"), "{vulkan}");
        assert!(
            why(mesh, &plain, wgpu::Backend::Vulkan, false).is_some_and(|w| w.contains("limits"))
        );
        assert!(
            why(mesh, &big, wgpu::Backend::Dx12, true)
                .is_some_and(|w| w.contains("ACKEE_MESH_SHADERS"))
        );
    }

    /// An Apple GPU offers mesh shaders, but Metal draws meshlets with the compute cull until
    /// wgpu's Metal mesh shaders draw the right frame (Phase 100A2).
    #[test]
    fn metal_draws_meshlets_with_the_compute_cull() {
        let big = RenderCaps::full_test_limits().using_recommended_minimum_mesh_shader_values();
        let mesh = RenderCaps::MESH_SHADER_FEATURES;
        let full = wgpu::DownlevelCapabilities::default();
        let metal = RenderCaps::from_parts(&full, &big, mesh, wgpu::Backend::Metal, None);
        assert!(metal.gpu_driven && !metal.mesh_shaders, "{metal:?}");
        let vulkan = RenderCaps::from_parts(&full, &big, mesh, wgpu::Backend::Vulkan, None);
        assert!(vulkan.mesh_shaders);
        let why =
            RenderCaps::why_no_mesh_shaders_from_parts(mesh, &big, wgpu::Backend::Metal, false);
        assert!(why.is_some_and(|w| w.contains("Metal")), "{why:?}");
    }

    /// DLSS is an axis on top of Full like the others: the override and the tier come first,
    /// then what the adapter and the shim said, and the device's extensions are only asked
    /// about when everything before them is fine.
    #[test]
    fn opacity_micromaps_are_asked_for_and_need_the_ray_scene() {
        fn why(
            forced_off: bool,
            asked_for: bool,
            traced: bool,
            backend: wgpu::Backend,
            device: Result<(), String>,
        ) -> Option<String> {
            RenderCaps::why_no_opacity_micromaps_from_parts(
                forced_off,
                asked_for,
                traced,
                backend,
                || device,
            )
        }
        let vulkan = wgpu::Backend::Vulkan;
        assert!(why(true, true, true, vulkan, Ok(())).is_some_and(|r| r.contains("ACKEE_")));
        assert!(why(false, false, true, vulkan, Ok(())).is_some_and(|r| r.contains("asked")));
        assert!(why(false, true, false, vulkan, Ok(())).is_some_and(|r| r.contains("queries")));
        assert!(
            why(false, true, true, wgpu::Backend::Gl, Ok(())).is_some_and(|r| r.contains("Gl"))
        );
        assert_eq!(why(false, true, true, wgpu::Backend::Dx12, Ok(())), None);
        assert_eq!(
            why(false, true, true, vulkan, Err("no extension".into())),
            Some("no extension".to_owned())
        );
    }

    #[test]
    fn dlss_is_an_axis_on_top_of_full() {
        let fine = || Ok(());
        let missing = || Err("the Vulkan device was created without VK_NVX_binary_import".into());
        fn why(
            tier: Tier,
            forced_off: bool,
            probe: Result<(), String>,
            extensions: impl FnOnce() -> Result<(), String>,
        ) -> Option<String> {
            RenderCaps::why_no_dlss_from_parts(tier, forced_off, true, || probe, extensions)
        }

        // Not asked for: nothing is loaded or read to say so, whatever the machine has.
        let unasked = RenderCaps::why_no_dlss_from_parts(
            Tier::Full,
            false,
            false,
            || panic!("the shim is not loaded where DLSS was not asked for"),
            || panic!("nor is the device read"),
        )
        .expect("not asking says why");
        assert!(unasked.contains("allow_dlss"), "{unasked}");
        // The override still wins over asking.
        let refused =
            RenderCaps::why_no_dlss_from_parts(Tier::Full, true, true, || Ok(()), || Ok(()));
        assert!(refused.unwrap().contains("ACKEE_DLSS"));

        assert_eq!(why(Tier::Full, false, Ok(()), fine), None, "DLSS runs");
        let forced = why(Tier::Full, true, Ok(()), fine).expect("the override says why");
        assert!(forced.contains("ACKEE_DLSS"), "{forced}");
        let downlevel = why(Tier::Downlevel, false, Ok(()), fine).expect("the tier says why");
        assert!(downlevel.contains("Full"), "{downlevel}");

        let vendor = why(
            Tier::Full,
            false,
            Err("DLSS needs an NVIDIA GPU; x is vendor 0x1002".into()),
            || panic!("the device is not asked about when the adapter already said no"),
        );
        assert!(vendor.expect("the probe says why").contains("NVIDIA"));
        let extensions = why(Tier::Full, false, Ok(()), missing).expect("the device says why");
        assert!(extensions.contains("VK_NVX_binary_import"), "{extensions}");

        // The override wins over everything, and the tier over the adapter.
        assert!(
            why(Tier::Downlevel, true, Err("no shim".into()), missing)
                .unwrap()
                .contains("ACKEE_DLSS")
        );
        assert!(
            why(Tier::Downlevel, false, Err("no shim".into()), missing)
                .unwrap()
                .contains("Full")
        );

        // The parts alone know nothing of the vendor or the shim.
        let parts = RenderCaps::from_parts(
            &wgpu::DownlevelCapabilities::default(),
            &RenderCaps::full_test_limits(),
            wgpu::Features::empty(),
            wgpu::Backend::Vulkan,
            None,
        );
        assert!(!parts.dlss);
    }

    /// Ray Reconstruction is an axis on top of DLSS and ray queries: the override first, then
    /// the two axes it needs, and the shim is only asked when both are there.
    #[test]
    fn ray_reconstruction_is_an_axis_on_top_of_dlss_and_ray_queries() {
        fn why(
            forced_off: bool,
            dlss: bool,
            rays: bool,
            probe: Result<(), &str>,
        ) -> Option<String> {
            RenderCaps::why_no_ray_reconstruction_from_parts(forced_off, dlss, rays, || {
                probe.map_err(str::to_owned)
            })
        }
        assert_eq!(why(false, true, true, Ok(())), None, "it runs");
        let forced = why(true, true, true, Ok(())).expect("the override says why");
        assert!(forced.contains("ACKEE_RAY_RECONSTRUCTION"), "{forced}");
        let no_dlss = why(false, false, true, Ok(())).expect("DLSS says why");
        assert!(no_dlss.contains("DLSS"), "{no_dlss}");
        let no_rays = why(false, true, false, Ok(())).expect("the device says why");
        assert!(no_rays.contains("ray queries"), "{no_rays}");
        let old_shim = why(
            false,
            true,
            true,
            Err("the ackee_ngx shim speaks interface 1"),
        )
        .expect("the shim says why");
        assert!(old_shim.contains("interface 1"), "{old_shim}");
        // The shim is not loaded to ask where DLSS or ray queries already said no.
        for (dlss, rays) in [(false, true), (true, false)] {
            let answer =
                RenderCaps::why_no_ray_reconstruction_from_parts(false, dlss, rays, || {
                    panic!("the shim is not asked")
                });
            assert!(answer.is_some());
        }
        // The override wins over everything.
        assert!(
            why(true, false, false, Err("no shim"))
                .unwrap()
                .contains("ACKEE_RAY_RECONSTRUCTION")
        );
        let parts = RenderCaps::from_parts(
            &wgpu::DownlevelCapabilities::default(),
            &RenderCaps::full_test_limits(),
            wgpu::Features::empty(),
            wgpu::Backend::Vulkan,
            None,
        );
        assert!(!parts.ray_reconstruction);
    }
}
