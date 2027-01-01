//! Frame times with many visible point and spot lights, for `docs/perf.md`.
//!
//! Renders a night scene headless (a floor, rows of boxes and `--lights` seeded lights, all in
//! view) with shadows, ambient occlusion and TAA, waiting for the GPU after every frame, and
//! prints the frame times.
//!
//! ```text
//! cargo run --release -p ackee_render --example many_lights -- [--lights 1000] [--width 1920]
//!     [--height 1080] [--frames 600] [--warmup 60] [--downlevel] [--shadowed 1000]
//! ```
//!
//! After `--warmup` frames it times `--frames`, and prints, beside the frame times, how many
//! lights got a shadow map and, where the device writes timestamps inside encoders, each GPU
//! pass's mean time.
//!
//! `--shadowed` turns shadows on for the first that many lights: Phase 56a's baseline, the
//! clustered path with shadow maps for every light that asks, against which a stochastic,
//! ray-traced direct-lighting pass would be measured (`docs/perf.md`, *Lights at scale*).
//!
//! `--town 4000` lays the lights along the streets of a town that many metres across instead, most
//! of them far off, and `--fade 20` leaves out those smaller on the screen than that many
//! thousandths (`light_fade`).
//!
//! `--downlevel` renders on the WebGL2-level tier, whose budget is 256 lights. `WGPU_BACKEND`
//! picks the backend (`vulkan`, `dx12`, `gl`).

use std::time::{Duration, Instant};

use ackee_asset::MeshData;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, DirectionalLight, MaterialDesc, MeshRenderer,
    PointLight, PostSettings, Renderer, SpotLight, Tier,
};
use ackee_scene::Transform;

struct Options {
    lights: usize,
    width: u32,
    height: u32,
    frames: usize,
    downlevel: bool,
    shadowed: usize,
    warmup: usize,
    town: f32,
    fade: f32,
}

fn options() -> Options {
    let mut options = Options {
        lights: 1000,
        width: 1920,
        height: 1080,
        frames: 600,
        downlevel: false,
        shadowed: 0,
        warmup: 60,
        town: 0.0,
        fade: 0.0,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || -> usize {
            args.next()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| panic!("{arg} needs a number"))
        };
        match arg.as_str() {
            "--lights" => options.lights = number(),
            "--width" => options.width = number() as u32,
            "--height" => options.height = number() as u32,
            "--frames" => options.frames = number(),
            "--downlevel" => options.downlevel = true,
            "--shadowed" => options.shadowed = number(),
            "--town" => options.town = number() as f32,
            "--fade" => options.fade = number() as f32 / 1000.0,
            "--warmup" => options.warmup = number(),
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// A small deterministic generator (xorshift), so the scene is the same every run.
struct Random(u64);

impl Random {
    fn range(&mut self, min: f32, max: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        min + (max - min) * ((self.0 >> 40) as f32 / (1u64 << 24) as f32)
    }
}

fn scene(renderer: &mut Renderer, count: usize, shadowed: usize) -> World {
    let floor = renderer.upload_mesh(&MeshData::plane(80.0, 1.0));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.6, 0.6, 1.0],
        roughness: 0.7,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 14.0, 30.0).looking_at(Vec3::new(0.0, 0.0, -6.0), Vec3::Y),
        Camera {
            far: 150.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.4), Vec3::Y),
        DirectionalLight {
            intensity: 0.03,
            ambient: [0.01, 0.01, 0.015],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material,
        },
    ));
    for row in 0..4 {
        for i in 0..16 {
            world.spawn_bundle((
                Transform::from_xyz(-30.0 + 4.0 * i as f32, 0.75, -24.0 + 10.0 * row as f32)
                    .with_scale(Vec3::new(1.5, 1.5, 1.5)),
                MeshRenderer {
                    mesh: cube,
                    material,
                },
            ));
        }
    }
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for i in 0..count {
        let position = Vec3::new(
            random.range(-26.0, 26.0),
            random.range(0.5, 4.0),
            random.range(-26.0, 12.0),
        );
        let color = [
            random.range(0.4, 1.0),
            random.range(0.3, 1.0),
            random.range(0.2, 1.0),
        ];
        let range = random.range(3.0, 7.0);
        if i % 5 == 0 {
            let tilt = Quat::from_rotation_x(-random.range(1.2, 1.5));
            world.spawn_bundle((
                Transform {
                    translation: position,
                    rotation: tilt,
                    ..Default::default()
                },
                SpotLight {
                    color,
                    intensity: random.range(200.0, 1200.0),
                    range,
                    inner_angle: 0.4,
                    outer_angle: 0.7,
                    shadows: i < shadowed,
                    ..Default::default()
                },
            ));
        } else {
            world.spawn_bundle((
                Transform::from_translation(position),
                PointLight {
                    color,
                    intensity: random.range(500.0, 3000.0),
                    range,
                    shadows: i < shadowed,
                    ..Default::default()
                },
            ));
        }
    }
    world
}

/// A town at night `size` metres across: lamps of a 14 m reach along its streets, seen from a
/// roof at one edge, so that most of the lamps are far off and small.
fn town(renderer: &mut Renderer, count: usize, size: f32) -> World {
    let floor = renderer.upload_mesh(&MeshData::plane(size * 1.2, 1.0));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.6, 0.6, 1.0],
        roughness: 0.7,
        ..Default::default()
    });
    let mut world = World::new();
    let edge = size * 0.5;
    world.spawn_bundle((
        Transform::from_xyz(0.0, 40.0, edge).looking_at(Vec3::new(0.0, 0.0, edge - 200.0), Vec3::Y),
        Camera {
            far: size * 1.5,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.4), Vec3::Y),
        DirectionalLight {
            intensity: 0.03,
            ambient: [0.01, 0.01, 0.015],
            ..Default::default()
        },
    ));
    let renders = |mesh| MeshRenderer { mesh, material };
    world.spawn_bundle((Transform::default(), renders(floor)));
    let across = (count as f32).sqrt().ceil().max(1.0) as usize;
    let apart = size / across as f32;
    for i in 0..count {
        let x = (i % across) as f32 * apart - edge;
        let z = (i / across) as f32 * apart - edge;
        world.spawn_bundle((
            Transform::from_xyz(x, 6.0, z),
            PointLight {
                color: [1.0, 0.8, 0.5],
                intensity: 4000.0,
                range: 14.0,
                ..Default::default()
            },
        ));
        if i % 16 == 0 {
            let block = Transform::from_xyz(x + apart * 0.5, 5.0, z + apart * 0.5)
                .with_scale(Vec3::new(8.0, 10.0, 8.0));
            world.spawn_bundle((block, renders(cube)));
        }
    }
    world
}

fn main() {
    let options = options();
    let mut renderer = pollster::block_on(Renderer::headless(options.width, options.height))
        .expect("a GPU adapter");
    if options.downlevel {
        renderer
            .set_tier(Tier::Downlevel)
            .expect("every GPU has the Downlevel tier");
    }
    renderer.set_post_settings(PostSettings {
        exposure: ackee_render::Exposure::Manual(1.5),
        anti_aliasing: AntiAliasing::Taa,
        ambient_occlusion: Some(AmbientOcclusion::default()),
        ..Default::default()
    });
    renderer.set_scalability(ackee_render::Scalability {
        light_fade: options.fade,
        ..Default::default()
    });
    let world = match options.town > 0.0 {
        true => town(&mut renderer, options.lights, options.town),
        false => scene(&mut renderer, options.lights, options.shadowed),
    };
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
    times.sort();
    let mean = times.iter().sum::<Duration>() / times.len() as u32;
    let percentile = |p: f64| times[((times.len() - 1) as f64 * p).round() as usize];
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let info = renderer.info();
    println!(
        "{} ({}), {:?} tier",
        info.adapter_name, info.backend, info.tier
    );
    println!(
        "{}x{}, {} lights in the scene, {} visible and shaded",
        options.width, options.height, options.lights, stats.local_lights
    );
    println!(
        "{} frames: mean {:.2} ms ({:.0} fps), median {:.2} ms, 99th percentile {:.2} ms, worst {:.2} ms",
        times.len(),
        ms(mean),
        1000.0 / ms(mean),
        ms(percentile(0.5)),
        ms(percentile(0.99)),
        ms(*times.last().unwrap()),
    );
    println!(
        "shadows: {} of {} shadowed lights drew a shadow map, {} cascades",
        stats.local_shadows, options.shadowed, stats.shadow_cascades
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
        println!("no GPU pass timings: this device cannot write timestamps inside encoders");
        return;
    }
    passes.sort_by_key(|(_, total, count)| std::cmp::Reverse(*total / *count));
    println!("GPU passes, mean over {} timed frames:", frames.len());
    for (name, total, count) in passes.iter().take(14) {
        println!("  {:<34} {:.3} ms", name, ms(*total / *count));
    }
}
