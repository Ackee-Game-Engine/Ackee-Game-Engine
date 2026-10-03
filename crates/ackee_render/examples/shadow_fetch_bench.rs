//! Whether the meshlet shadow pass is bound by fetching the arena's 56-byte vertex (Phase 33d).
//!
//! A field of distinct dense meshes -- each its own vertices in the arena, so the cascades fetch
//! far more than a GPU's caches hold, as a forest's unique trees and rocks do -- under a sun
//! drawing four cascades through the GPU-driven meshlet path, and a camera looking down on it.
//! The renderer is headless and waits for the GPU after every frame; the camera stands still, so
//! every frame draws the same meshlets. `--masked` gives every mesh a masked material, whose
//! shadow reads the UVs and the base colour's alpha as well as the position.
//!
//! The cascades' GPU time is what to read (`GPU shadow cascades`), printed as frame time and
//! frame rate. Phase 33d ran it as the arena is and with `ACKEE_SHADOW_STREAM=on`, which keeps
//! the positions and UVs again in a stream of eight floats a vertex and has the shadow pass fetch
//! from that instead: if the pass were bound by the fetch, the stream would be faster. It was 6%
//! faster here and 2-3% on the Veilwood, for 32 more bytes a vertex, so the stream was not kept
//! (`docs/perf.md`, *Shadow vertex fetch*); it is on the branch `scratch/33d-shadow-stream` for
//! a later measurement, and this bench stays to measure the cascades.
//!
//! ```text
//! cargo run -p ackee_render --example shadow_fetch_bench -- [--meshes 96] [--rings 128]
//!     [--resolution 2048] [--masked] [--warmup 30] [--frames 200]
//! ```

use std::time::{Duration, Instant};

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_core::profile;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MaterialTemplate, MeshRenderer, PostSettings, Renderer,
};
use ackee_scene::Transform;

struct Options {
    meshes: usize,
    rings: u32,
    resolution: u32,
    masked: bool,
    warmup: usize,
    frames: usize,
}

fn options() -> Options {
    let mut options = Options {
        meshes: 96,
        rings: 128,
        resolution: 2048,
        masked: false,
        warmup: 30,
        frames: 200,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || {
            args.next()
                .and_then(|value| value.parse::<usize>().ok())
                .expect("a number")
        };
        match arg.as_str() {
            "--meshes" => options.meshes = number(),
            "--rings" => options.rings = number() as u32,
            "--resolution" => options.resolution = number() as u32,
            "--masked" => options.masked = true,
            "--warmup" => options.warmup = number(),
            "--frames" => options.frames = number(),
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

fn both(duration: Duration) -> String {
    let ms = duration.as_secs_f64() * 1000.0;
    format!("{ms:.3} ms ({:.0} fps)", 1000.0 / ms.max(1e-6))
}

fn main() {
    let options = options();
    let mut renderer = pollster::block_on(Renderer::headless(1920, 1080)).expect("a GPU adapter");
    renderer.set_post_settings(PostSettings {
        ambient_occlusion: None,
        bloom_intensity: 0.0,
        ..Default::default()
    });
    renderer.set_shadow_settings(ackee_render::shadows::ShadowSettings {
        cascades: 4,
        resolution: options.resolution,
        distance: 120.0,
        ..Default::default()
    });
    // A texture whose alpha cuts every other texel, for the masked run.
    let size = 64;
    let mut rgba8 = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let alpha = if (x / 4 + y / 4) % 2 == 0 { 255 } else { 0 };
            rgba8.extend_from_slice(&[200, 180, 160, alpha]);
        }
    }
    let texture = renderer.upload_texture(&ImageData {
        width: size as u32,
        height: size as u32,
        rgba8,
    });
    let material = renderer.create_material(MaterialDesc {
        template: match options.masked {
            true => MaterialTemplate::Masked,
            false => MaterialTemplate::Lit,
        },
        base_color_texture: options.masked.then(|| texture.into()),
        base_color: [0.78, 0.74, 0.68, 1.0],
        ..Default::default()
    });
    // Distinct meshes, none an instance of another: each its own run of arena vertices.
    let started = Instant::now();
    let mut vertices = 0usize;
    let meshes: Vec<_> = (0..options.meshes)
        .map(|i| {
            let mesh = MeshData::sphere(1.0 + i as f32 * 1e-3, options.rings * 2, options.rings);
            vertices += mesh.vertex_count();
            renderer.upload_mesh(&mesh)
        })
        .collect();
    let mut world = World::new();
    let columns = (options.meshes as f32).sqrt().ceil() as usize;
    for (i, &mesh) in meshes.iter().enumerate() {
        let (x, z) = ((i % columns) as f32, (i / columns) as f32);
        world.spawn_bundle((
            Transform::from_xyz(
                (x - columns as f32 / 2.0) * 3.0,
                1.0,
                -(z - columns as f32 / 2.0) * 3.0,
            ),
            MeshRenderer { mesh, material },
        ));
    }
    world.spawn_bundle((
        Transform::from_xyz(0.0, 25.0, 25.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            far: 300.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_at(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
        DirectionalLight::default(),
    ));
    let info = renderer.info();
    println!(
        "{} ({}), {} distinct meshes, {} vertices ({:.0} MiB of arena vertices), {} cascades at \
         {}, masked: {}, shadow stream: {}, uploaded in {:.1} s",
        info.adapter_name,
        info.backend,
        options.meshes,
        vertices,
        (vertices * 56) as f64 / (1024.0 * 1024.0),
        4,
        options.resolution,
        options.masked,
        std::env::var("ACKEE_SHADOW_STREAM").unwrap_or_else(|_| "off".into()),
        started.elapsed().as_secs_f64(),
    );
    assert!(
        renderer.gpu_driven(),
        "the meshlet path is what is measured"
    );

    let frame = |renderer: &mut Renderer| {
        let start = Instant::now();
        renderer.render_world(&world).expect("the frame renders");
        renderer
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        start.elapsed()
    };
    for _ in 0..options.warmup {
        frame(&mut renderer);
    }
    profile::set_capacity(options.frames + 8);
    profile::set_enabled(true);
    let mut times = Vec::with_capacity(options.frames);
    for index in 0..options.frames {
        profile::begin_frame(index as u64);
        times.push(frame(&mut renderer));
        profile::end_frame();
    }
    for _ in 0..4 {
        frame(&mut renderer);
    }
    profile::set_enabled(false);
    // Each GPU pass's median over the timed frames.
    let mut passes: Vec<(String, Vec<Duration>)> = Vec::new();
    for record in profile::frames() {
        for scope in record
            .scopes
            .iter()
            .filter(|s| s.thread == profile::GPU_THREAD)
        {
            match passes.iter_mut().find(|(name, _)| *name == scope.name) {
                Some((_, times)) => times.push(scope.duration),
                None => passes.push((scope.name.to_string(), vec![scope.duration])),
            }
        }
    }
    times.sort();
    let stats = renderer.stats();
    println!(
        "frame (median) {}; {} meshlets in the frame, {} shadow casters",
        both(times[times.len() / 2]),
        stats.meshlets,
        stats.shadow_casters,
    );
    let mut total = Duration::ZERO;
    for (name, mut times) in passes {
        times.sort();
        let median = times[times.len() / 2];
        total += median;
        println!("  {name:<32} {}", both(median));
    }
    println!("  {:<32} {}", "GPU total", both(total));
}
