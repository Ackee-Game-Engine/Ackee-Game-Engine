//! D3D12 without DXC (Phase 28b): `ACKEE_DXC=off` makes the renderer take FXC as a machine
//! without the compiler does, and the renderer then says what it has lost and why rather than
//! the backend quietly having less.
//!
//! Its own file, so its own process: the D3D12 equipment is looked for once a process, and this
//! one sets `ACKEE_DXC` before anything looks.
#![expect(
    unsafe_code,
    reason = "the test sets an environment variable before any thread reads it"
)]

use ackee_render::backend;
use ackee_render::{RenderCaps, RenderError, Renderer, Tier, wgpu};

#[test]
fn a_d3d12_renderer_without_dxc_says_why_it_does_not_trace() {
    if !cfg!(windows) {
        eprintln!("skipping: D3D12 is Windows only");
        return;
    }
    if std::env::var_os("WGPU_DX12_COMPILER").is_some() {
        eprintln!("skipping: WGPU_DX12_COMPILER chooses the compiler for this run");
        return;
    }
    // SAFETY: this file's only test, before any other thread of it reads the environment.
    unsafe { std::env::set_var("ACKEE_DXC", "off") };
    let equipment = backend::d3d12_equipment();
    assert!(equipment.dxc.is_none(), "ACKEE_DXC=off takes FXC");
    let reason = equipment.why_no_dxc().expect("a reason");
    assert!(reason.contains("FXC"), "{reason}");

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
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: not the Full tier");
        return;
    }
    let caps = renderer.caps();
    assert!(!caps.ray_query, "FXC has no Shader Model 6.5");
    assert!(!caps.mesh_shaders, "FXC has no Shader Model 6.5");
    assert!(caps.gpu_driven, "the compute cull draws meshlets instead");
    let rays = RenderCaps::why_no_ray_query(renderer.adapter()).expect("a reason");
    assert!(rays.contains("DXC"), "{rays}");
    let meshes = RenderCaps::why_no_mesh_shaders(renderer.adapter()).expect("a reason");
    assert!(meshes.contains("DXC"), "{meshes}");
    // And the list the editor's Problems panel shows (Phase 28k) names all three, each with
    // the reason above.
    let off = renderer.features_off();
    let names: Vec<&str> = off.iter().map(|(name, _)| *name).collect();
    for (name, why) in [
        ("Shader Model 6.5 on D3D12", reason),
        ("Ray tracing", rays),
        ("Mesh shaders", meshes),
    ] {
        let listed = off.iter().find(|(listed, _)| *listed == name);
        assert_eq!(listed.map(|(_, why)| why.as_str()), Some(why), "{names:?}");
    }
}
