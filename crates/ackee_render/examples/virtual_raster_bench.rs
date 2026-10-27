//! What virtual geometry's three rasters cost on one scene, for `docs/perf.md` and the
//! amplification decision in ADR 0036 (Phase 28g).
//!
//! A sphere of about 200,000 triangles is cooked into a cluster DAG and placed 4,352 times: a
//! 16 × 16 grid close to the camera, whose cuts go deep, and a 64 × 64 field of them far off,
//! whose cuts are a few coarse clusters each — so the bins hold tens of thousands of clusters of
//! both sizes. A shadowing sun draws four cascades from cuts of their own. The renderer is
//! headless and waits for the GPU after every frame, and the camera stands still, so every
//! frame draws the same cut.
//!
//! Each raster in turn — the vertex path (`draw_indirect`, a fixed 124 triangles a cluster), the
//! mesh path (a mesh workgroup a cluster) and the mesh path behind a task stage — is warmed up
//! and then timed, and the GPU passes it touches are printed, as both frame time and frame rate:
//! `virtual raster` (the camera's visibility buffer) and `shadow cascades` (where the cascades'
//! clusters are drawn; nothing else in the scene casts).
//!
//! ```text
//! cargo run --release -p ackee_render --example virtual_raster_bench -- [--width 1920]
//!     [--height 1080] [--warmup 60] [--frames 300] [--near 16] [--far 64] [--rings 316]
//! ```
//!
//! `WGPU_BACKEND=dx12` (with DXC: `ACKEE_DXC_DIR`) measures D3D12. A device without mesh
//! shaders measures the vertex path alone.
//!
//! `--software` measures the compute rasterizer instead (Phase 86e, ADR 0122): on each raster
//! the camera's other bins can take, the small bin drawn by the hardware, by the compute
//! rasterizer's two 32-bit passes, and by its one pass of 64-bit atomics where the device has
//! them. `virtual software` and `virtual merge` are its passes.

use std::time::{Duration, Instant};

use ackee_core::math::Vec3;
use ackee_core::profile;
use ackee_ecs::World;
use ackee_geometry::{Mesh, Part, Vertex};
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, PostSettings, Renderer, SoftwareAtomics,
    VirtualMeshRenderer, VirtualRasterPath, VirtualSettings,
};
use ackee_scene::Transform;

struct Options {
    width: u32,
    height: u32,
    warmup: usize,
    frames: usize,
    near: usize,
    far: usize,
    rings: usize,
    software: bool,
}

fn options() -> Options {
    let mut options = Options {
        width: 1920,
        height: 1080,
        warmup: 60,
        frames: 300,
        near: 16,
        far: 64,
        rings: 316,
        software: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || {
            args.next()
                .and_then(|value| value.parse::<usize>().ok())
                .expect("a number")
        };
        match arg.as_str() {
            "--width" => options.width = number() as u32,
            "--height" => options.height = number() as u32,
            "--warmup" => options.warmup = number(),
            "--frames" => options.frames = number(),
            "--near" => options.near = number(),
            "--far" => options.far = number(),
            "--rings" => options.rings = number(),
            "--software" => options.software = true,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// A UV sphere of `rings` × `rings` quads: two triangles each, so 316 is about 200,000.
fn sphere(rings: usize) -> Mesh {
    let segments = rings;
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

/// Cooks the sphere into a DAG with its pages and uploads it.
fn statue(renderer: &mut Renderer, rings: usize) -> ackee_core::Handle<ackee_render::VirtualMesh> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = root.join("target/ackee-test-scratch/virtual_raster_bench");
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let mesh = sphere(rings);
    let triangles = mesh.indices.len() / 3;
    let start = Instant::now();
    let dag = ackee_geometry::build(&[Part { mesh, material: 0 }]).expect("a DAG");
    let asset = scratch.join("sphere.ackgeo").to_string_lossy().into_owned();
    std::fs::write(&asset, ackee_geometry::encode(&dag)).unwrap();
    for (index, page) in dag.pages.iter().enumerate() {
        std::fs::write(
            ackee_geometry::page_name(&asset, index as u32),
            ackee_geometry::encode_page(page),
        )
        .unwrap();
    }
    let header = ackee_geometry::decode(&std::fs::read(&asset).unwrap()).expect("a header");
    println!(
        "sphere: {triangles} triangles, {} clusters in {} levels and {} pages, cooked in {:.1} s",
        header.clusters.len(),
        header.levels,
        header.pages.len(),
        start.elapsed().as_secs_f64()
    );
    renderer
        .upload_virtual_mesh(&asset, &header, Vec::new(), None)
        .expect("a GPU-driven renderer")
}

/// How the small bin is drawn: by the hardware, or by the compute rasterizer with these atomics.
type Small = Option<SoftwareAtomics>;

/// What one raster measured.
struct Measured {
    raster: VirtualRasterPath,
    small: Small,
    frame: Duration,
    passes: Vec<(String, Duration)>,
    clusters: u32,
    shadow_clusters: u32,
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// A time as both a frame time and a frame rate, as `docs/perf.md` reports them.
fn both(duration: Duration) -> String {
    let ms = ms(duration);
    format!("{ms:.3} ms ({:.0} fps)", 1000.0 / ms.max(1e-6))
}

fn measure(
    renderer: &mut Renderer,
    world: &World,
    raster: VirtualRasterPath,
    small: Small,
    options: &Options,
) -> Measured {
    renderer.set_virtual_geometry(VirtualSettings {
        raster,
        software_raster: small.is_some(),
        ..renderer.virtual_geometry_settings()
    });
    renderer.set_virtual_software_atomics(small.unwrap_or_default());
    // A pipeline that failed to build draws nothing and times as fast as anything: a validation
    // error anywhere in the measurement fails it rather than printing a number.
    let scope = renderer
        .device()
        .push_error_scope(wgpu::ErrorFilter::Validation);
    let frame = |renderer: &mut Renderer| {
        let start = Instant::now();
        renderer.render_world(world).expect("the frame renders");
        renderer
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        start.elapsed()
    };
    // Warm-up: the streamer catches up and the cut settles.
    for _ in 0..options.warmup {
        frame(renderer);
        renderer.finish_virtual_streaming();
    }
    profile::set_capacity(options.frames + 8);
    // The frames of the measurement before this one are not this one's.
    profile::clear();
    profile::set_enabled(true);
    let mut times = Vec::with_capacity(options.frames);
    for index in 0..options.frames {
        profile::begin_frame(index as u64);
        times.push(frame(renderer));
        profile::end_frame();
    }
    // The GPU timings land a few frames late.
    for _ in 0..4 {
        frame(renderer);
    }
    profile::set_enabled(false);
    if let Some(error) = pollster::block_on(scope.pop()) {
        panic!("{raster:?} raised a validation error: {error}");
    }
    let stats = renderer.stats();
    assert_eq!(
        stats.vg_raster_mesh,
        raster != VirtualRasterPath::Vertex && renderer.caps().mesh_shaders,
        "{raster:?} drew through the raster it asked for"
    );
    let mut passes: Vec<(String, Duration, u32)> = Vec::new();
    for record in profile::frames() {
        for scope in record
            .scopes
            .iter()
            .filter(|s| s.thread == profile::GPU_THREAD)
        {
            match passes.iter_mut().find(|(name, ..)| *name == scope.name) {
                Some((_, total, count)) => {
                    *total += scope.duration;
                    *count += 1;
                }
                None => passes.push((scope.name.to_string(), scope.duration, 1)),
            }
        }
    }
    times.sort();
    Measured {
        raster,
        small,
        frame: times[times.len() / 2],
        passes: passes
            .into_iter()
            .map(|(name, total, count)| (name, total / count))
            .collect(),
        clusters: stats.vg_clusters,
        shadow_clusters: stats.vg_shadow_clusters,
    }
}

fn main() {
    let options = options();
    let mut renderer = pollster::block_on(Renderer::headless(options.width, options.height))
        .expect("a GPU adapter");
    // No anti-aliasing, no ambient occlusion: the frame is the raster, the resolve and the
    // cascades, so what changes between the rasters is not lost in the rest.
    renderer.set_post_settings(PostSettings {
        ambient_occlusion: None,
        bloom_intensity: 0.0,
        ..Default::default()
    });
    renderer.set_shadow_settings(ackee_render::shadows::ShadowSettings {
        cascades: 4,
        ..Default::default()
    });
    let asset = statue(&mut renderer, options.rings);
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.78, 0.74, 0.68, 1.0],
        roughness: 0.55,
        ..Default::default()
    });
    let mut world = World::new();
    // The near grid: a sphere every three metres, in front of the camera.
    for x in 0..options.near {
        for z in 0..options.near {
            world.spawn_bundle((
                Transform::from_xyz(
                    (x as f32 - options.near as f32 / 2.0) * 3.0,
                    1.0,
                    -4.0 - z as f32 * 3.0,
                ),
                VirtualMeshRenderer { asset, material },
            ));
        }
    }
    // The far field: a sphere every four metres, from 150 m out.
    for x in 0..options.far {
        for z in 0..options.far {
            world.spawn_bundle((
                Transform::from_xyz(
                    (x as f32 - options.far as f32 / 2.0) * 4.0,
                    1.0,
                    -150.0 - z as f32 * 4.0,
                ),
                VirtualMeshRenderer { asset, material },
            ));
        }
    }
    world.spawn_bundle((
        Transform::from_xyz(0.0, 3.0, 2.0).looking_at(Vec3::new(0.0, 0.0, -40.0), Vec3::Y),
        Camera {
            far: 600.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_at(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
        DirectionalLight::default(),
    ));

    let info = renderer.info();
    let mesh_shaders = renderer.caps().mesh_shaders;
    println!(
        "{} ({}), {}x{}, {} spheres near and {} far, mesh shaders: {mesh_shaders}",
        info.adapter_name,
        info.backend,
        options.width,
        options.height,
        options.near * options.near,
        options.far * options.far,
    );
    let mut rasters = vec![VirtualRasterPath::Vertex];
    if mesh_shaders {
        rasters.push(VirtualRasterPath::Mesh);
        if !options.software {
            rasters.push(VirtualRasterPath::MeshAmplified);
        }
    }
    let smalls: Vec<Small> = match options.software {
        false => vec![None],
        true => {
            let mut smalls = vec![None, Some(SoftwareAtomics::Narrow)];
            if renderer.caps().wide_atomics {
                smalls.push(Some(SoftwareAtomics::Auto));
            }
            smalls
        }
    };
    // Twice round, so a raster measured first is not the one that paid for a cold GPU.
    let mut results: Vec<Measured> = Vec::new();
    for round in 0..2 {
        for &raster in &rasters {
            for &small in &smalls {
                let measured = measure(&mut renderer, &world, raster, small, &options);
                if round == 1 {
                    results.push(measured);
                }
            }
        }
    }
    let wanted = [
        "GPU virtual raster",
        "GPU virtual software",
        "GPU virtual merge",
        "GPU shadow cascades",
        "GPU virtual resolve",
    ];
    for measured in &results {
        let small = match measured.small {
            None => "small bin by the hardware".to_owned(),
            Some(SoftwareAtomics::Narrow) => "small bin in compute, two 32-bit passes".to_owned(),
            Some(SoftwareAtomics::Auto) => "small bin in compute, one 64-bit pass".to_owned(),
        };
        println!(
            "{:?}, {small}: frame (median) {}; {} clusters, {} in the cascades",
            measured.raster,
            both(measured.frame),
            measured.clusters,
            measured.shadow_clusters
        );
        let mut both_passes = Duration::ZERO;
        let mut camera = Duration::ZERO;
        for name in wanted {
            if let Some((_, time)) = measured.passes.iter().find(|(n, _)| n == name) {
                println!("  {name:<20} {}", both(*time));
                if name != "GPU virtual resolve" {
                    both_passes += *time;
                }
                if name != "GPU virtual resolve" && name != "GPU shadow cascades" {
                    camera += *time;
                }
            }
        }
        println!("  {:<20} {}", "raster + cascades", both(both_passes));
        println!("  {:<20} {}", "camera's raster", both(camera));
        if std::env::var_os("ACKEE_BENCH_ALL_PASSES").is_some() {
            for (name, time) in &measured.passes {
                println!("    {name:<30} {}", both(*time));
            }
        }
        let total: Duration = measured.passes.iter().map(|(_, time)| *time).sum();
        println!("  {:<20} {}", "GPU total", both(total));
    }
}
