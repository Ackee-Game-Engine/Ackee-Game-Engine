//! What the GPU can do, reduced to two tiers every rendering feature is written against.
//!
//! - [`Tier::Full`]: WebGPU-class. Compute shaders, storage buffers in every stage, indirect
//!   draws. Desktop Vulkan, Metal and D3D12, and WebGPU in browsers.
//! - [`Tier::Downlevel`]: WebGL2-class. No compute, no storage buffers; data goes through
//!   uniform buffers and textures. wgpu's GL backend, WebGL2 and old mobile GPUs.
//!
//! Features state what they do on each tier. `ACKEE_RENDER_TIER=downlevel` forces the
//! Downlevel tier on a capable GPU, for testing. A browser has no environment to read, so the
//! web player calls [`request_tier`] with what `?tier=` said before creating the renderer.

/// The tier asked for, when something other than the environment asks: the web player, from
/// the page's `?tier=` parameter.
static REQUESTED_TIER: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// Asks for a tier by name (`full`, `downlevel`), overriding `ACKEE_RENDER_TIER`.
///
/// Call it before the renderer is created; it has no effect afterwards.
pub fn request_tier(tier: Option<&str>) {
    *REQUESTED_TIER.write().unwrap_or_else(|e| e.into_inner()) = tier.map(str::to_owned);
}

/// What the tier was asked to be: [`request_tier`], then `ACKEE_RENDER_TIER`.
fn requested_tier() -> Option<String> {
    if let Some(tier) = REQUESTED_TIER
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        return Some(tier);
    }
    #[cfg(not(target_arch = "wasm32"))]
    return std::env::var("ACKEE_RENDER_TIER").ok();
    #[cfg(target_arch = "wasm32")]
    return None;
}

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
}

impl RenderCaps {
    /// Storage buffers per shader stage the Full tier relies on (WebGPU guarantees 8).
    const FULL_STORAGE_BUFFERS: u32 = 8;

    /// The capabilities of an adapter, honouring [`request_tier`] and `ACKEE_RENDER_TIER`.
    pub fn detect(adapter: &wgpu::Adapter) -> Self {
        let requested = requested_tier();
        let float_targets = adapter
            .get_texture_format_features(wgpu::TextureFormat::R32Float)
            .allowed_usages
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT);
        Self {
            float_render_targets: float_targets,
            ..Self::from_parts(
                &adapter.get_downlevel_capabilities(),
                &adapter.limits(),
                adapter.features(),
                adapter.get_info().backend,
                requested.as_deref(),
            )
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
}
