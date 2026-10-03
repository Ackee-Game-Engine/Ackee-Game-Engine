//! Virtual geometry's mesh-shader raster on D3D12 with DXC (Phase 28g): that its pipelines
//! build, draw a frame with no validation error on every raster, write the visibility buffer the
//! vertex raster writes, and draw the frame Vulkan draws.
//!
//! The mesh raster is Shader Model 6.5, so D3D12 only has it where DXC is there to compile it;
//! with FXC alone the adapter reports no mesh shaders and the vertex raster draws instead. That
//! makes it a path the Vulkan suite never reaches — and the one place naga's HLSL for
//! per-primitive outputs (`LOCn : primitive`, read by the fragment stage) is compiled at all —
//! so this asks for DXC by name, as `meshlets_d3d12.rs` does.
//!
//! DXC is looked for in `ACKEE_DXC_DIR`, beside the test binary, and in the Windows SDK's
//! redistributable directory. The test skips (passes with a message) off Windows, without DXC,
//! without a D3D12 adapter, or on one with no mesh shaders — the last unless
//! `ACKEE_REQUIRE_GPU=1` is set and the adapter has them, in which case a renderer that ends up
//! without them is a failure.
//!
//! Its own file, so its own process: it puts the DXC directory on `PATH` and no other test
//! shares that.
#![expect(
    unsafe_code,
    reason = "the test puts DXC on PATH before any thread reads it"
)]

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::Handle;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_geometry::{Mesh, Part, Vertex};
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, RenderCaps, RenderError, Renderer,
    VirtualMesh, VirtualMeshRenderer, VirtualRasterPath, VirtualSettings,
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

/// The directory holding both `dxcompiler.dll` and `dxil.dll`, if there is one.
fn dxc_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("ACKEE_DXC_DIR") {
        candidates.push(dir.into());
    }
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

/// A renderer on `instance`'s backends, or `None` (with the reason printed) when there is no
/// adapter.
fn renderer_on(instance: &wgpu::Instance, what: &str) -> Option<Renderer> {
    match pollster::block_on(Renderer::offscreen(instance, None, WIDTH, HEIGHT)) {
        Ok(mut renderer) => {
            // The counters are the previous frame's, so `settle` knows which frame it read.
            renderer.set_deterministic_streaming(true);
            Some(renderer)
        }
        Err(RenderError::NoAdapter(e)) => {
            eprintln!("skipping {what}: no adapter ({e})");
            None
        }
        Err(e) => panic!("failed to create the {what} renderer: {e}"),
    }
}

/// A sphere of enough triangles for a DAG several levels deep.
fn sphere(rings: usize, segments: usize) -> Mesh {
    let mut mesh = Mesh::default();
    for ring in 0..=rings {
        let phi = ring as f32 / rings as f32 * std::f32::consts::PI;
        for segment in 0..segments {
            let theta = segment as f32 / segments as f32 * std::f32::consts::TAU;
            let normal = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
            mesh.vertices.push(Vertex {
                position: normal.to_array(),
                normal: normal.to_array(),
                uv: [segment as f32 / segments as f32, ring as f32 / rings as f32],
                tangent: [1.0, 0.0, 0.0, 1.0],
                uv1: [0.0, 0.0],
            });
        }
    }
    let row = segments as u32;
    for ring in 0..rings as u32 {
        for segment in 0..row {
            let next = (segment + 1) % row;
            let (a, b) = (ring * row + segment, ring * row + next);
            let (c, d) = ((ring + 1) * row + segment, (ring + 1) * row + next);
            mesh.indices.extend_from_slice(&[a, c, d, a, d, b]);
        }
    }
    mesh
}

/// The sphere's DAG and pages, written once where both renderers' VFS reads them.
fn cook() -> String {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/virtual_geometry_d3d12");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dag = ackee_geometry::build(&[Part {
        mesh: sphere(56, 72),
        material: 0,
    }])
    .expect("a DAG");
    let asset = dir.join("statue.ackgeo").to_string_lossy().into_owned();
    std::fs::write(&asset, ackee_geometry::encode(&dag)).unwrap();
    for (index, page) in dag.pages.iter().enumerate() {
        std::fs::write(
            ackee_geometry::page_name(&asset, index as u32),
            ackee_geometry::encode_page(page),
        )
        .unwrap();
    }
    asset
}

fn upload(renderer: &mut Renderer, asset: &str) -> Handle<VirtualMesh> {
    let header = ackee_geometry::decode(&std::fs::read(asset).unwrap()).expect("a header");
    renderer
        .upload_virtual_mesh(asset, &header, Vec::new(), None)
        .expect("a Full-tier renderer takes the asset")
}

/// The statue over a floor under a shadowing sun: the camera's raster and the cascades both
/// draw clusters.
fn hall(renderer: &mut Renderer, asset: Handle<VirtualMesh>) -> World {
    let floor = renderer.upload_mesh(&MeshData::plane(1.0, 1.0));
    let material = renderer.create_material(MaterialDesc::default());
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, -1.2, 0.0).with_scale(Vec3::splat(12.0)),
        MeshRenderer {
            mesh: floor,
            material,
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        VirtualMeshRenderer { asset, material },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 3.6).looking_at(Vec3::new(0.0, -0.3, 0.0), Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_at(Vec3::new(-0.3, -1.0, 0.6), Vec3::Y),
        DirectionalLight::default(),
    ));
    world
}

/// Draws until the streamer has caught up, as `virtual_geometry.rs` does.
fn settle(renderer: &mut Renderer, world: &World) {
    for frame in 0..24 {
        renderer.render_world(world).expect("the frame renders");
        renderer.finish_virtual_streaming();
        if frame >= 3 && renderer.stats().vg_clusters_coarse == 0 {
            renderer.render_world(world).expect("the frame renders");
            renderer.render_world(world).expect("the frame renders");
            return;
        }
    }
}

/// What one raster drew: the frame and the visibility buffer.
struct Drawn {
    frame: ImageData,
    ids: Vec<[u32; 2]>,
}

/// Draws the hall with `raster` inside a validation error scope.
fn draw(renderer: &mut Renderer, world: &World, raster: VirtualRasterPath, what: &str) -> Drawn {
    renderer.set_virtual_geometry(VirtualSettings {
        raster,
        ..renderer.virtual_geometry_settings()
    });
    let scope = renderer
        .device()
        .push_error_scope(wgpu::ErrorFilter::Validation);
    settle(renderer, world);
    let frame = renderer.read_pixels().expect("the frame reads back");
    if let Some(error) = pollster::block_on(scope.pop()) {
        panic!("{what} {raster:?}: the frame raised a validation error: {error}");
    }
    let stats = renderer.stats();
    assert!(
        stats.vg_clusters > 0,
        "{what} {raster:?}: nothing was drawn"
    );
    assert_eq!(
        stats.vg_raster_mesh,
        raster != VirtualRasterPath::Vertex,
        "{what} {raster:?}: drawn through the mesh shaders"
    );
    assert_eq!(
        stats.vg_raster_amplified,
        raster == VirtualRasterPath::MeshAmplified,
        "{what} {raster:?}: drawn through the task stage"
    );
    let (_, _, ids) = renderer.read_visibility().expect("a visibility buffer");
    Drawn { frame, ids }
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

/// The share of two visibility buffers' pixels that hold the same ids.
fn same_ids(a: &[[u32; 2]], b: &[[u32; 2]]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).filter(|(p, q)| p == q).count() as f64 / a.len() as f64
}

#[test]
fn the_virtual_mesh_raster_builds_and_draws_on_d3d12_with_dxc() {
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
    let asset = cook();

    // Vulkan on the same machine draws the frame to compare with, through its own mesh raster
    // where it has one.
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    descriptor.backends = wgpu::Backends::VULKAN;
    let vulkan = wgpu::Instance::new(descriptor);
    let reference = renderer_on(&vulkan, "the Vulkan comparison").map(|mut renderer| {
        let handle = upload(&mut renderer, &asset);
        let world = hall(&mut renderer, handle);
        let raster = match renderer.caps().mesh_shaders {
            true => VirtualRasterPath::Mesh,
            false => VirtualRasterPath::Vertex,
        };
        let drawn = draw(&mut renderer, &world, raster, "Vulkan");
        save(&drawn.frame, "virtual_geometry_d3d12_vulkan.png");
        drawn
    });

    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    descriptor.backends = wgpu::Backends::DX12;
    // DXC by name: `Auto` falls back to FXC without a word, and FXC has no mesh shaders.
    descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::DynamicDxc {
        dxc_path: dir.join("dxcompiler.dll").to_string_lossy().into_owned(),
    };
    let dx12 = wgpu::Instance::new(descriptor);
    // Building the renderer builds the mesh raster's four pipelines and its argument pass; a
    // pipeline DXC refuses is an uncaptured error, which fails the test here.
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
    let handle = upload(&mut renderer, &asset);
    let world = hall(&mut renderer, handle);
    let vertex = draw(&mut renderer, &world, VirtualRasterPath::Vertex, "D3D12");
    save(&vertex.frame, "virtual_geometry_d3d12_vertex.png");
    for raster in [VirtualRasterPath::Mesh, VirtualRasterPath::MeshAmplified] {
        let drawn = draw(&mut renderer, &world, raster, "D3D12");
        save(
            &drawn.frame,
            &format!("virtual_geometry_d3d12_{raster:?}.png"),
        );
        let same = same_ids(&vertex.ids, &drawn.ids);
        let error = mean_error(&vertex.frame, &drawn.frame);
        eprintln!(
            "D3D12 {raster:?} against D3D12 Vertex: {:.4}% of ids identical, frames {error:.4} \
             levels apart",
            same * 100.0
        );
        assert!(
            drawn.ids == vertex.ids && drawn.frame.rgba8 == vertex.frame.rgba8,
            "D3D12 {raster:?} drew a different visibility buffer from the vertex raster: \
             {:.3}% identical, {error:.4} levels",
            same * 100.0
        );
    }

    let Some(reference) = reference else {
        return;
    };
    let mean = mean_error(&vertex.frame, &reference.frame);
    eprintln!("D3D12 against Vulkan: {mean:.3} levels");
    // Two compilers and two drivers' worth of floating point: not zero, but a cluster dropped
    // or drawn out of place is hundreds of levels over its pixels.
    assert!(
        mean < 2.0,
        "D3D12 and Vulkan drew different virtual geometry frames ({mean:.3} levels apart)"
    );
}
