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
    /// tier, and in wgpu 30 the Vulkan backend, which is the only one that implements the
    /// feature. `ACKEE_RAY_TRACING=off` clears it.
    pub ray_query: bool,
    /// Material textures can be bound as one partially bound array indexed non-uniformly, so a
    /// traced hit can read the material it landed on. Needs the Full tier.
    pub bindless_materials: bool,
}

impl RenderCaps {
    /// Storage buffers per shader stage the Full tier relies on (WebGPU guarantees 8).
    const FULL_STORAGE_BUFFERS: u32 = 8;

    /// What an adapter must have for [`RenderCaps::ray_query`]. The geometry arena keeps
    /// positions as `Float32x3`, which every ray-tracing adapter accepts as BLAS input, so
    /// `EXTENDED_ACCELERATION_STRUCTURE_VERTEX_FORMATS` is asked for where it exists but is
    /// not required here.
    pub const RAY_QUERY_FEATURES: wgpu::Features = wgpu::Features::EXPERIMENTAL_RAY_QUERY;

    /// What an adapter must have for [`RenderCaps::bindless_materials`]: an array of textures
    /// in a binding, indexed by a value that differs between the lanes of a wave, with holes
    /// where a material has no map of that kind.
    pub const BINDLESS_FEATURES: wgpu::Features = wgpu::Features::TEXTURE_BINDING_ARRAY
        .union(wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING)
        .union(wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY);

    /// Whether `ACKEE_RAY_TRACING` asks for the fallbacks. Anything but `off`, `0` or `false`
    /// leaves ray tracing to the adapter.
    pub fn ray_tracing_forced_off() -> bool {
        std::env::var("ACKEE_RAY_TRACING")
            .ok()
            .is_some_and(|value| {
                matches!(value.to_ascii_lowercase().as_str(), "off" | "0" | "false")
            })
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
        }
    }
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
}
