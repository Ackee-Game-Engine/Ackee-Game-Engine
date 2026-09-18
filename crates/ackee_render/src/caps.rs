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
}

impl RenderCaps {
    /// Storage buffers per shader stage the Full tier relies on (WebGPU guarantees 8).
    const FULL_STORAGE_BUFFERS: u32 = 8;

    /// What an adapter must have for [`RenderCaps::ray_query`]. The geometry arena keeps
    /// positions as `Float32x3`, which every ray-tracing adapter accepts as BLAS input, so
    /// `EXTENDED_ACCELERATION_STRUCTURE_VERTEX_FORMATS` is asked for where it exists but is
    /// not required here.
    pub const RAY_QUERY_FEATURES: wgpu::Features = wgpu::Features::EXPERIMENTAL_RAY_QUERY;

    /// What an adapter must have for [`RenderCaps::mesh_shaders`]. Task and mesh shaders are
    /// one feature in wgpu; multiview and point output are separate ones the engine does not
    /// use.
    pub const MESH_SHADER_FEATURES: wgpu::Features = wgpu::Features::EXPERIMENTAL_MESH_SHADER;

    /// What an adapter must have for [`RenderCaps::bindless_materials`]: an array of textures
    /// in a binding, indexed by a value that differs between the lanes of a wave, with holes
    /// where a material has no map of that kind.
    pub const BINDLESS_FEATURES: wgpu::Features = wgpu::Features::TEXTURE_BINDING_ARRAY
        .union(wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING)
        .union(wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY);

    /// Whether `ACKEE_RAY_TRACING` asks for the fallbacks. Anything but `off`, `0` or `false`
    /// leaves ray tracing to the adapter.
    pub fn ray_tracing_forced_off() -> bool {
        forced_off("ACKEE_RAY_TRACING")
    }

    /// Whether `ACKEE_MESH_SHADERS` asks for the compute culling path on a GPU that has mesh
    /// shaders. The two paths draw the same frame, which is how the tests compare them on one
    /// machine.
    pub fn mesh_shaders_forced_off() -> bool {
        forced_off("ACKEE_MESH_SHADERS")
    }

    /// Whether `ACKEE_GPU_DRIVEN` asks for the vertex path on a GPU that can drive itself.
    /// The meshlet path draws the same frame as the vertex one, and this is how a frame that
    /// looks wrong is narrowed down to which of the two drew it.
    pub fn gpu_driven_forced_off() -> bool {
        forced_off("ACKEE_GPU_DRIVEN")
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

    /// The capabilities of an adapter, honouring `ACKEE_RENDER_TIER` and `ACKEE_RAY_TRACING`.
    pub fn detect(adapter: &wgpu::Adapter) -> Self {
        let requested = std::env::var("ACKEE_RENDER_TIER").ok();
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
        let capable = compute_shaders && storage_buffers && backend != wgpu::Backend::Gl;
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
            float_render_targets: true,
            // wgpu 30 implements ray queries on Vulkan only: its D3D12 backend reports the
            // feature as missing even on an adapter whose hardware has raytracing tier 1.1.
            // The check is the adapter's answer, not a backend list, so a later wgpu that
            // adds D3D12 or Metal turns this on with no change here.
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
                && Self::mesh_shader_limits(limits),
        }
    }
}

/// Whether an environment variable asks for a capability's fallback. Anything but `off`, `0`
/// or `false` leaves the answer to the adapter.
fn forced_off(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|value| matches!(value.to_ascii_lowercase().as_str(), "off" | "0" | "false"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_follow_capabilities_and_the_override() {
        let full = wgpu::DownlevelCapabilities::default();
        let limits = wgpu::Limits::default();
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

    #[test]
    fn ray_queries_are_an_axis_on_top_of_full() {
        let downlevel = wgpu::DownlevelCapabilities::default();
        let limits = wgpu::Limits::default();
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
        let big = wgpu::Limits::default().using_recommended_minimum_mesh_shader_values();
        let plain = wgpu::Limits::default();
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
}
