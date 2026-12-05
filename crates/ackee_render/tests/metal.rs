//! Metal on Apple silicon (Phase 100A2): what an Apple GPU supports of the Full tier, pass by
//! pass, asked of the device the renderer makes on the Metal backend.
//!
//! Every Apple GPU the engine supports draws with the Full tier: compute shaders, storage
//! buffers and indirect draws, so the GPU-driven paths, clustered lighting and dynamic GI run
//! as they do on desktop Vulkan and D3D12. The capabilities on top of Full are the GPU's and
//! the backend's: the record prints each with the passes it decides, and the book's macOS
//! chapter keeps what the reference Mac reported. Mesh shaders are the one the engine turns
//! down where the GPU offers them: on an M2 wgpu's draw the clustered market without its
//! models, so Metal's meshlets go through the compute cull, which draws the right frame.
//! NVIDIA's (DLSS, Ray Reconstruction, Mega Geometry) are never on Metal.
//!
//! Skips (passes with a message) anywhere but macOS and iOS, or without a Metal adapter;
//! `ACKEE_REQUIRE_GPU=1` makes a missing adapter fail.

use ackee_render::{RenderError, Renderer, Tier, wgpu};

fn metal() -> Option<Renderer> {
    if !cfg!(target_vendor = "apple") {
        eprintln!("skipping: Metal is Apple's");
        return None;
    }
    let instance = Renderer::create_instance_on(wgpu::Backends::METAL);
    match pollster::block_on(Renderer::offscreen(&instance, None, 64, 64)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(error)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping: no Metal adapter ({error})");
            None
        }
        Err(error) => panic!("no renderer on Metal: {error}"),
    }
}

fn yes(on: bool) -> &'static str {
    if on { "yes" } else { "no" }
}

#[test]
fn an_apple_gpu_draws_with_the_full_tier_and_says_what_it_adds() {
    let Some(renderer) = metal() else { return };
    let info = renderer.info();
    let caps = *renderer.caps();
    assert_eq!(info.backend, "Metal", "{info:?}");
    assert_eq!(
        caps.tier,
        Tier::Full,
        "every Apple GPU draws with Full: {caps:?}"
    );
    assert!(caps.compute_shaders && caps.storage_buffers && caps.indirect_draws);
    assert!(
        caps.gpu_driven,
        "compute culling and indirect draws are what Full is: {caps:?}"
    );
    assert!(caps.astc_textures, "every Apple GPU samples ASTC: {caps:?}");
    assert!(caps.float_render_targets);
    assert!(
        !caps.mesh_shaders,
        "Metal draws meshlets with the compute cull until wgpu's mesh shaders draw the right \
         frame there (tests/clustered.rs): {caps:?}"
    );
    assert!(
        !(caps.dlss || caps.ray_reconstruction || caps.mega_geometry),
        "NVIDIA's are never on Metal: {caps:?}"
    );

    let rows = [
        (
            "Full tier: forward and deferred, clustered lights, dynamic GI, GPU particles",
            true,
        ),
        (
            "GPU-driven meshlets (compute cull, indirect draws)",
            caps.gpu_driven,
        ),
        ("mesh shaders (task and mesh)", caps.mesh_shaders),
        (
            "virtual geometry's one-pass raster (64-bit atomics)",
            caps.wide_atomics,
        ),
        (
            "ray queries (traced shadows, reflections, GI)",
            caps.ray_query,
        ),
        ("bindless materials", caps.bindless_materials),
        (
            "forced early depth (texture streaming's feedback)",
            caps.early_depth_test,
        ),
        ("ASTC textures", caps.astc_textures),
        ("BC textures", caps.compressed_textures),
        ("32-bit float targets", caps.float_render_targets),
        ("opacity micromaps", caps.opacity_micromaps),
    ];
    eprintln!("{} on {}:", info.backend, info.adapter_name);
    for (pass, on) in rows {
        eprintln!("  {:<4} {pass}", yes(on));
    }
    eprintln!("  max texture {}", caps.max_texture_size);
    // Where a capability is missing, the passes that need it say why, as on any other GPU.
    if let Some(why) = ackee_render::RenderCaps::why_no_ray_query(renderer.adapter()) {
        eprintln!("  no ray queries: {why}");
    }
    if let Some(why) = ackee_render::RenderCaps::why_no_mesh_shaders(renderer.adapter()) {
        eprintln!("  no mesh shaders: {why}");
    }
}
