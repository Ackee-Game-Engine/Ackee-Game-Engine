//! D3D12 given DXC by name (Phase 28b): a renderer made the ordinary way — no `PATH`, no
//! `WGPU_DX12_COMPILER` — finds the compiler beside the binary, in `ACKEE_DXC_DIR` or in the
//! Windows SDK, and has what Shader Model 6.5 brings: ray queries and mesh shaders, as Vulkan
//! has them on the same GPU.
//!
//! Skips (passes with a message) off Windows, without a D3D12 adapter and without DXC anywhere
//! it is looked for; under `ACKEE_REQUIRE_GPU` on a machine with DXC and an adapter whose
//! hardware traces, a renderer without them is a failure. `tests/d3d12_without_dxc.rs` is the
//! other half, in a process of its own.

use ackee_render::backend::{self, DxcSource};
use ackee_render::{RenderCaps, RenderError, Renderer, Tier, wgpu};

fn gpu_required() -> bool {
    std::env::var_os("ACKEE_REQUIRE_GPU").is_some()
}

#[test]
fn a_d3d12_renderer_finds_dxc_and_has_shader_model_6_5() {
    if !cfg!(windows) {
        eprintln!("skipping: D3D12 is Windows only");
        return;
    }
    if std::env::var_os("WGPU_DX12_COMPILER").is_some() {
        eprintln!("skipping: WGPU_DX12_COMPILER chooses the compiler for this run");
        return;
    }
    let equipment = backend::d3d12_equipment();
    let Some(found) = &equipment.dxc else {
        eprintln!(
            "skipping: {}",
            equipment.why_no_dxc().unwrap_or("no DXC to be found")
        );
        return;
    };
    eprintln!("DXC {} ({})", found.dir.display(), found.source.describe());
    assert!(backend::has_dxc(&found.dir));
    // The directories cargo and cargo-nextest put on a test's PATH themselves: the test binary's
    // own (`target/debug/deps`) and the one above it (`target/debug`), where
    // `scripts/fetch-dxc.ps1` puts DXC for the tools. Anywhere else DXC must be off PATH, which
    // is the point: the renderer names it.
    let exe = std::env::current_exe().ok();
    let cargo_dirs: Vec<&std::path::Path> = exe
        .iter()
        .flat_map(|exe| exe.ancestors().skip(1).take(2))
        .collect();
    let same = |a: &std::path::Path, b: &std::path::Path| {
        a == b
            || a.canonicalize()
                .ok()
                .is_some_and(|a| b.canonicalize().ok() == Some(a))
    };
    if found.source != DxcSource::BesideExecutable
        && !cargo_dirs.iter().any(|dir| same(dir, &found.dir))
    {
        let path = std::env::var_os("PATH").unwrap_or_default();
        assert!(
            !std::env::split_paths(&path).any(|dir| same(&dir, &found.dir)),
            "the test runs with DXC's directory off PATH"
        );
    }

    let instance = Renderer::create_instance_on(wgpu::Backends::DX12);
    let renderer = match pollster::block_on(Renderer::offscreen(&instance, None, 64, 64)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(error)) => {
            eprintln!("skipping: no D3D12 adapter ({error})");
            return;
        }
        Err(error) => panic!("the D3D12 renderer: {error}"),
    };
    assert_eq!(renderer.info().backend, "Dx12");
    let caps = renderer.caps();
    eprintln!(
        "{}: tier {}, ray_query {}, mesh_shaders {}",
        renderer.info().adapter_name,
        caps.tier.name(),
        caps.ray_query,
        caps.mesh_shaders
    );
    if caps.tier != Tier::Full {
        eprintln!("skipping: not the Full tier");
        return;
    }
    let features = renderer.adapter().features();
    // With DXC, the adapter's features are the hardware's; which of them this GPU has is its
    // business, but a GPU that has them must end up with them.
    let traces = features.contains(RenderCaps::RAY_QUERY_FEATURES);
    let meshes = features.contains(RenderCaps::MESH_SHADER_FEATURES)
        && RenderCaps::mesh_shader_limits(&renderer.adapter().limits());
    if gpu_required() {
        assert!(
            traces && meshes,
            "DXC is there, so a DirectX 12 Ultimate GPU offers ray queries and mesh shaders"
        );
    }
    assert_eq!(
        caps.ray_query,
        traces && !RenderCaps::ray_tracing_forced_off()
    );
    assert_eq!(
        caps.mesh_shaders,
        meshes && !RenderCaps::mesh_shaders_forced_off() && !RenderCaps::gpu_driven_forced_off()
    );
    assert_eq!(
        RenderCaps::why_no_ray_query(renderer.adapter()).is_some(),
        !traces
    );
}
