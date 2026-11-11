//! The deferred pipeline's night-city stand-in (Phase 72 D8, ADR 0069), for `docs/perf.md`.
//!
//! A generated city at night: eight by eight blocks, each of four multi-storey buildings whose
//! facades carry lit windows (an emissive map), streets between them, and `--lights` seeded
//! point and spot lights along the streets and against the facades, most of them in view.
//! Renders it headless in forward, in deferred, or both one after the other on one renderer,
//! with shadows, ambient occlusion and TAA, waiting for the GPU after every frame, and prints
//! the frame times and each GPU pass's mean time: the comparison D8 asks for is deferred's
//! G-buffer, surface (decal) and lighting passes against forward's forward pass.
//!
//! ```text
//! cargo run --release -p ackee_render --example night_city -- [--lights 2000] [--width 1920]
//!     [--height 1080] [--frames 300] [--warmup 60] [--pipeline forward|deferred|both]
//!     [--decals 256] [--depth-reuse] [--screenshot prefix]
//! ```
//!
//! `--depth-reuse` has the forward pass test against the pre-pass's depth (`depth_reuse`), the
//! fairest forward to hold deferred against; `--screenshot` writes each pipeline's last frame to
//! `<prefix>_<pipeline>.png` and prints the SSIM and mean error between them.

use std::time::{Duration, Instant};

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_render::decals::DecalDesc;
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, Decal, DirectionalLight, MaterialDesc, MeshRenderer,
    PointLight, PostSettings, RenderPipeline, Renderer, SpotLight,
};
use ackee_scene::Transform;

struct Options {
    lights: usize,
    decals: usize,
    width: u32,
    height: u32,
    frames: usize,
    warmup: usize,
    pipelines: Vec<RenderPipeline>,
    depth_reuse: bool,
    screenshot: Option<String>,
}

fn options() -> Options {
    let mut options = Options {
        lights: 2000,
        decals: 256,
        width: 1920,
        height: 1080,
        frames: 300,
        warmup: 60,
        pipelines: vec![RenderPipeline::Forward, RenderPipeline::Deferred],
        depth_reuse: false,
        screenshot: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| panic!("{arg} needs a value"));
        match arg.as_str() {
            "--lights" => options.lights = value().parse().expect("a number"),
            "--decals" => options.decals = value().parse().expect("a number"),
            "--width" => options.width = value().parse().expect("a number"),
            "--height" => options.height = value().parse().expect("a number"),
            "--frames" => options.frames = value().parse().expect("a number"),
            "--warmup" => options.warmup = value().parse().expect("a number"),
            "--depth-reuse" => options.depth_reuse = true,
            "--screenshot" => options.screenshot = Some(value()),
            "--pipeline" => {
                options.pipelines = match value().as_str() {
                    "both" => vec![RenderPipeline::Forward, RenderPipeline::Deferred],
                    name => vec![RenderPipeline::named(name).expect("forward, deferred or both")],
                }
            }
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// A small deterministic generator (xorshift), so the city is the same every run.
struct Random(u64);

impl Random {
    fn range(&mut self, min: f32, max: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        min + (max - min) * ((self.0 >> 40) as f32 / (1u64 << 24) as f32)
    }
}

/// A facade's windows: a grid of panes, about a third of them lit, on black.
fn windows(seed: u64) -> ImageData {
    let mut random = Random(seed | 1);
    let size = 128u32;
    let mut rgba8 = vec![0u8; (size * size * 4) as usize];
    let (columns, rows) = (8, 8);
    for row in 0..rows {
        for column in 0..columns {
            if random.range(0.0, 1.0) > 0.35 {
                continue;
            }
            let warm = random.range(0.6, 1.0);
            let colour = [255.0 * warm, 200.0 * warm, 120.0 * warm];
            let cell = size / columns;
            for y in row * cell + 3..(row + 1) * cell - 3 {
                for x in column * cell + 4..(column + 1) * cell - 4 {
                    let i = ((y * size + x) * 4) as usize;
                    rgba8[i] = colour[0] as u8;
                    rgba8[i + 1] = colour[1] as u8;
                    rgba8[i + 2] = colour[2] as u8;
                    rgba8[i + 3] = 255;
                }
            }
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

const BLOCKS: usize = 8;
const BLOCK: f32 = 24.0;
const STREET: f32 = 8.0;

fn city(renderer: &mut Renderer, lights: usize, decals: usize) -> World {
    let mut world = World::new();
    let span = BLOCKS as f32 * (BLOCK + STREET);
    world.spawn_bundle((
        Transform::from_xyz(-span * 0.1, 40.0, span * 0.55)
            .looking_at(Vec3::new(0.0, 0.0, -span * 0.15), Vec3::Y),
        Camera {
            far: 600.0,
            clear_color: [0.004, 0.006, 0.012, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.4), Vec3::Y),
        DirectionalLight {
            intensity: 0.02,
            ambient: [0.006, 0.007, 0.012],
            ..Default::default()
        },
    ));
    let ground = renderer.upload_mesh(&MeshData::plane(span * 1.4, 40.0));
    let asphalt = renderer.create_material(MaterialDesc {
        base_color: [0.18, 0.18, 0.2, 1.0],
        roughness: 0.6,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: ground,
            material: asphalt,
        },
    ));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let facades: Vec<_> = (0..6u64)
        .map(|seed| {
            let texture = renderer.upload_texture(&windows(seed * 7919 + 13));
            renderer.create_material(MaterialDesc {
                base_color: [
                    0.35 + 0.05 * seed as f32,
                    0.33,
                    0.3 + 0.03 * seed as f32,
                    1.0,
                ],
                roughness: 0.55,
                emissive: [4.0, 4.0, 4.0],
                emissive_texture: Some(texture.into()),
                ..Default::default()
            })
        })
        .collect();
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    let origin = -span * 0.5;
    for bx in 0..BLOCKS {
        for bz in 0..BLOCKS {
            let x0 = origin + bx as f32 * (BLOCK + STREET) + STREET * 0.5;
            let z0 = origin + bz as f32 * (BLOCK + STREET) + STREET * 0.5;
            for (qx, qz) in [(0.0, 0.0), (0.5, 0.0), (0.0, 0.5), (0.5, 0.5)] {
                let width = BLOCK * random.range(0.32, 0.46);
                let depth = BLOCK * random.range(0.32, 0.46);
                let height = random.range(9.0, 48.0);
                let material = facades[(random.range(0.0, 5.99)) as usize];
                world.spawn_bundle((
                    Transform::from_xyz(
                        x0 + BLOCK * qx + BLOCK * 0.25,
                        height * 0.5,
                        z0 + BLOCK * qz + BLOCK * 0.25,
                    )
                    .with_scale(Vec3::new(width, height, depth)),
                    MeshRenderer {
                        mesh: cube,
                        material,
                    },
                ));
            }
        }
    }
    // The lights: along the streets, low, and against the facades, all over the city.
    for i in 0..lights {
        let street = (random.range(0.0, BLOCKS as f32 + 0.99)) as usize;
        let along = random.range(origin, -origin);
        let across = origin + street as f32 * (BLOCK + STREET) + random.range(0.5, STREET - 0.5);
        let position = match i % 2 {
            0 => Vec3::new(along, random.range(0.5, 6.0), across),
            _ => Vec3::new(across, random.range(0.5, 6.0), along),
        };
        let color = [
            random.range(0.5, 1.0),
            random.range(0.35, 1.0),
            random.range(0.2, 0.9),
        ];
        let range = random.range(4.0, 9.0);
        if i % 4 == 0 {
            world.spawn_bundle((
                Transform {
                    translation: position,
                    rotation: Quat::from_rotation_x(-random.range(1.1, 1.5)),
                    ..Default::default()
                },
                SpotLight {
                    color,
                    intensity: random.range(300.0, 1500.0),
                    range,
                    inner_angle: 0.4,
                    outer_angle: 0.75,
                    ..Default::default()
                },
            ));
        } else {
            world.spawn_bundle((
                Transform::from_translation(position),
                PointLight {
                    color,
                    intensity: random.range(400.0, 2500.0),
                    range,
                    ..Default::default()
                },
            ));
        }
    }
    // Grime on the streets: what the decal pass applies.
    for _ in 0..decals {
        let size = random.range(1.5, 5.0);
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(
                    random.range(origin, -origin),
                    0.0,
                    random.range(origin, -origin),
                ),
                rotation: Quat::from_rotation_y(random.range(0.0, std::f32::consts::TAU))
                    * Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
                scale: Vec3::new(size, size, 1.0),
            },
            Decal {
                desc: DecalDesc {
                    base_color: [0.05, 0.05, 0.04, 0.7],
                    roughness: 0.2,
                    metallic: 0.0,
                    normal_strength: 0.0,
                    color_blend: 0.8,
                    surface_blend: 0.6,
                    angle_fade: 70.0,
                    edge_fade: 0.2,
                    image: None,
                },
            },
        ));
    }
    world
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn main() {
    let options = options();
    let mut renderer = pollster::block_on(Renderer::headless(options.width, options.height))
        .expect("a GPU adapter");
    renderer.set_post_settings(PostSettings {
        exposure: ackee_render::Exposure::Manual(2.0),
        anti_aliasing: AntiAliasing::Taa,
        ambient_occlusion: Some(AmbientOcclusion::default()),
        ..Default::default()
    });
    renderer.set_depth_reuse(options.depth_reuse);
    let world = city(&mut renderer, options.lights, options.decals);
    let mut frames_drawn = Vec::new();
    let info = renderer.info();
    println!(
        "{} ({}), {:?} tier",
        info.adapter_name, info.backend, info.tier
    );
    for &pipeline in &options.pipelines {
        renderer.set_render_pipeline(Some(pipeline));
        let frame = |renderer: &mut Renderer| {
            let start = Instant::now();
            renderer.render_world(&world).expect("frame renders");
            renderer
                .device()
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("the GPU finishes the frame");
            start.elapsed()
        };
        for _ in 0..options.warmup {
            frame(&mut renderer);
        }
        ackee_core::profile::set_capacity(options.frames + 8);
        ackee_core::profile::set_enabled(true);
        let mut times: Vec<Duration> = (0..options.frames)
            .map(|i| {
                ackee_core::profile::begin_frame(i as u64);
                let time = frame(&mut renderer);
                ackee_core::profile::end_frame();
                time
            })
            .collect();
        ackee_core::profile::set_enabled(false);
        let stats = renderer.stats();
        if options.screenshot.is_some() {
            frames_drawn.push(renderer.read_pixels().expect("the frame reads back"));
        }
        times.sort();
        let mean = times.iter().sum::<Duration>() / times.len() as u32;
        println!();
        println!(
            "{} ({}): {}x{}, {} lights in the city, {} shading the frame, {} decals",
            pipeline.name(),
            stats.deferred.pipeline().name(),
            options.width,
            options.height,
            options.lights,
            stats.local_lights,
            options.decals,
        );
        if let Some(why) = stats.deferred.fallback {
            println!("  fell back to forward: {}", why.reason());
        }
        println!(
            "  {} frames: mean {:.2} ms ({:.0} fps), median {:.2} ms",
            times.len(),
            ms(mean),
            1000.0 / ms(mean),
            ms(times[times.len() / 2]),
        );
        let frames = ackee_core::profile::frames();
        let mut passes: Vec<(String, Duration, u32)> = Vec::new();
        for record in &frames {
            for scope in record
                .scopes
                .iter()
                .filter(|s| s.thread == ackee_core::profile::GPU_THREAD)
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
        if passes.is_empty() {
            println!("  no GPU pass timings: this device cannot write timestamps inside encoders");
            continue;
        }
        let mean_of = |name: &str| {
            passes
                .iter()
                .find(|(pass, ..)| pass.trim_start_matches("GPU ") == name)
                .map_or(0.0, |(_, total, count)| ms(*total / *count))
        };
        let opaque = match pipeline {
            RenderPipeline::Forward => mean_of("forward pass"),
            RenderPipeline::Deferred => {
                mean_of("g-buffer") + mean_of("deferred surface") + mean_of("deferred lighting")
            }
        };
        println!("  the opaque scene's passes: {opaque:.3} ms");
        passes.sort_by_key(|(_, total, count)| std::cmp::Reverse(*total / *count));
        for (name, total, count) in passes.iter().take(16) {
            println!("    {:<34} {:.3} ms", name, ms(*total / *count));
        }
    }
    if let Some(prefix) = &options.screenshot {
        for (pipeline, image) in options.pipelines.iter().zip(&frames_drawn) {
            image
                .save_png(format!("{prefix}_{}.png", pipeline.name()))
                .expect("the screenshot writes");
        }
        if let [forward, deferred] = frames_drawn.as_slice() {
            println!();
            println!(
                "deferred against forward: SSIM {:.4}, mean error {:.3} levels",
                ackee_render::testing::ssim(forward, deferred),
                ackee_render::testing::mean_error(forward, deferred),
            );
        }
    }
}
