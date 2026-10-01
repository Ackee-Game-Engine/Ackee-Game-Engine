//! The hardware's own answers, below wgpu (Phase 28d, [ADR 0066]).
//!
//! [`RenderCaps`](crate::RenderCaps) is what the renderer draws with: tiers and axes decided
//! from what wgpu offers. [`NativeCaps`] is what the driver says through the API underneath,
//! asked once when a renderer's device is made, through wgpu-hal: on D3D12 the raw
//! `ID3D12Device`'s `CheckFeatureSupport` (feature level, shader model, raytracing, variable-rate
//! shading, mesh shader and sampler feedback tiers, enhanced barriers); on Vulkan the physical
//! device's extensions and their features (the equivalents of each, where one exists).
//!
//! **Descriptive only.** Nothing switches on these numbers: every feature still checks its own
//! axis in `RenderCaps`, which is the adapter's answer through wgpu, and wgpu 30 has no feature
//! at all for variable-rate shading, sampler feedback, opacity micromaps or shader execution
//! reordering. They are here for the log, the MCP server's `render.stats`, and the later
//! Phase 28 items, which read them rather than each asking again. [`NativeCaps::dx12_ultimate`]
//! in particular is a description of the hardware, never a switch.
//!
//! Queried on Windows, for D3D12 and Vulkan. Elsewhere, and on GL, Metal and the browser,
//! [`NativeCaps::queried`] is false and every field is its default.
//!
//! [ADR 0066]: ../../../docs/adr/0066-direct3d-12-as-a-first-class-backend.md

/// A two-part version or tier: `12.2` for a feature level, `6.8` for a shader model, `1.1` for a
/// raytracing tier, `0.9` for a sampler feedback tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Version {
    pub major: u8,
    pub minor: u8,
}

impl Version {
    pub const fn new(major: u8, minor: u8) -> Self {
        Self { major, minor }
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// What the driver reports underneath wgpu (see the module documentation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NativeCaps {
    /// Whether anything was asked: D3D12 or Vulkan on Windows. Everything below is its default
    /// where this is false.
    pub queried: bool,
    /// D3D12: the highest feature level, `12.2` being DirectX 12 Ultimate's.
    pub feature_level: Option<Version>,
    /// D3D12: the highest shader model the runtime and driver take (wgpu also caps it at what
    /// its compiler writes, which is DXC's version or FXC's 5.1).
    pub shader_model: Option<Version>,
    /// D3D12: the raytracing tier, `1.0` DXR 1.0, `1.1` DXR 1.1 (inline ray queries), `1.2`
    /// DXR 1.2 (opacity micromaps and shader execution reordering).
    pub raytracing_tier: Option<Version>,
    /// Inline ray queries: raytracing tier 1.1 on D3D12, `VK_KHR_ray_query` on Vulkan.
    pub ray_query: bool,
    /// Ray tracing pipelines: raytracing tier 1.0, `VK_KHR_ray_tracing_pipeline`.
    pub ray_tracing_pipelines: bool,
    /// Opacity micromaps: raytracing tier 1.2, `VK_EXT_opacity_micromap`.
    pub opacity_micromaps: bool,
    /// Shader execution reordering: raytracing tier 1.2,
    /// `VK_EXT_ray_tracing_invocation_reorder` or NVIDIA's own.
    pub invocation_reorder: bool,
    /// The variable-rate shading tier: D3D12's own; on Vulkan 2 where
    /// `VK_KHR_fragment_shading_rate` has per-draw, per-primitive and attachment rates, 1 where
    /// it has per-draw rates alone, 0 without it.
    pub vrs_tier: u8,
    /// A rate per draw (D3D12 tier 1, Vulkan's pipeline rate).
    pub vrs_per_draw: bool,
    /// A rate per primitive, written by the vertex or mesh shader (tier 2, Vulkan's primitive
    /// rate).
    pub vrs_per_primitive: bool,
    /// A screen-space shading-rate image (tier 2, Vulkan's attachment rate).
    pub vrs_image: bool,
    /// The shading-rate image's tile, in pixels: D3D12's tile size, Vulkan's largest
    /// attachment texel width. 0 without an image.
    pub vrs_tile_size: u32,
    /// The 2×4, 4×2 and 4×4 rates (D3D12's additional rates; on Vulkan, a largest fragment
    /// size of 4×4).
    pub vrs_additional_rates: bool,
    /// Mesh shaders: D3D12's mesh shader tier (1), or 1 with `VK_EXT_mesh_shader`.
    pub mesh_shader_tier: u8,
    /// D3D12: the sampler feedback tier, `0.9` or `1.0`. Vulkan has no equivalent.
    pub sampler_feedback_tier: Option<Version>,
    /// D3D12's enhanced barriers; on Vulkan `synchronization2`, the model they follow.
    pub enhanced_barriers: bool,
    /// Whether the hardware has the DirectX 12 Ultimate feature set: feature level 12_2 on
    /// D3D12; on Vulkan every equivalent (ray queries, mesh shaders, per-draw, per-primitive and
    /// image shading rates), sampler feedback having none. Descriptive only.
    pub dx12_ultimate: bool,
    /// The GPU's own memory, in bytes: DXGI's dedicated video memory on D3D12, the largest
    /// device-local heap on Vulkan. What a game's presets choose a texture size by (the
    /// `vram_gb` graphics setting, ADR 0071); 0 where it was not asked.
    pub video_memory: u64,
}

impl NativeCaps {
    /// One line for the log and the run's reports: what was found, in the terms of the API
    /// that reported it.
    pub fn summary(&self, backend: wgpu::Backend) -> String {
        if !self.queried {
            return "not queried on this backend".to_owned();
        }
        let mut parts = Vec::new();
        match backend {
            wgpu::Backend::Dx12 => {
                if let Some(level) = self.feature_level {
                    parts.push(format!("feature level {}_{}", level.major, level.minor));
                }
                if let Some(model) = self.shader_model {
                    parts.push(format!("Shader Model {model}"));
                }
                parts.push(match self.raytracing_tier {
                    Some(tier) => format!("raytracing tier {tier}"),
                    None => "no raytracing".to_owned(),
                });
            }
            _ => {
                let mut rays = Vec::new();
                for (on, name) in [
                    (self.ray_query, "ray query"),
                    (self.ray_tracing_pipelines, "pipelines"),
                    (self.opacity_micromaps, "opacity micromaps"),
                    (self.invocation_reorder, "invocation reorder"),
                ] {
                    if on {
                        rays.push(name);
                    }
                }
                parts.push(if rays.is_empty() {
                    "no ray tracing".to_owned()
                } else {
                    format!("ray tracing ({})", rays.join(", "))
                });
            }
        }
        parts.push(if self.vrs_tier == 0 {
            "no variable-rate shading".to_owned()
        } else {
            let mut vrs = format!("VRS tier {}", self.vrs_tier);
            if self.vrs_image {
                vrs.push_str(&format!(" ({} px tiles", self.vrs_tile_size));
                if self.vrs_per_primitive {
                    vrs.push_str(", per primitive");
                }
                vrs.push(')');
            }
            vrs
        });
        parts.push(match self.mesh_shader_tier {
            0 => "no mesh shaders".to_owned(),
            tier => format!("mesh shader tier {tier}"),
        });
        if let Some(tier) = self.sampler_feedback_tier {
            parts.push(format!("sampler feedback tier {tier}"));
        }
        if self.enhanced_barriers {
            parts.push(match backend {
                wgpu::Backend::Dx12 => "enhanced barriers".to_owned(),
                _ => "synchronization2".to_owned(),
            });
        }
        if self.dx12_ultimate {
            parts.push("the DirectX 12 Ultimate feature set".to_owned());
        }
        parts.join(", ")
    }

    /// What a D3D12 device's raw answers make, over their parts: the raw raytracing tier
    /// (`D3D12_RAYTRACING_TIER`, 10 for 1.0), VRS tier, mesh shader tier and sampler feedback
    /// tier (90 for 0.9) as the API numbers them.
    #[allow(clippy::too_many_arguments)]
    pub fn from_d3d12_parts(
        feature_level: Option<Version>,
        shader_model: Option<Version>,
        raytracing_tier: i32,
        vrs: (i32, u32, bool, bool),
        mesh_shader_tier: i32,
        sampler_feedback_tier: i32,
        enhanced_barriers: bool,
    ) -> Self {
        let (vrs_tier, vrs_tile_size, vrs_additional_rates, _) = vrs;
        let raytracing = (raytracing_tier > 0).then(|| tier_version(raytracing_tier));
        let at_least =
            |major, minor| raytracing.is_some_and(|tier| tier >= Version::new(major, minor));
        Self {
            queried: true,
            feature_level,
            shader_model,
            raytracing_tier: raytracing,
            ray_query: at_least(1, 1),
            ray_tracing_pipelines: at_least(1, 0),
            opacity_micromaps: at_least(1, 2),
            invocation_reorder: at_least(1, 2),
            vrs_tier: vrs_tier.clamp(0, 255) as u8,
            vrs_per_draw: vrs_tier >= 1,
            vrs_per_primitive: vrs_tier >= 2,
            vrs_image: vrs_tier >= 2,
            vrs_tile_size: if vrs_tier >= 2 { vrs_tile_size } else { 0 },
            vrs_additional_rates,
            mesh_shader_tier: u8::from(mesh_shader_tier > 0),
            sampler_feedback_tier: (sampler_feedback_tier > 0)
                .then(|| tier_version(sampler_feedback_tier)),
            enhanced_barriers,
            dx12_ultimate: feature_level.is_some_and(|level| level >= Version::new(12, 2)),
            // Asked of the adapter beside this, by `query`.
            video_memory: 0,
        }
    }

    /// What a Vulkan physical device's extensions and features make, over their parts.
    pub fn from_vulkan_parts(parts: VulkanParts) -> Self {
        let rate = parts.fragment_shading_rate;
        let vrs_tier = match (rate.pipeline, rate.primitive && rate.attachment) {
            (true, true) => 2,
            (true, false) => 1,
            _ => 0,
        };
        let vrs_image = rate.attachment;
        Self {
            queried: true,
            feature_level: None,
            shader_model: None,
            raytracing_tier: None,
            ray_query: parts.ray_query,
            ray_tracing_pipelines: parts.ray_tracing_pipeline,
            opacity_micromaps: parts.opacity_micromap,
            invocation_reorder: parts.invocation_reorder,
            vrs_tier,
            vrs_per_draw: rate.pipeline,
            vrs_per_primitive: rate.primitive,
            vrs_image,
            vrs_tile_size: if vrs_image { rate.max_texel } else { 0 },
            vrs_additional_rates: rate.four_by_four,
            mesh_shader_tier: u8::from(parts.mesh_shader),
            sampler_feedback_tier: None,
            enhanced_barriers: parts.synchronization2,
            dx12_ultimate: parts.ray_query
                && parts.mesh_shader
                && rate.pipeline
                && rate.primitive
                && rate.attachment,
            // Asked of the adapter beside this, by `query`.
            video_memory: 0,
        }
    }
}

/// A D3D12 tier as the API numbers it (`10` for 1.0, `11` for 1.1, `90` for 0.9, `100` for
/// 1.0) as a version.
fn tier_version(raw: i32) -> Version {
    let raw = raw.clamp(0, 2550);
    if raw >= 90 {
        Version::new((raw / 100) as u8, ((raw % 100) / 10) as u8)
    } else {
        Version::new((raw / 10) as u8, (raw % 10) as u8)
    }
}

/// The Vulkan answers [`NativeCaps::from_vulkan_parts`] is made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VulkanParts {
    pub ray_query: bool,
    pub ray_tracing_pipeline: bool,
    pub opacity_micromap: bool,
    pub invocation_reorder: bool,
    pub mesh_shader: bool,
    pub synchronization2: bool,
    pub fragment_shading_rate: FragmentShadingRate,
}

/// `VK_KHR_fragment_shading_rate`'s features and its attachment texel size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FragmentShadingRate {
    pub pipeline: bool,
    pub primitive: bool,
    pub attachment: bool,
    pub max_texel: u32,
    /// Whether 4×4 fragments are within the largest fragment size.
    pub four_by_four: bool,
}

/// Asks the device underneath `device` (see the module documentation).
pub(crate) fn query(adapter: &wgpu::Adapter, device: &wgpu::Device) -> NativeCaps {
    #[cfg(windows)]
    {
        match adapter.get_info().backend {
            wgpu::Backend::Dx12 => NativeCaps {
                video_memory: windows::d3d12_memory(adapter),
                ..windows::d3d12(device)
            },
            wgpu::Backend::Vulkan => NativeCaps {
                video_memory: windows::vulkan_memory(adapter),
                ..windows::vulkan(adapter)
            },
            _ => NativeCaps::default(),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (adapter, device);
        NativeCaps::default()
    }
}

#[cfg(windows)]
mod windows {
    use std::ffi::CStr;

    use ash::vk;
    use windows::Win32::Graphics::Direct3D::{
        D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_12_0,
        D3D_FEATURE_LEVEL_12_1, D3D_FEATURE_LEVEL_12_2,
    };
    use windows::Win32::Graphics::Direct3D12 as d3d12;

    use super::{FragmentShadingRate, NativeCaps, Version, VulkanParts};

    type Dx12 = wgpu::hal::api::Dx12;
    type Vulkan = wgpu::hal::api::Vulkan;

    /// `CheckFeatureSupport` into `data`, `false` where the runtime does not know the query.
    ///
    /// # Safety
    ///
    /// `T` must be the structure `feature` names.
    unsafe fn check<T>(
        device: &d3d12::ID3D12Device,
        feature: d3d12::D3D12_FEATURE,
        data: &mut T,
    ) -> bool {
        // SAFETY: `data` is a live, correctly sized structure for `feature` (the caller's
        // promise), and the device outlives the call.
        unsafe {
            device.CheckFeatureSupport(
                feature,
                std::ptr::from_mut(data).cast(),
                size_of::<T>() as u32,
            )
        }
        .is_ok()
    }

    fn feature_level(level: D3D_FEATURE_LEVEL) -> Option<Version> {
        Some(match level {
            D3D_FEATURE_LEVEL_12_2 => Version::new(12, 2),
            D3D_FEATURE_LEVEL_12_1 => Version::new(12, 1),
            D3D_FEATURE_LEVEL_12_0 => Version::new(12, 0),
            D3D_FEATURE_LEVEL_11_1 => Version::new(11, 1),
            D3D_FEATURE_LEVEL_11_0 => Version::new(11, 0),
            _ => return None,
        })
    }

    pub(super) fn d3d12(device: &wgpu::Device) -> NativeCaps {
        // SAFETY: the device is only read, within this function, while wgpu's device lives.
        let Some(hal) = (unsafe { device.as_hal::<Dx12>() }) else {
            return NativeCaps::default();
        };
        let device = hal.raw_device();

        let requested = [
            D3D_FEATURE_LEVEL_12_2,
            D3D_FEATURE_LEVEL_12_1,
            D3D_FEATURE_LEVEL_12_0,
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
        ];
        let mut levels = d3d12::D3D12_FEATURE_DATA_FEATURE_LEVELS {
            NumFeatureLevels: requested.len() as u32,
            pFeatureLevelsRequested: requested.as_ptr(),
            MaxSupportedFeatureLevel: D3D_FEATURE_LEVEL::default(),
        };
        // SAFETY: the structure FEATURE_LEVELS names, pointing at a live array.
        let level = unsafe { check(device, d3d12::D3D12_FEATURE_FEATURE_LEVELS, &mut levels) }
            .then(|| feature_level(levels.MaxSupportedFeatureLevel))
            .flatten();

        // Asked from the top down: a runtime older than the model asked for refuses the query
        // rather than lowering the answer.
        let mut shader_model = None;
        for model in [
            d3d12::D3D_SHADER_MODEL_6_9,
            d3d12::D3D_SHADER_MODEL_6_8,
            d3d12::D3D_SHADER_MODEL_6_7,
            d3d12::D3D_SHADER_MODEL_6_6,
            d3d12::D3D_SHADER_MODEL_6_5,
            d3d12::D3D_SHADER_MODEL_6_4,
            d3d12::D3D_SHADER_MODEL_6_3,
            d3d12::D3D_SHADER_MODEL_6_2,
            d3d12::D3D_SHADER_MODEL_6_1,
            d3d12::D3D_SHADER_MODEL_6_0,
        ] {
            let mut data = d3d12::D3D12_FEATURE_DATA_SHADER_MODEL {
                HighestShaderModel: model,
            };
            // SAFETY: the structure SHADER_MODEL names.
            if unsafe { check(device, d3d12::D3D12_FEATURE_SHADER_MODEL, &mut data) } {
                let raw = data.HighestShaderModel.0;
                shader_model = Some(Version::new((raw >> 4) as u8, (raw & 0xf) as u8));
                break;
            }
        }

        let mut options5 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
        // SAFETY: the structure OPTIONS5 names.
        let raytracing =
            if unsafe { check(device, d3d12::D3D12_FEATURE_D3D12_OPTIONS5, &mut options5) } {
                options5.RaytracingTier.0
            } else {
                0
            };
        let mut options6 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS6::default();
        // SAFETY: the structure OPTIONS6 names.
        let vrs = if unsafe { check(device, d3d12::D3D12_FEATURE_D3D12_OPTIONS6, &mut options6) } {
            (
                options6.VariableShadingRateTier.0,
                options6.ShadingRateImageTileSize,
                options6.AdditionalShadingRatesSupported.as_bool(),
                options6
                    .PerPrimitiveShadingRateSupportedWithViewportIndexing
                    .as_bool(),
            )
        } else {
            (0, 0, false, false)
        };
        let mut options7 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
        // SAFETY: the structure OPTIONS7 names.
        let (mesh, feedback) =
            if unsafe { check(device, d3d12::D3D12_FEATURE_D3D12_OPTIONS7, &mut options7) } {
                (options7.MeshShaderTier.0, options7.SamplerFeedbackTier.0)
            } else {
                (0, 0)
            };
        let mut options12 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
        // SAFETY: the structure OPTIONS12 names.
        let barriers =
            unsafe { check(device, d3d12::D3D12_FEATURE_D3D12_OPTIONS12, &mut options12) }
                && options12.EnhancedBarriersSupported.as_bool();
        NativeCaps::from_d3d12_parts(
            level,
            shader_model,
            raytracing,
            vrs,
            mesh,
            feedback,
            barriers,
        )
    }

    /// The dedicated video memory DXGI reports for the adapter, 0 where it cannot say.
    pub(super) fn d3d12_memory(adapter: &wgpu::Adapter) -> u64 {
        // SAFETY: the adapter is only read for its DXGI adapter, within this function, while
        // wgpu's adapter lives.
        let Some(hal) = (unsafe { adapter.as_hal::<Dx12>() }) else {
            return 0;
        };
        // SAFETY: a plain query of a live DXGI adapter.
        match unsafe { hal.raw_adapter().GetDesc1() } {
            Ok(desc) => desc.DedicatedVideoMemory as u64,
            Err(_) => 0,
        }
    }

    /// The largest device-local heap of the physical device, 0 where it cannot say. A
    /// discrete GPU's is its own memory; an integrated one's is the share of system memory the
    /// driver gives it.
    pub(super) fn vulkan_memory(adapter: &wgpu::Adapter) -> u64 {
        // SAFETY: as in `vulkan` below.
        let Some(hal) = (unsafe { adapter.as_hal::<Vulkan>() }) else {
            return 0;
        };
        let instance = hal.shared_instance().raw_instance();
        // SAFETY: the physical device belongs to the instance.
        let memory =
            unsafe { instance.get_physical_device_memory_properties(hal.raw_physical_device()) };
        let count = (memory.memory_heap_count as usize).min(memory.memory_heaps.len());
        memory.memory_heaps[..count]
            .iter()
            .filter(|heap| heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
            .map(|heap| heap.size)
            .max()
            .unwrap_or(0)
    }

    pub(super) fn vulkan(adapter: &wgpu::Adapter) -> NativeCaps {
        // SAFETY: the adapter is only read for its instance and physical device, within this
        // function, while wgpu's adapter lives.
        let Some(hal) = (unsafe { adapter.as_hal::<Vulkan>() }) else {
            return NativeCaps::default();
        };
        let instance = hal.shared_instance().raw_instance();
        let physical = hal.raw_physical_device();
        // SAFETY: the physical device belongs to the instance.
        let extensions =
            unsafe { instance.enumerate_device_extension_properties(physical) }.unwrap_or_default();
        let has = |name: &CStr| {
            extensions
                .iter()
                .any(|e| e.extension_name_as_c_str() == Ok(name))
        };
        // SAFETY: as above.
        let api = unsafe { instance.get_physical_device_properties(physical) }.api_version;
        let synchronization2 = if vk::api_version_minor(api) >= 3 || has(c"VK_KHR_synchronization2")
        {
            let mut sync2 = vk::PhysicalDeviceSynchronization2Features::default();
            let mut features2 = vk::PhysicalDeviceFeatures2::default().push_next(&mut sync2);
            // SAFETY: the chain is live for the call, and the device has what defines its link
            // (Vulkan 1.3 or the extension).
            unsafe { instance.get_physical_device_features2(physical, &mut features2) };
            sync2.synchronization2 != 0
        } else {
            false
        };
        let mut rate = FragmentShadingRate::default();
        if has(c"VK_KHR_fragment_shading_rate") {
            let mut features = vk::PhysicalDeviceFragmentShadingRateFeaturesKHR::default();
            let mut features2 = vk::PhysicalDeviceFeatures2::default().push_next(&mut features);
            // SAFETY: the chain is live for the call, and the physical device supports the
            // extension that defines its one link.
            unsafe { instance.get_physical_device_features2(physical, &mut features2) };
            let mut properties = vk::PhysicalDeviceFragmentShadingRatePropertiesKHR::default();
            let mut properties2 =
                vk::PhysicalDeviceProperties2::default().push_next(&mut properties);
            // SAFETY: as above.
            unsafe { instance.get_physical_device_properties2(physical, &mut properties2) };
            rate = FragmentShadingRate {
                pipeline: features.pipeline_fragment_shading_rate != 0,
                primitive: features.primitive_fragment_shading_rate != 0,
                attachment: features.attachment_fragment_shading_rate != 0,
                max_texel: properties
                    .max_fragment_shading_rate_attachment_texel_size
                    .width,
                four_by_four: properties.max_fragment_size.width >= 4
                    && properties.max_fragment_size.height >= 4,
            };
        }
        NativeCaps::from_vulkan_parts(VulkanParts {
            ray_query: has(c"VK_KHR_ray_query"),
            ray_tracing_pipeline: has(c"VK_KHR_ray_tracing_pipeline"),
            opacity_micromap: has(c"VK_EXT_opacity_micromap"),
            invocation_reorder: has(c"VK_EXT_ray_tracing_invocation_reorder")
                || has(c"VK_NV_ray_tracing_invocation_reorder"),
            mesh_shader: has(c"VK_EXT_mesh_shader"),
            synchronization2,
            fragment_shading_rate: rate,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The RTX 4070's answers on driver 617.14 (the Phase 28 audit's probe), as the renderer
    /// reads them.
    #[test]
    fn a_d3d12_device_at_feature_level_12_2_is_directx_12_ultimate() {
        let caps = NativeCaps::from_d3d12_parts(
            Some(Version::new(12, 2)),
            Some(Version::new(6, 8)),
            12,
            (2, 16, true, true),
            10,
            90,
            true,
        );
        assert!(caps.queried && caps.dx12_ultimate);
        assert_eq!(caps.raytracing_tier, Some(Version::new(1, 2)));
        assert!(caps.ray_query && caps.ray_tracing_pipelines);
        assert!(caps.opacity_micromaps && caps.invocation_reorder, "DXR 1.2");
        assert_eq!((caps.vrs_tier, caps.vrs_tile_size), (2, 16));
        assert!(caps.vrs_per_draw && caps.vrs_per_primitive && caps.vrs_image);
        assert_eq!(caps.mesh_shader_tier, 1);
        assert_eq!(caps.sampler_feedback_tier, Some(Version::new(0, 9)));
        let line = caps.summary(wgpu::Backend::Dx12);
        for part in [
            "feature level 12_2",
            "Shader Model 6.8",
            "raytracing tier 1.2",
            "VRS tier 2 (16 px tiles, per primitive)",
            "mesh shader tier 1",
            "sampler feedback tier 0.9",
            "enhanced barriers",
        ] {
            assert!(line.contains(part), "{part} in {line}");
        }
    }

    #[test]
    fn older_d3d12_tiers_read_as_what_they_are() {
        let caps = NativeCaps::from_d3d12_parts(
            Some(Version::new(12, 1)),
            Some(Version::new(6, 4)),
            10,
            (1, 0, false, false),
            0,
            0,
            false,
        );
        assert!(!caps.dx12_ultimate);
        assert!(
            caps.ray_tracing_pipelines && !caps.ray_query,
            "DXR 1.0 has no inline queries"
        );
        assert!(caps.vrs_per_draw && !caps.vrs_image && caps.vrs_tile_size == 0);
        assert_eq!(caps.mesh_shader_tier, 0);
        assert_eq!(caps.sampler_feedback_tier, None);
        assert_eq!(tier_version(100), Version::new(1, 0));
        assert_eq!(tier_version(11), Version::new(1, 1));
    }

    #[test]
    fn vulkan_is_directx_12_ultimate_only_with_every_equivalent() {
        let every = VulkanParts {
            ray_query: true,
            ray_tracing_pipeline: true,
            opacity_micromap: true,
            invocation_reorder: true,
            mesh_shader: true,
            synchronization2: true,
            fragment_shading_rate: FragmentShadingRate {
                pipeline: true,
                primitive: true,
                attachment: true,
                max_texel: 16,
                four_by_four: true,
            },
        };
        let caps = NativeCaps::from_vulkan_parts(every);
        assert!(caps.dx12_ultimate && caps.vrs_tier == 2 && caps.vrs_tile_size == 16);
        assert_eq!(
            caps.sampler_feedback_tier, None,
            "Vulkan has no sampler feedback"
        );
        let no_image = NativeCaps::from_vulkan_parts(VulkanParts {
            fragment_shading_rate: FragmentShadingRate {
                attachment: false,
                ..every.fragment_shading_rate
            },
            ..every
        });
        assert!(!no_image.dx12_ultimate && no_image.vrs_tier == 1);
        assert!(
            !NativeCaps::from_vulkan_parts(VulkanParts {
                mesh_shader: false,
                ..every
            })
            .dx12_ultimate
        );
        let line = caps.summary(wgpu::Backend::Vulkan);
        assert!(line.contains("ray tracing (ray query, pipelines"), "{line}");
        assert!(line.contains("synchronization2"), "{line}");
        assert_eq!(
            NativeCaps::default().summary(wgpu::Backend::Gl),
            "not queried on this backend"
        );
    }
}
