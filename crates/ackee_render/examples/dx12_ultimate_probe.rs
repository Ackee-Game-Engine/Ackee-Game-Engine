//! DirectX 12 Ultimate on this machine, for Phase 28 of the roadmap.
//!
//! Creates the engine's renderer on D3D12 and on Vulkan the way a test or a tool does (the
//! same instance options, adapter choice, feature request and limits), then prints:
//!
//! - what the renderer made of each device: its tier and the capability axes (ray queries,
//!   bindless materials, GPU-driven meshlets, mesh shaders);
//! - the wgpu features the DirectX 12 Ultimate work would lean on, as each adapter offers them
//!   and as the renderer's device was given them;
//! - on D3D12, what the raw `ID3D12Device` behind wgpu-hal reports through
//!   `CheckFeatureSupport`: the feature level (12_2 is the DirectX 12 Ultimate baseline), the
//!   highest shader model, the raytracing tier (DXR 1.1 is tier 1.1, DXR 1.2 tier 1.2), the
//!   variable-rate shading tier with its image tile size and per-primitive support, the mesh
//!   shader and sampler feedback tiers, and a few neighbours (enhanced barriers, work graphs);
//! - on Vulkan, which of the equivalent device extensions the driver offers, with the
//!   fragment shading rate's features and attachment texel sizes.
//!
//! Nothing here draws. D3D12 reports Shader Model 6.5 and above, and so ray queries and mesh
//! shaders, only with DXC to compile for it: the probe puts the Windows SDK's redistributable
//! DXC (or `ACKEE_DXC_DIR`) on `PATH` first, as `tests/meshlets_d3d12.rs` does, and says which.
//!
//! ```text
//! cargo run -p ackee_render --example dx12_ultimate_probe
//! ```

#[cfg(not(windows))]
fn main() {
    eprintln!("the DirectX 12 Ultimate probe runs on Windows only");
}

#[cfg(windows)]
fn main() {
    probe::run();
}

#[cfg(windows)]
mod probe {
    use std::ffi::CStr;
    use std::path::PathBuf;

    use ackee_render::{RenderCaps, Renderer, wgpu};
    use ash::vk;
    use windows::Win32::Graphics::Direct3D::{
        D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_12_0,
        D3D_FEATURE_LEVEL_12_1, D3D_FEATURE_LEVEL_12_2,
    };
    use windows::Win32::Graphics::Direct3D12 as d3d12;

    type Dx12 = wgpu::hal::api::Dx12;
    type Vulkan = wgpu::hal::api::Vulkan;

    /// The wgpu features the plan leans on, by name.
    const FEATURES: &[(&str, wgpu::Features)] = &[
        (
            "EXPERIMENTAL_RAY_QUERY",
            wgpu::Features::EXPERIMENTAL_RAY_QUERY,
        ),
        (
            "EXPERIMENTAL_RAY_TRACING_PIPELINES",
            wgpu::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES,
        ),
        (
            "EXPERIMENTAL_RAY_HIT_VERTEX_RETURN",
            wgpu::Features::EXPERIMENTAL_RAY_HIT_VERTEX_RETURN,
        ),
        (
            "ACCELERATION_STRUCTURE_BINDING_ARRAY",
            wgpu::Features::ACCELERATION_STRUCTURE_BINDING_ARRAY,
        ),
        (
            "EXTENDED_ACCELERATION_STRUCTURE_VERTEX_FORMATS",
            wgpu::Features::EXTENDED_ACCELERATION_STRUCTURE_VERTEX_FORMATS,
        ),
        (
            "EXPERIMENTAL_MESH_SHADER",
            wgpu::Features::EXPERIMENTAL_MESH_SHADER,
        ),
        (
            "EXPERIMENTAL_MESH_SHADER_MULTIVIEW",
            wgpu::Features::EXPERIMENTAL_MESH_SHADER_MULTIVIEW,
        ),
        (
            "EXPERIMENTAL_MESH_SHADER_POINTS",
            wgpu::Features::EXPERIMENTAL_MESH_SHADER_POINTS,
        ),
        ("PASSTHROUGH_SHADERS", wgpu::Features::PASSTHROUGH_SHADERS),
        (
            "TEXTURE_BINDING_ARRAY",
            wgpu::Features::TEXTURE_BINDING_ARRAY,
        ),
        (
            "PARTIALLY_BOUND_BINDING_ARRAY",
            wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY,
        ),
        (
            "MULTI_DRAW_INDIRECT_COUNT",
            wgpu::Features::MULTI_DRAW_INDIRECT_COUNT,
        ),
        ("SUBGROUP", wgpu::Features::SUBGROUP),
        ("SHADER_F16", wgpu::Features::SHADER_F16),
        ("SHADER_INT64", wgpu::Features::SHADER_INT64),
        (
            "SHADER_INT64_ATOMIC_ALL_OPS",
            wgpu::Features::SHADER_INT64_ATOMIC_ALL_OPS,
        ),
        ("TEXTURE_INT64_ATOMIC", wgpu::Features::TEXTURE_INT64_ATOMIC),
        ("SHADER_BARYCENTRICS", wgpu::Features::SHADER_BARYCENTRICS),
        ("MULTIVIEW", wgpu::Features::MULTIVIEW),
        ("PIPELINE_CACHE", wgpu::Features::PIPELINE_CACHE),
        (
            "EXPERIMENTAL_COOPERATIVE_MATRIX",
            wgpu::Features::EXPERIMENTAL_COOPERATIVE_MATRIX,
        ),
    ];

    /// The Vulkan device extensions that answer each DirectX 12 Ultimate feature.
    const VULKAN_EXTENSIONS: &[(&CStr, &str)] = &[
        (c"VK_KHR_ray_query", "DXR 1.1 inline ray query"),
        (
            c"VK_KHR_ray_tracing_pipeline",
            "DXR 1.0 ray tracing pipelines",
        ),
        (c"VK_KHR_ray_tracing_position_fetch", "hit vertex positions"),
        (c"VK_EXT_opacity_micromap", "DXR 1.2 opacity micromaps"),
        (
            c"VK_NV_ray_tracing_invocation_reorder",
            "DXR 1.2 shader execution reordering (NVIDIA)",
        ),
        (
            c"VK_EXT_ray_tracing_invocation_reorder",
            "DXR 1.2 shader execution reordering (cross-vendor)",
        ),
        (
            c"VK_NV_cluster_acceleration_structure",
            "clustered geometry (RTX Mega Geometry)",
        ),
        (
            c"VK_NV_partitioned_acceleration_structure",
            "partitioned TLAS (RTX Mega Geometry)",
        ),
        (
            c"VK_EXT_mesh_shader",
            "mesh and amplification (task) shaders",
        ),
        (
            c"VK_KHR_fragment_shading_rate",
            "variable-rate shading, per draw, per primitive and by image",
        ),
        (
            c"VK_NV_shading_rate_image",
            "NVIDIA's older shading-rate image",
        ),
        (
            c"VK_EXT_fragment_density_map",
            "fragment density maps (the mobile cousin of VRS)",
        ),
        (
            c"VK_NV_device_generated_commands",
            "device-generated commands (NVIDIA)",
        ),
        (
            c"VK_EXT_device_generated_commands",
            "device-generated commands (cross-vendor)",
        ),
        (
            c"VK_KHR_shader_float16_int8",
            "16-bit and 8-bit shader arithmetic",
        ),
    ];

    /// `DXC` on `PATH`: `ACKEE_DXC_DIR`, or the Windows SDK's x64 redistributables.
    fn put_dxc_on_path() -> Option<PathBuf> {
        let candidates = std::env::var_os("ACKEE_DXC_DIR")
            .map(PathBuf::from)
            .into_iter()
            .chain(std::iter::once(PathBuf::from(
                r"C:\Program Files (x86)\Windows Kits\10\Redist\D3D\x64",
            )));
        let dir = candidates
            .into_iter()
            .find(|dir| dir.join("dxcompiler.dll").is_file() && dir.join("dxil.dll").is_file())?;
        let path = std::env::var_os("PATH").unwrap_or_default();
        let path =
            std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(&path)))
                .expect("the DXC directory goes on PATH");
        // SAFETY: the first thing `main` does, before any other thread exists.
        unsafe { std::env::set_var("PATH", path) };
        Some(dir)
    }

    pub fn run() {
        match put_dxc_on_path() {
            Some(dir) => println!("DXC: {} (put on PATH)", dir.display()),
            None => println!(
                "DXC: not found (set ACKEE_DXC_DIR); D3D12 will compile with FXC and stop at \
                 Shader Model 5.1"
            ),
        }
        println!();
        let mut offered = Vec::new();
        for backends in [wgpu::Backends::DX12, wgpu::Backends::VULKAN] {
            let instance = Renderer::create_instance_on(backends);
            let renderer = match pollster::block_on(Renderer::offscreen(&instance, None, 64, 64)) {
                Ok(renderer) => renderer,
                Err(error) => {
                    println!("== {backends:?}: no renderer ({error})\n");
                    offered.push(None);
                    continue;
                }
            };
            let info = renderer.info();
            let caps = renderer.caps();
            println!(
                "== {} on {} ({})",
                info.backend, info.adapter_name, info.device_type
            );
            let adapter_info = renderer.adapter().get_info();
            println!(
                "driver: {} {}",
                adapter_info.driver, adapter_info.driver_info
            );
            println!(
                "renderer caps: tier {}, ray_query {}, bindless_materials {}, gpu_driven {}, \
                 mesh_shaders {}",
                caps.tier.name(),
                caps.ray_query,
                caps.bindless_materials,
                caps.gpu_driven,
                caps.mesh_shaders
            );
            let limits = renderer.adapter().limits();
            println!(
                "mesh limits (adapter): output vertices {}, output primitives {}, task payload {} \
                 bytes, mesh invocations {}; the renderer's floor met: {}",
                limits.max_mesh_output_vertices,
                limits.max_mesh_output_primitives,
                limits.max_task_payload_size,
                limits.max_mesh_invocations_per_workgroup,
                RenderCaps::mesh_shader_limits(&limits)
            );
            offered.push(Some(renderer.adapter().features()));
            match adapter_info.backend {
                wgpu::Backend::Dx12 => d3d12_report(&renderer),
                wgpu::Backend::Vulkan => vulkan_report(&renderer),
                _ => {}
            }
            println!();
        }

        println!("== wgpu features the adapter offers — D3D12 | Vulkan");
        let mark = |features: Option<wgpu::Features>, feature| match features {
            Some(features) if features.contains(feature) => "yes",
            Some(_) => "no",
            None => "-",
        };
        for &(name, feature) in FEATURES {
            println!(
                "{name:<48} {:>3} | {:>3}",
                mark(offered[0], feature),
                mark(offered.get(1).copied().flatten(), feature)
            );
        }
        println!(
            "variable-rate shading, sampler feedback, SER, opacity micromaps: no wgpu 30 feature \
             exists for any of them"
        );
    }

    fn feature_level_name(level: D3D_FEATURE_LEVEL) -> String {
        match level {
            D3D_FEATURE_LEVEL_12_2 => "12_2".into(),
            D3D_FEATURE_LEVEL_12_1 => "12_1".into(),
            D3D_FEATURE_LEVEL_12_0 => "12_0".into(),
            D3D_FEATURE_LEVEL_11_1 => "11_1".into(),
            D3D_FEATURE_LEVEL_11_0 => "11_0".into(),
            other => format!("{:#x}", other.0),
        }
    }

    fn shader_model_name(model: d3d12::D3D_SHADER_MODEL) -> String {
        // 0x51 is 5.1; 0x60.. are 6.0 onwards.
        let raw = model.0;
        format!("{}.{}", raw >> 4, raw & 0xf)
    }

    fn raytracing_tier_name(tier: d3d12::D3D12_RAYTRACING_TIER) -> String {
        match tier.0 {
            0 => "not supported".into(),
            10 => "1.0 (DXR 1.0)".into(),
            11 => "1.1 (DXR 1.1: inline ray query, ExecuteIndirect rays)".into(),
            12 => "1.2 (DXR 1.2: opacity micromaps, shader execution reordering)".into(),
            other => format!("raw {other}"),
        }
    }

    fn tier_name(raw: i32) -> String {
        match raw {
            0 => "not supported".into(),
            10 => "1".into(),
            11 => "1.1".into(),
            90 => "0.9".into(),
            100 => "1.0".into(),
            other => format!("raw {other}"),
        }
    }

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

    fn d3d12_report(renderer: &Renderer) {
        // SAFETY: the device is only read, within this function, while the renderer lives.
        let Some(hal) = (unsafe { renderer.device().as_hal::<Dx12>() }) else {
            println!("(not a wgpu-hal D3D12 device)");
            return;
        };
        let device = hal.raw_device();
        println!("-- ID3D12Device::CheckFeatureSupport");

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
        if unsafe { check(device, d3d12::D3D12_FEATURE_FEATURE_LEVELS, &mut levels) } {
            println!(
                "feature level: {} (DirectX 12 Ultimate needs 12_2: {})",
                feature_level_name(levels.MaxSupportedFeatureLevel),
                levels.MaxSupportedFeatureLevel == D3D_FEATURE_LEVEL_12_2
            );
        }

        // The highest shader model: asked from the top down, since a runtime older than the
        // model asked for refuses the query rather than lowering the answer.
        let mut highest = None;
        for model in [
            d3d12::D3D_SHADER_MODEL_6_9,
            d3d12::D3D_SHADER_MODEL_6_8,
            d3d12::D3D_SHADER_MODEL_6_7,
            d3d12::D3D_SHADER_MODEL_6_6,
            d3d12::D3D_SHADER_MODEL_6_5,
            d3d12::D3D_SHADER_MODEL_6_0,
        ] {
            let mut data = d3d12::D3D12_FEATURE_DATA_SHADER_MODEL {
                HighestShaderModel: model,
            };
            // SAFETY: the structure SHADER_MODEL names.
            if unsafe { check(device, d3d12::D3D12_FEATURE_SHADER_MODEL, &mut data) } {
                highest = Some(data.HighestShaderModel);
                break;
            }
        }
        match highest {
            Some(model) => println!(
                "highest shader model (runtime and driver): {} (asked from 6.9 down)",
                shader_model_name(model)
            ),
            None => println!("highest shader model: the query failed"),
        }

        let mut options1 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        // SAFETY: the structure OPTIONS1 names.
        if unsafe { check(device, d3d12::D3D12_FEATURE_D3D12_OPTIONS1, &mut options1) } {
            println!(
                "wave ops: {} (lanes {}..{}), int64 shader ops: {}",
                options1.WaveOps.as_bool(),
                options1.WaveLaneCountMin,
                options1.WaveLaneCountMax,
                options1.Int64ShaderOps.as_bool()
            );
        }

        let mut options5 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
        // SAFETY: the structure OPTIONS5 names.
        if unsafe { check(device, d3d12::D3D12_FEATURE_D3D12_OPTIONS5, &mut options5) } {
            println!(
                "raytracing tier: {}; render passes tier: {}",
                raytracing_tier_name(options5.RaytracingTier),
                options5.RenderPassesTier.0
            );
        }

        let mut options6 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS6::default();
        // SAFETY: the structure OPTIONS6 names.
        if unsafe { check(device, d3d12::D3D12_FEATURE_D3D12_OPTIONS6, &mut options6) } {
            println!(
                "variable-rate shading tier: {}; shading-rate image tile: {} px; additional \
                 rates (2x4, 4x2, 4x4): {}; per-primitive with viewport indexing: {}; \
                 background processing: {}",
                options6.VariableShadingRateTier.0,
                options6.ShadingRateImageTileSize,
                options6.AdditionalShadingRatesSupported.as_bool(),
                options6
                    .PerPrimitiveShadingRateSupportedWithViewportIndexing
                    .as_bool(),
                options6.BackgroundProcessingSupported.as_bool()
            );
        }

        let mut options7 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
        // SAFETY: the structure OPTIONS7 names.
        if unsafe { check(device, d3d12::D3D12_FEATURE_D3D12_OPTIONS7, &mut options7) } {
            println!(
                "mesh shader tier: {}; sampler feedback tier: {}",
                tier_name(options7.MeshShaderTier.0),
                tier_name(options7.SamplerFeedbackTier.0)
            );
        }

        let mut options9 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS9::default();
        // SAFETY: the structure OPTIONS9 names.
        if unsafe { check(device, d3d12::D3D12_FEATURE_D3D12_OPTIONS9, &mut options9) } {
            println!(
                "mesh shaders: pipeline statistics {}, full-range render-target array index {}, \
                 derivatives in mesh and amplification shaders {}",
                options9.MeshShaderPipelineStatsSupported.as_bool(),
                options9
                    .MeshShaderSupportsFullRangeRenderTargetArrayIndex
                    .as_bool(),
                options9
                    .DerivativesInMeshAndAmplificationShadersSupported
                    .as_bool()
            );
        }

        let mut options10 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS10::default();
        // SAFETY: the structure OPTIONS10 names.
        if unsafe { check(device, d3d12::D3D12_FEATURE_D3D12_OPTIONS10, &mut options10) } {
            println!(
                "VRS sum combiner: {}; per-primitive shading rate from mesh shaders: {}",
                options10.VariableRateShadingSumCombinerSupported.as_bool(),
                options10
                    .MeshShaderPerPrimitiveShadingRateSupported
                    .as_bool()
            );
        }

        let mut options12 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
        // SAFETY: the structure OPTIONS12 names.
        if unsafe { check(device, d3d12::D3D12_FEATURE_D3D12_OPTIONS12, &mut options12) } {
            println!(
                "enhanced barriers: {}",
                options12.EnhancedBarriersSupported.as_bool()
            );
        }

        let mut options21 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS21::default();
        // SAFETY: the structure OPTIONS21 names.
        if unsafe { check(device, d3d12::D3D12_FEATURE_D3D12_OPTIONS21, &mut options21) } {
            println!(
                "work graphs tier: {}; execute indirect tier: {}",
                tier_name(options21.WorkGraphsTier.0),
                tier_name(options21.ExecuteIndirectTier.0)
            );
        } else {
            println!("work graphs / execute indirect tier: the runtime does not know OPTIONS21");
        }
    }

    fn vulkan_report(renderer: &Renderer) {
        // SAFETY: the adapter is only read for its instance and physical device, within this
        // function, while the renderer lives.
        let Some(hal) = (unsafe { renderer.adapter().as_hal::<Vulkan>() }) else {
            println!("(not a wgpu-hal Vulkan adapter)");
            return;
        };
        let instance = hal.shared_instance().raw_instance();
        let physical = hal.raw_physical_device();
        // SAFETY: the physical device belongs to the instance.
        let extensions =
            unsafe { instance.enumerate_device_extension_properties(physical) }.unwrap_or_default();
        println!("-- Vulkan device extensions (the DirectX 12 Ultimate equivalents)");
        for &(name, what) in VULKAN_EXTENSIONS {
            let version = extensions
                .iter()
                .find(|e| e.extension_name_as_c_str() == Ok(name))
                .map(|e| e.spec_version);
            let offered = version.map_or("no".to_owned(), |v| format!("yes (v{v})"));
            println!("{:<44} {:<10} {what}", name.to_string_lossy(), offered);
        }
        let has = |name: &CStr| {
            extensions
                .iter()
                .any(|e| e.extension_name_as_c_str() == Ok(name))
        };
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
            println!(
                "fragment shading rate: pipeline (per draw) {}, primitive {}, attachment \
                 (image) {}; attachment texel {}x{}..{}x{}; per-primitive with multiple \
                 viewports {}",
                features.pipeline_fragment_shading_rate != 0,
                features.primitive_fragment_shading_rate != 0,
                features.attachment_fragment_shading_rate != 0,
                properties
                    .min_fragment_shading_rate_attachment_texel_size
                    .width,
                properties
                    .min_fragment_shading_rate_attachment_texel_size
                    .height,
                properties
                    .max_fragment_shading_rate_attachment_texel_size
                    .width,
                properties
                    .max_fragment_shading_rate_attachment_texel_size
                    .height,
                properties.primitive_fragment_shading_rate_with_multiple_viewports != 0
            );
        }
    }
}
