//! What RTX Mega Geometry costs and holds in a scene, for `docs/perf.md` (ADR 0063).
//!
//! The gallery's statues (`samples/gallery_assets/models/statue*.gltf`, cooked into cluster DAGs
//! here as `ackee cook` cooks them, with their proxies) stand in two rows down a hall over a
//! mirror floor, with ray-traced reflections on, and the camera walks the hall as the gallery's
//! curator does. The renderer is headless at `--width` × `--height` and waits for the GPU after
//! every frame. Prints:
//!
//! - **while streaming** (the first `--stream` frames, as the pages land): what each frame built
//!   (pages sized, CLAS, cluster BLAS) and the GPU time of the builds;
//! - **steady** (the next `--frames`, the camera still walking): the same, and the frame time;
//! - the memory the clusters hold, and every GPU pass's mean time, among them `build
//!   acceleration structures` (the ray scene's builds, raw encoder included) and `reflections`
//!   (the trace).
//!
//! `--off` switches RTX Mega Geometry off on the same device ([`Renderer::set_mega_geometry`]),
//! so the statues trace their proxies: the path every other GPU takes, to set the numbers
//! against.
//!
//! ```text
//! cargo run --release -p ackee_render --example mega_geometry_scene -- [--statues 16]
//!     [--width 1920] [--height 1080] [--stream 120] [--frames 300] [--off] [--still]
//! ```

use std::time::{Duration, Instant};

use ackee_core::math::{Quat, Vec3};
use ackee_core::profile;
use ackee_ecs::World;
use ackee_render::mega_geometry::MegaGeometryStats;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, PostSettings, Reflections, Renderer,
    VirtualMeshRenderer,
};
use ackee_scene::Transform;

struct Options {
    statues: usize,
    width: u32,
    height: u32,
    stream: usize,
    frames: usize,
    off: bool,
    still: bool,
}

fn options() -> Options {
    let mut options = Options {
        statues: 16,
        width: 1920,
        height: 1080,
        stream: 120,
        frames: 300,
        off: false,
        still: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || {
            args.next()
                .and_then(|value| value.parse::<usize>().ok())
                .expect("a number")
        };
        match arg.as_str() {
            "--statues" => options.statues = number(),
            "--width" => options.width = number() as u32,
            "--height" => options.height = number() as u32,
            "--stream" => options.stream = number(),
            "--frames" => options.frames = number(),
            "--off" => options.off = true,
            "--still" => options.still = true,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// The gallery's statues, cooked into DAGs and uploaded with their proxies.
fn statues(renderer: &mut Renderer) -> Vec<ackee_core::Handle<ackee_render::VirtualMesh>> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = root.join("target/ackee-test-scratch/mega_geometry_scene");
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let mut assets = Vec::new();
    for index in 0..5 {
        let path = root.join(format!("samples/gallery_assets/models/statue{index}.gltf"));
        let model = ackee_asset::load_gltf(&path).expect("the gallery's statue loads");
        let dag = ackee_asset::virtual_geometry::build(&model).expect("a DAG");
        let proxy = ackee_asset::virtual_geometry::proxy(&model, &dag);
        let asset = scratch
            .join(format!("statue{index}.ackgeo"))
            .to_string_lossy()
            .into_owned();
        std::fs::write(&asset, ackee_geometry::encode(&dag)).unwrap();
        for (page_index, page) in dag.pages.iter().enumerate() {
            std::fs::write(
                ackee_geometry::page_name(&asset, page_index as u32),
                ackee_geometry::encode_page(page),
            )
            .unwrap();
        }
        let header = ackee_geometry::decode(&std::fs::read(&asset).unwrap()).expect("a header");
        let proxy = renderer.upload_mesh(&proxy.primitives[0].mesh);
        // What a triangle BLAS of the proxy (what rays hit everywhere else) and of the whole
        // mesh take, built as the ray scene builds one.
        let blas_bytes = |mesh: &ackee_geometry::Mesh| {
            ackee_render::mega_geometry::trace_triangles(
                renderer.device(),
                renderer.queue(),
                mesh,
                &[],
                ackee_render::mega_geometry::TopLevel::Tlas,
            )
            .map_or(0, |report| report.blas_bytes)
        };
        let proxy_mesh = dag.cut_mesh(ackee_geometry::PROXY_ERROR);
        let full_mesh = dag.cut_mesh(0.0);
        println!(
            "statue{index}: {} triangles, {} clusters in {} levels and {} pages, proxy {} \
             triangles; triangle BLAS {:.2} MiB proxy, {:.2} MiB whole",
            header.source_triangles,
            header.clusters.len(),
            header.levels,
            header.pages.len(),
            proxy_mesh.triangle_count(),
            blas_bytes(&proxy_mesh) as f64 / (1024.0 * 1024.0),
            blas_bytes(&full_mesh) as f64 / (1024.0 * 1024.0),
        );
        assets.push(
            renderer
                .upload_virtual_mesh(&asset, &header, Vec::new(), Some(proxy))
                .expect("a GPU-driven renderer"),
        );
    }
    assets
}

fn quad(size: f32) -> ackee_asset::MeshData {
    let mut mesh = ackee_asset::MeshData {
        positions: vec![
            [-size, 0.0, -size],
            [size, 0.0, -size],
            [size, 0.0, size],
            [-size, 0.0, size],
        ],
        normals: vec![[0.0, 1.0, 0.0]; 4],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        indices: vec![0, 2, 1, 0, 3, 2],
        ..Default::default()
    };
    mesh.build_meshlets();
    mesh
}

/// Where the camera is at `frame`: walking down the middle of the hall and back.
fn camera_at(frame: usize, still: bool) -> Transform {
    let phase = if still { 0.0 } else { frame as f32 * 0.01 };
    let z = -30.0 + 15.0 * (1.0 - phase.cos());
    let eye = Vec3::new(-1.2, 1.7, z);
    Transform::from_translation(eye).looking_at(eye + Vec3::new(0.3, -0.15, 1.0), Vec3::Y)
}

#[derive(Default)]
struct Totals {
    frames: u32,
    sized: u32,
    pages: u32,
    clas: u32,
    blas: u32,
    clas_us: Vec<u32>,
    blas_us: Vec<u32>,
    tlas_us: Vec<u32>,
}

impl Totals {
    fn add(&mut self, stats: &MegaGeometryStats) {
        self.frames += 1;
        self.sized += stats.pages_sized_now;
        self.pages += stats.pages_built_now;
        self.clas += stats.clas_built_now;
        self.blas += stats.blas_built_now;
        self.clas_us.push(stats.clas_us);
        self.blas_us.push(stats.blas_us);
        self.tlas_us.push(stats.tlas_us);
    }

    fn print(&self, what: &str) {
        let summary = |values: &[u32]| {
            let mut sorted = values.to_vec();
            sorted.sort_unstable();
            let mean =
                sorted.iter().map(|&v| f64::from(v)).sum::<f64>() / sorted.len().max(1) as f64;
            let max = sorted.last().copied().unwrap_or(0);
            let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0);
            format!(
                "mean {:.3} ms, median {:.3} ms, max {:.3} ms",
                mean / 1000.0,
                f64::from(median) / 1000.0,
                f64::from(max) / 1000.0
            )
        };
        println!(
            "{what}: {} frames; {} pages sized, {} pages' CLAS built ({} CLAS), {} cluster BLAS \
             built",
            self.frames, self.sized, self.pages, self.clas, self.blas
        );
        println!("  CLAS (sizing + builds): {}", summary(&self.clas_us));
        println!("  cluster BLAS:           {}", summary(&self.blas_us));
        println!("  TLAS:                   {}", summary(&self.tlas_us));
    }
}

fn main() {
    let options = options();
    ackee_render::mega_geometry::allow_mega_geometry(true);
    let mut renderer = pollster::block_on(Renderer::headless(options.width, options.height))
        .expect("a GPU adapter");
    let available = renderer.caps().mega_geometry;
    renderer.set_mega_geometry(!options.off);
    renderer.set_post_settings(PostSettings {
        reflections: Some(Reflections::default()),
        ..Default::default()
    });
    let assets = statues(&mut renderer);
    let stone = renderer.create_material(MaterialDesc {
        base_color: [0.78, 0.74, 0.68, 1.0],
        roughness: 0.55,
        ..Default::default()
    });
    let mirror = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.9, 0.9, 1.0],
        metallic: 1.0,
        roughness: 0.04,
        ..Default::default()
    });
    let floor = renderer.upload_mesh(&quad(40.0));
    let mut world = World::new();
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: mirror,
        },
    ));
    for index in 0..options.statues {
        let row = index / 2;
        let side = if index % 2 == 0 { -1.0 } else { 1.0 };
        world.spawn_bundle((
            Transform {
                rotation: Quat::from_rotation_y(index as f32 * 0.7),
                ..Transform::from_translation(Vec3::new(side * 3.2, 0.0, -28.0 + row as f32 * 4.0))
            },
            VirtualMeshRenderer {
                asset: assets[index % assets.len()],
                material: stone,
            },
        ));
    }
    let camera = world.spawn_bundle((camera_at(0, options.still), Camera::default()));
    world.spawn_bundle((
        Transform::default().looking_at(Vec3::new(-0.5, -1.0, -0.4), Vec3::Y),
        DirectionalLight::default(),
    ));

    let mut frame_index = 0usize;
    let mut frame = |renderer: &mut Renderer, world: &mut World| {
        *world.get_mut::<Transform>(camera).unwrap() = camera_at(frame_index, options.still);
        frame_index += 1;
        let start = Instant::now();
        renderer.render_world(world).expect("frame renders");
        renderer
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        (start.elapsed(), renderer.stats().mega_geometry)
    };

    // While streaming: from the first frame, as the pages land.
    profile::set_capacity(options.stream + options.frames + 16);
    profile::set_enabled(true);
    let mut streaming = Totals::default();
    for index in 0..options.stream {
        profile::begin_frame(index as u64);
        let (_, stats) = frame(&mut renderer, &mut world);
        streaming.add(&stats);
        profile::end_frame();
    }
    let streamed_frames = profile::frames();
    profile::set_enabled(false);
    // Steady: the camera still walking, the pages caught up.
    profile::set_capacity(options.frames + 8);
    profile::set_enabled(true);
    let mut steady = Totals::default();
    let mut times: Vec<Duration> = Vec::with_capacity(options.frames);
    for index in 0..options.frames {
        profile::begin_frame((options.stream + index) as u64);
        let (time, stats) = frame(&mut renderer, &mut world);
        times.push(time);
        steady.add(&stats);
        profile::end_frame();
    }
    for _ in 0..4 {
        frame(&mut renderer, &mut world);
    }
    profile::set_enabled(false);

    let info = renderer.info();
    let stats = renderer.stats();
    println!(
        "{} ({}), {}x{}, {} statues, RTX Mega Geometry {} (available: {available}), camera {}",
        info.adapter_name,
        info.backend,
        options.width,
        options.height,
        options.statues,
        if options.off { "off" } else { "on" },
        if options.still { "still" } else { "walking" },
    );
    streaming.print("while streaming");
    steady.print("steady");
    let mg = stats.mega_geometry;
    let mib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
    println!(
        "held: {} clustered models ({} proxies), {} clusters / {} triangles traced; {} pages \
         built, {} waiting; {} CLAS {:.2} MiB (pool {:.1} MiB); {} cluster BLAS {:.2} MiB (pool \
         {:.1} MiB); scratch {:.2} MiB; TLAS {} instances; ray instances {}, BLAS builds {}",
        mg.clustered_instances,
        mg.proxy_instances,
        mg.traced_clusters,
        mg.traced_triangles,
        mg.pages_built,
        mg.pages_waiting,
        mg.clas,
        mib(mg.clas_bytes),
        mib(mg.clas_pool_bytes),
        mg.blas,
        mib(mg.blas_bytes),
        mib(mg.blas_pool_bytes),
        mib(mg.scratch_bytes),
        mg.tlas_instances,
        stats.ray_instances,
        stats.blas_builds,
    );
    println!(
        "virtual geometry: {} pages resident, {} clusters drawn",
        stats.vg_pages_resident, stats.vg_clusters
    );
    times.sort();
    let mean = times.iter().sum::<Duration>() / times.len().max(1) as u32;
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "frame (steady): mean {:.2} ms, median {:.2} ms, 95th {:.2} ms",
        ms(mean),
        ms(times[times.len() / 2]),
        ms(times[(times.len() - 1) * 95 / 100]),
    );
    for (what, frames) in [
        ("while streaming", streamed_frames),
        ("steady", profile::frames()),
    ] {
        let mut passes: Vec<(String, Duration, u32)> = Vec::new();
        for record in &frames {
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
        passes.sort_by_key(|(_, total, count)| std::cmp::Reverse(*total / *count));
        println!("GPU passes {what}, mean over {} frames:", frames.len());
        for (name, total, count) in passes.iter().take(14) {
            println!("  {:<34} {:.3} ms", name, ms(*total / *count));
        }
        // The CPU side of the ray scene's preparation, per frame it ran in.
        let mut cpu: Vec<(String, Duration, u32)> = Vec::new();
        for record in &frames {
            for scope in record.scopes.iter().filter(|s| {
                s.thread != profile::GPU_THREAD
                    && (s.name.starts_with("mega geometry") || s.name.starts_with("render"))
            }) {
                match cpu.iter_mut().find(|(name, ..)| *name == scope.name) {
                    Some((_, total, count)) => {
                        *total += scope.duration;
                        *count += 1;
                    }
                    None => cpu.push((scope.name.to_string(), scope.duration, 1)),
                }
            }
        }
        for (name, total, count) in &cpu {
            println!(
                "  CPU {:<30} {:.3} ms ({} frames)",
                name,
                ms(*total / *count),
                count
            );
        }
    }
}
