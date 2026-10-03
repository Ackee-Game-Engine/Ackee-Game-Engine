//! The meshlet mesh shaders on D3D12 with DXC: that they build, draw a frame with no
//! validation error, and draw the frame Vulkan draws.
//!
//! The mesh shaders are Shader Model 6.5, so D3D12 only offers them where DXC is there to
//! compile them; with FXC alone the adapter reports no mesh shaders and the compute cull draws
//! instead. That makes this path the one the rest of the suite never reaches: wgpu picks FXC for
//! a test binary with no `dxcompiler.dll` beside it, and CI runs on Vulkan. It is also the path
//! that broke — naga's HLSL for a mesh entry point taking `local_invocation_index` declared the
//! parameter twice and DXC refused it (see `tests/shaders.rs`) — so this asks for DXC by name.
//!
//! DXC is looked for in `ACKEE_DXC_DIR`, beside the test binary, and in the Windows SDK's
//! redistributable directory, which is where `scripts/fetch-dxc.ps1` copies it from. The test
//! skips (passes with a message) off Windows, without DXC, without a D3D12 adapter, or on one
//! with no mesh shaders — the last unless `ACKEE_REQUIRE_GPU=1` is set and the adapter has them,
//! in which case a renderer that ends up without them is a failure.
//!
//! Its own file, so its own process: it puts the DXC directory on `PATH` (DXC finds `dxil.dll`,
//! which signs what it compiles, by the ordinary DLL search) and no other test shares that.
#![expect(
    unsafe_code,
    reason = "the test puts DXC on PATH before any thread reads it"
)]

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, DirectionalLight, MaterialDesc, MeshRenderer,
    PostSettings, RenderCaps, RenderError, Renderer,
};
use ackee_scene::Transform;

const WIDTH: u32 = 240;
const HEIGHT: u32 = 180;

fn gpu_required() -> bool {
    std::env::var_os("ACKEE_REQUIRE_GPU").is_some()
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

/// The directory holding both `dxcompiler.dll` and `dxil.dll`, if there is one: DXC without
/// `dxil.dll` compiles shaders D3D12 refuses to load, unsigned.
fn dxc_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("ACKEE_DXC_DIR") {
        candidates.push(dir.into());
    }
    // `target/<profile>/deps/<test>.exe`: beside it, and in the profile directory where
    // `scripts/fetch-dxc.ps1` puts them for the player.
    if let Ok(exe) = std::env::current_exe() {
        candidates.extend(exe.ancestors().skip(1).take(2).map(PathBuf::from));
    }
    let program_files =
        std::env::var_os("ProgramFiles(x86)").unwrap_or_else(|| r"C:\Program Files (x86)".into());
    candidates.push(PathBuf::from(program_files).join(r"Windows Kits\10\Redist\D3D\x64"));
    candidates
        .into_iter()
        .find(|dir| dir.join("dxcompiler.dll").is_file() && dir.join("dxil.dll").is_file())
}

/// A renderer on `instance`'s backends, or `None` (with the reason printed) when there is no adapter.
fn renderer_on(instance: &wgpu::Instance, what: &str) -> Option<Renderer> {
    match pollster::block_on(Renderer::offscreen(instance, None, WIDTH, HEIGHT)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) => {
            eprintln!("skipping {what}: no adapter ({e})");
            None
        }
        Err(e) => panic!("failed to create the {what} renderer: {e}"),
    }
}

/// A short hall: a wall, a floor and a row of spheres, lit by a shadowing sun. Enough curved
/// surface to split into many meshlets, and every pass a mesh shader draws in has something to
/// do: the forward pass, the shadow cascades and the pre-pass's motion vectors.
fn hall(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.6, 9.0).looking_at(Vec3::new(0.0, 0.8, -6.0), Vec3::Y),
        Camera {
            far: 80.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.35, -1.0, -0.4), Vec3::Y),
        DirectionalLight::default(),
    ));
    let floor = renderer.upload_mesh(&MeshData::plane(40.0, 12.0));
    let wall = renderer.upload_mesh(&MeshData::cube(1.0));
    let ball = renderer.upload_mesh(&MeshData::sphere(0.7, 32, 24));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.35, 0.36, 0.38, 1.0],
        roughness: 0.8,
        ..Default::default()
    });
    let copper = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.5, 0.35, 1.0],
        metallic: 0.7,
        roughness: 0.4,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: grey,
        },
    ));
    world.spawn_bundle((
        Transform {
            translation: Vec3::new(-2.6, 2.0, -4.0),
            scale: Vec3::new(0.5, 4.0, 20.0),
            ..Default::default()
        },
        MeshRenderer {
            mesh: wall,
            material: grey,
        },
    ));
    for i in 0..6 {
        world.spawn_bundle((
            Transform::from_xyz(
                if i % 2 == 0 { -0.9 } else { 0.9 },
                0.7,
                4.0 - i as f32 * 2.6,
            ),
            MeshRenderer {
                mesh: ball,
                material: copper,
            },
        ));
    }
    world
}

/// A depth pre-pass (ambient occlusion asks for one) with motion vectors (TAA asks for those),
/// so the frame goes through all three of the meshlet mesh shaders.
fn post() -> PostSettings {
    PostSettings {
        ambient_occlusion: Some(AmbientOcclusion::default()),
        anti_aliasing: AntiAliasing::Taa,
        ..Default::default()
    }
}

/// Draws the hall for a few frames inside a validation error scope and returns the last one.
fn draw(renderer: &mut Renderer, what: &str) -> ImageData {
    let world = hall(renderer);
    renderer.set_post_settings(post());
    let scope = renderer
        .device()
        .push_error_scope(wgpu::ErrorFilter::Validation);
    for _ in 0..4 {
        renderer.render_world(&world).expect("the frame renders");
    }
    let image = renderer.read_pixels().expect("the frame reads back");
    if let Some(error) = pollster::block_on(scope.pop()) {
        panic!("{what}: the meshlet frame raised a validation error: {error}");
    }
    assert!(
        renderer.stats().mesh_shader_draws,
        "{what}: the frame was drawn through the mesh shaders"
    );
    image
}

/// The mean absolute difference between two frames, in 8-bit levels per colour channel.
fn mean_error(a: &ImageData, b: &ImageData) -> f32 {
    assert_eq!(a.rgba8.len(), b.rgba8.len(), "the frames are the same size");
    let total: u64 = a
        .rgba8
        .chunks(4)
        .zip(b.rgba8.chunks(4))
        .map(|(x, y)| {
            x[..3]
                .iter()
                .zip(&y[..3])
                .map(|(p, q)| u64::from(p.abs_diff(*q)))
                .sum::<u64>()
        })
        .sum();
    total as f32 / (a.rgba8.len() / 4 * 3) as f32
}

#[test]
fn the_meshlet_mesh_shaders_build_and_draw_on_d3d12_with_dxc() {
    if !cfg!(windows) {
        eprintln!("skipping: D3D12 is Windows only");
        return;
    }
    let Some(dir) = dxc_dir() else {
        eprintln!(
            "skipping: no dxcompiler.dll and dxil.dll (set ACKEE_DXC_DIR, run \
             scripts/fetch-dxc.ps1, or install the Windows SDK)"
        );
        return;
    };
    eprintln!("DXC from {}", dir.display());
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(&path)))
            .expect("the DXC directory goes on PATH");
    // SAFETY: this file's only test, run before any other thread of it reads the environment.
    unsafe { std::env::set_var("PATH", path) };

    // Vulkan on the same machine, where it has mesh shaders too, draws the frame to compare
    // with. First, so that a D3D12 renderer that fails to build still leaves it behind.
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    descriptor.backends = wgpu::Backends::VULKAN;
    let vulkan = wgpu::Instance::new(descriptor);
    let reference = renderer_on(&vulkan, "the Vulkan comparison").and_then(|mut renderer| {
        if !renderer.caps().mesh_shaders {
            eprintln!("skipping the Vulkan comparison: no mesh shaders there");
            return None;
        }
        let image = draw(&mut renderer, "Vulkan");
        save(&image, "meshlets_d3d12_vulkan.png");
        Some(image)
    });

    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    descriptor.backends = wgpu::Backends::DX12;
    // DXC by name: `Auto` falls back to FXC without a word, and FXC has no mesh shaders, which
    // would make this a test of the compute cull.
    descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::DynamicDxc {
        dxc_path: dir.join("dxcompiler.dll").to_string_lossy().into_owned(),
    };
    let dx12 = wgpu::Instance::new(descriptor);
    // Building the renderer builds every pipeline, the three meshlet mesh pipelines among them,
    // and a pipeline DXC refuses is an uncaptured error, which fails the test here.
    let Some(mut renderer) = renderer_on(&dx12, "D3D12") else {
        return;
    };
    let info = renderer.info();
    eprintln!("D3D12 adapter: {} ({})", info.adapter_name, info.backend);
    assert_eq!(info.backend, "Dx12", "the instance offered D3D12 only");
    if !renderer.caps().mesh_shaders {
        let offered = renderer
            .adapter()
            .features()
            .contains(RenderCaps::MESH_SHADER_FEATURES)
            && RenderCaps::mesh_shader_limits(&renderer.adapter().limits())
            && !RenderCaps::mesh_shaders_forced_off();
        assert!(
            !(offered && gpu_required()),
            "the D3D12 adapter offers mesh shaders with DXC, but the renderer has none"
        );
        eprintln!("skipping: the D3D12 adapter has no mesh shaders with this DXC");
        return;
    }
    let d3d12 = draw(&mut renderer, "D3D12");
    save(&d3d12, "meshlets_d3d12.png");

    let Some(reference) = reference else {
        return;
    };
    let mean = mean_error(&d3d12, &reference);
    eprintln!("D3D12 with DXC against Vulkan: {mean:.3} levels");
    // Two compilers and two drivers' worth of floating point, through a temporal filter: not
    // zero, but a meshlet dropped or drawn out of place is hundreds of levels over its pixels.
    assert!(
        mean < 2.0,
        "D3D12 and Vulkan drew different meshlet frames ({mean:.3} levels apart)"
    );
}
