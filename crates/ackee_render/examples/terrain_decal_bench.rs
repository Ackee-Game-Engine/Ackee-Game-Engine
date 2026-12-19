//! What decals over terrain cost the terrain's pass (Phase 35f).
//!
//! A 512 m hilly terrain fills a 1920 x 1080 headless frame, seen from a few metres over it under
//! a shadowed sun, with nothing else in the scene, so the forward pass is the terrain's. `--decals
//! N` lays N decals on a grid over the ground in front of the camera, each `--size` metres across
//! and projecting straight down; `--image` gives them a colour and a normal image, which is what
//! a track or a scorch mark has. The renderer waits for the GPU after every frame and the camera
//! stands still, so every frame draws the same thing.
//!
//! Every GPU pass's median is printed as frame time and frame rate. The terrain's is `GPU
//! forward`; the decals also cost the light cull, which bins them (`GPU light cull`).
//!
//! ```text
//! cargo run --release -p ackee_render --example terrain_decal_bench -- [--decals 0]
//!     [--size 4] [--image] [--warmup 60] [--frames 300]
//! ```

use std::time::{Duration, Instant};

use ackee_asset::ImageData;
use ackee_core::math::Vec3;
use ackee_core::profile;
use ackee_ecs::World;
use ackee_render::decals::DecalDesc;
use ackee_render::{
    Camera, Decal, DirectionalLight, PostSettings, Renderer, TerrainDesc, TerrainLayerLook,
    TerrainRenderer,
};
use ackee_scene::Transform;
use ackee_terrain::{TerrainAsset, TerrainLayer};

struct Options {
    decals: usize,
    size: f32,
    image: bool,
    warmup: usize,
    frames: usize,
}

fn options() -> Options {
    let mut options = Options {
        decals: 0,
        size: 4.0,
        image: false,
        warmup: 60,
        frames: 300,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().expect("a value");
        match arg.as_str() {
            "--decals" => options.decals = value().parse().expect("a number"),
            "--size" => options.size = value().parse().expect("a number"),
            "--image" => options.image = true,
            "--warmup" => options.warmup = value().parse().expect("a number"),
            "--frames" => options.frames = value().parse().expect("a number"),
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

fn both(duration: Duration) -> String {
    let ms = duration.as_secs_f64() * 1000.0;
    format!("{ms:.3} ms ({:.0} fps)", 1000.0 / ms.max(1e-6))
}

/// Rolling hills a few metres high, so the ground is not one flat plane.
fn hills(x: u32, z: u32) -> u16 {
    let (x, z) = (x as f32 * 0.03, z as f32 * 0.021);
    ((x.sin() * z.cos() * 0.5 + 0.5) * 3000.0 + (x * 3.1).cos() * 300.0 + 4000.0) as u16
}

fn main() {
    let options = options();
    let mut renderer = pollster::block_on(Renderer::headless(1920, 1080)).expect("a GPU adapter");
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        ..Default::default()
    });

    let asset = TerrainAsset::from_heights((4, 4), vec![TerrainLayer::new("ground")], hills);
    let height_scale = 100.0;
    let terrain = renderer.create_terrain(&TerrainDesc {
        tiles: asset.manifest.tiles,
        world_size: 512.0,
        height_scale,
        layers: vec![TerrainLayerLook {
            albedo: [0.45, 0.4, 0.33],
            roughness: 0.9,
            ..Default::default()
        }],
        height_blend: 0.2,
        macro_variation: 0.5,
        far_scale: 0.0,
        specular: 1.0,
        detail: 2.0,
        slots: 64,
    });
    for (x, z) in asset.manifest.tile_coords() {
        assert!(renderer.upload_terrain_tile(terrain, x, z, asset.tile(x, z)));
    }
    let ground_at = |x: f32, z: f32| {
        // The terrain is centred on the origin, 0.5 m a sample.
        let sample = |v: f32| ((v + 256.0) / 0.5).clamp(0.0, 1023.0) as u32;
        f32::from(hills(sample(x), sample(z))) / 65535.0 * height_scale
    };

    let mut world = World::new();
    let eye = Vec3::new(0.0, ground_at(0.0, 40.0) + 12.0, 40.0);
    world.spawn_bundle((
        Transform::from_translation(eye)
            .looking_at(Vec3::new(0.0, ground_at(0.0, 0.0), 0.0), Vec3::Y),
        Camera {
            far: 1500.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((Transform::default(), TerrainRenderer { terrain }));

    let image = options.image.then(|| {
        let size = 64u32;
        let mut albedo = Vec::new();
        let mut normal = Vec::new();
        for y in 0..size {
            for x in 0..size {
                let (u, v) = (x as f32 / 32.0 - 1.0, y as f32 / 32.0 - 1.0);
                let r = (u * u + v * v).sqrt();
                let alpha = ((1.0 - r) * 4.0).clamp(0.0, 1.0);
                albedo.extend_from_slice(&[40, 30, 25, (alpha * 255.0) as u8]);
                let tilt = |d: f32| ((d * 0.5 * alpha) * 127.0 + 128.0) as u8;
                normal.extend_from_slice(&[tilt(u), tilt(v), 230, 255]);
            }
        }
        let albedo = ImageData {
            width: size,
            height: size,
            rgba8: albedo,
        };
        let normal = ImageData {
            width: size,
            height: size,
            rgba8: normal,
        };
        renderer
            .decal_image(&albedo, Some(&normal))
            .expect("decals are the Full tier's")
    });
    // A square grid over the ground in front of the camera, a decal every `spacing` metres.
    let columns = (options.decals as f32).sqrt().ceil() as usize;
    let spacing = (60.0 / columns.max(1) as f32).max(options.size * 0.75);
    for i in 0..options.decals {
        let (column, row) = ((i % columns) as f32, (i / columns) as f32);
        let x = (column - (columns as f32 - 1.0) / 2.0) * spacing;
        let z = 30.0 - row * spacing;
        world.spawn_bundle((
            Transform::from_xyz(x, ground_at(x, z), z)
                .looking_to(Vec3::NEG_Y, Vec3::NEG_Z)
                .with_scale(Vec3::new(options.size / 2.0, options.size / 2.0, 3.0)),
            Decal {
                desc: DecalDesc {
                    base_color: [0.25, 0.2, 0.15, 1.0],
                    roughness: 0.3,
                    image,
                    ..Default::default()
                },
            },
        ));
    }
    let info = renderer.info();
    println!(
        "{} ({}), {} decals of {} m{}",
        info.adapter_name,
        info.backend,
        options.decals,
        options.size,
        if options.image { " with images" } else { "" },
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
    println!(
        "frame (median) {}; {} terrain nodes",
        both(times[times.len() / 2]),
        renderer.stats().terrain_nodes,
    );
    for (name, mut times) in passes {
        times.sort();
        println!("  {name:<32} {}", both(times[times.len() / 2]));
    }
}
