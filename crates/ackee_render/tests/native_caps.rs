//! `RenderCaps::native` on this machine's GPU (Phase 28d): the tiers D3D12 reports and the
//! equivalents Vulkan does, asked once when the renderer's device is made. Descriptive only, so
//! the tests check that they were asked and agree with what the renderer draws with, never that
//! a feature switched on them.
//!
//! Each backend skips (passes with a message) where it has no adapter. With the Agility SDK's
//! runtime beside the test binary or in `ACKEE_AGILITY_DIR` (`scripts/fetch-agility.ps1`, 1.619
//! or later) and `WGPU_DX12_AGILITY_SDK_REQUIRE=1`, D3D12 must report Shader Model 6.9.

use ackee_render::{NativeCaps, RenderError, Renderer, Tier, wgpu};

fn gpu_required() -> bool {
    std::env::var_os("ACKEE_REQUIRE_GPU").is_some()
}

fn native_on(backends: wgpu::Backends) -> Option<(Renderer, NativeCaps)> {
    let instance = Renderer::create_instance_on(backends);
    match pollster::block_on(Renderer::offscreen(&instance, None, 64, 64)) {
        Ok(renderer) => {
            let native = renderer.caps().native;
            eprintln!(
                "{} on {}: {}",
                renderer.info().backend,
                renderer.info().adapter_name,
                native.summary(renderer.adapter().get_info().backend)
            );
            Some((renderer, native))
        }
        Err(RenderError::NoAdapter(error)) => {
            eprintln!("skipping {backends:?}: no adapter ({error})");
            None
        }
        Err(error) => panic!("the {backends:?} renderer: {error}"),
    }
}

#[test]
fn d3d12_reports_its_tiers() {
    if !cfg!(windows) {
        eprintln!("skipping: D3D12 is Windows only");
        return;
    }
    let Some((renderer, native)) = native_on(wgpu::Backends::DX12) else {
        return;
    };
    assert!(native.queried, "D3D12 is asked on Windows");
    let level = native
        .feature_level
        .expect("every D3D12 device has a feature level");
    assert!(level.major >= 11, "{level}");
    let model = native.shader_model.expect("the shader model query answers");
    assert!(
        model.major >= 6 || renderer.caps().tier != Tier::Full,
        "{model}"
    );
    assert_eq!(
        native.dx12_ultimate,
        level >= ackee_render::native_caps::Version::new(12, 2)
    );
    // What wgpu offers can only be at most what the hardware has: a device with ray queries
    // through wgpu has raytracing tier 1.1, and mesh shaders through wgpu mesh shader tier 1.
    if renderer.caps().ray_query {
        assert!(native.ray_query, "wgpu traces, so the hardware has DXR 1.1");
    }
    if renderer.caps().mesh_shaders {
        assert_eq!(native.mesh_shader_tier, 1);
    }

    let agility = ackee_render::backend::d3d12_equipment().agility.clone();
    let required = std::env::var("WGPU_DX12_AGILITY_SDK_REQUIRE").is_ok_and(|v| v == "1");
    match agility {
        Some(agility) if required && agility.version >= 619 => assert!(
            model >= ackee_render::native_caps::Version::new(6, 9),
            "the Agility SDK {} was required, and brings Shader Model 6.9; the device says {model}",
            agility.version
        ),
        Some(agility) => eprintln!(
            "the Agility SDK {} is beside the binary; set WGPU_DX12_AGILITY_SDK_REQUIRE=1 to \
             hold it to Shader Model 6.9",
            agility.version
        ),
        None => eprintln!("no Agility SDK beside the binary: the system runtime, {model}"),
    }
}

#[test]
fn vulkan_reports_the_equivalents() {
    let Some((renderer, native)) = native_on(wgpu::Backends::VULKAN) else {
        return;
    };
    if !cfg!(windows) {
        assert!(!native.queried, "asked on Windows only, for now");
        return;
    }
    assert!(native.queried);
    assert_eq!(native.feature_level, None, "a D3D12 notion");
    assert_eq!(
        native.sampler_feedback_tier, None,
        "Vulkan has no sampler feedback"
    );
    if renderer.caps().ray_query {
        assert!(
            native.ray_query,
            "wgpu traces, so VK_KHR_ray_query is there"
        );
    }
    if renderer.caps().mesh_shaders {
        assert_eq!(native.mesh_shader_tier, 1, "VK_EXT_mesh_shader");
    }
}

/// On one GPU the two APIs describe the same hardware: DirectX 12 Ultimate on D3D12 is every
/// equivalent on Vulkan. Checked where both come up on the same adapter, and required of the
/// reference machine (an RTX 4070) under `ACKEE_REQUIRE_GPU`.
#[test]
fn both_backends_describe_the_same_gpu() {
    if !cfg!(windows) {
        eprintln!("skipping: D3D12 is Windows only");
        return;
    }
    let (Some((d3d12, on_d3d12)), Some((vulkan, on_vulkan))) = (
        native_on(wgpu::Backends::DX12),
        native_on(wgpu::Backends::VULKAN),
    ) else {
        return;
    };
    let (a, b) = (d3d12.adapter().get_info(), vulkan.adapter().get_info());
    if (a.vendor, a.device) != (b.vendor, b.device) {
        eprintln!("skipping: the two backends picked different GPUs");
        return;
    }
    if gpu_required() || on_d3d12.dx12_ultimate {
        assert_eq!(on_d3d12.dx12_ultimate, on_vulkan.dx12_ultimate);
        assert_eq!(on_d3d12.vrs_tile_size, on_vulkan.vrs_tile_size);
        assert_eq!(on_d3d12.mesh_shader_tier, on_vulkan.mesh_shader_tier);
        assert_eq!(on_d3d12.opacity_micromaps, on_vulkan.opacity_micromaps);
    }
}
