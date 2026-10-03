//! What texture streaming saves and costs, for `docs/perf.md` (Phase 28i, ADR 0068).
//!
//! Renders a field of `--tiles` lit materials headless, each with its own base colour (BC7),
//! normal (BC5) and metallic-roughness (BC7) map of `--size`² -- far more texture data than the
//! budget -- seen from a low camera looking across it, so the near tiles want their finest levels
//! and the far ones their tails. It draws the scene three ways with the same frames:
//!
//! - **whole**: no budget (`texture_budget_mb` 0), every level resident, the shaders without
//!   feedback -- the renderer as it was;
//! - **streamed, settled**: a budget of `--budget` MiB, streaming as a game on the wall clock
//!   does (nothing waited for), run until it settles; then timed with the camera still, which is what the feedback pass costs once
//!   nothing is moving;
//! - **streamed, moving**: the camera flying across the field, which is what reads and swaps cost.
//!
//! For each it prints what the textures take on the GPU, the frame time (the median and the
//! 99th percentile, ms and fps, waiting for the GPU after every frame) and what streaming did.
//!
//! ```text
//! cargo run --release -p ackee_render --example texture_streaming_bench -- [--tiles 128]
//!     [--size 1024] [--budget 96] [--width 1920] [--height 1080] [--frames 300]
//! ```
//!
//! `WGPU_BACKEND` picks the backend (`vulkan`, `dx12`).

use std::time::{Duration, Instant};

use ackee_asset::{CookedTexture, MeshData, StreamedTexture, TextureData, TextureEncoding};
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, ColorSpace, DirectionalLight, MaterialDesc,
    MeshRenderer, PostSettings, Renderer, Scalability, TextureOptions,
};
use ackee_scene::Transform;

struct Options {
    tiles: u32,
    size: u32,
    budget: u32,
    width: u32,
    height: u32,
    frames: usize,
}

fn options() -> Options {
    let mut options = Options {
        tiles: 128,
        size: 1024,
        budget: 96,
        width: 1920,
        height: 1080,
        frames: 300,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || -> u32 {
            args.next()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| panic!("{arg} needs a number"))
        };
        match arg.as_str() {
            "--tiles" => options.tiles = number(),
            "--size" => options.size = number().next_power_of_two(),
            "--budget" => options.budget = number(),
            "--width" => options.width = number(),
            "--height" => options.height = number(),
            "--frames" => options.frames = number() as usize,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// A BC7 block of one colour (mode 6, equal endpoints, every index zero).
fn bc7_solid([r, g, b, a]: [u8; 4]) -> [u8; 16] {
    let mut bits = 0u128;
    let mut at = 0;
    let mut put = |value: u128, width: u32| {
        bits |= value << at;
        at += width;
    };
    put(1 << 6, 7);
    for channel in [r, g, b, a] {
        put(u128::from(channel >> 1), 7);
        put(u128::from(channel >> 1), 7);
    }
    put(1, 1);
    put(1, 1);
    bits.to_le_bytes()
}

/// A BC5 block of one value per channel (both BC4 halves solid).
fn bc5_solid(r: u8, g: u8) -> [u8; 16] {
    let mut block = [0u8; 16];
    block[0] = r;
    block[1] = r;
    block[8] = g;
    block[9] = g;
    block
}

/// A texture of `size`² whose blocks make a pattern per level, so every level is its own.
fn texture(size: u32, encoding: TextureEncoding, seed: u32) -> StreamedTexture {
    let levels = ackee_asset::mip_level_count(size, size);
    let cooked = CookedTexture {
        width: size,
        height: size,
        encoding,
        levels: (0..levels)
            .map(|level| {
                let blocks = (size >> level).max(1).div_ceil(4);
                let mut bytes = Vec::with_capacity((blocks * blocks * 16) as usize);
                for by in 0..blocks {
                    for bx in 0..blocks {
                        let v = ((bx / 4 * 7 + by / 4 * 13 + seed * 31 + level * 17) % 160 + 48) as u8;
                        bytes.extend_from_slice(&match encoding {
                            TextureEncoding::Bc5 => bc5_solid(128 + v / 8, 128 - v / 8),
                            _ => bc7_solid([v, v / 2 + 60, 255 - v, 255]),
                        });
                    }
                }
                bytes
            })
            .collect(),
    };
    StreamedTexture::from_cooked(&cooked, 256).expect("streams")
}

struct Field {
    world: World,
    camera: Entity,
}

fn field(renderer: &mut Renderer, options: &Options) -> Field {
    let mut world = World::new();
    let camera = world.spawn_bundle((Transform::default(), Camera::default()));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.4, -0.7, -0.5), Vec3::Y),
        DirectionalLight {
            intensity: 3.0,
            shadows: true,
            ..Default::default()
        },
    ));
    let side = (options.tiles as f32).sqrt().ceil() as u32;
    let tile = renderer.upload_mesh(&MeshData::plane(4.0, 1.0));
    for i in 0..options.tiles {
        let upload = |renderer: &mut Renderer, encoding, seed, color_space| {
            renderer.upload_texture_data(
                &TextureData::Streamed(texture(options.size, encoding, seed)),
                TextureOptions {
                    color_space,
                    mipmaps: true,
                },
            )
        };
        let base = upload(renderer, TextureEncoding::Bc7, i * 3, ColorSpace::Srgb);
        let normal = upload(renderer, TextureEncoding::Bc5, i * 3 + 1, ColorSpace::Linear);
        let roughness = upload(renderer, TextureEncoding::Bc7, i * 3 + 2, ColorSpace::Linear);
        let material = renderer.create_material(MaterialDesc {
            base_color_texture: Some(base.into()),
            normal_texture: Some(normal.into()),
            metallic_roughness_texture: Some(roughness.into()),
            ..Default::default()
        });
        let (x, z) = ((i % side) as f32, (i / side) as f32);
        world.spawn_bundle((
            Transform::from_xyz(
                (x - side as f32 / 2.0) * 4.0,
                0.0,
                -z * 4.0,
            ),
            MeshRenderer {
                mesh: tile,
                material,
            },
        ));
    }
    Field { world, camera }
}

fn place(field: &mut Field, t: f32) {
    let at = Vec3::new(-6.0 + 12.0 * t, 1.6, 6.0 - 20.0 * t);
    *field.world.get_mut::<Transform>(field.camera).expect("camera") =
        Transform::from_translation(at).looking_at(at + Vec3::new(0.2, -0.35, -1.0), Vec3::Y);
}

fn renderer(options: &Options, budget: u32) -> Renderer {
    let mut renderer = pollster::block_on(Renderer::headless(options.width, options.height))
        .expect("a GPU adapter");
    renderer.set_post_settings(PostSettings {
        exposure: ackee_render::Exposure::Manual(1.5),
        anti_aliasing: AntiAliasing::Taa,
        ambient_occlusion: Some(AmbientOcclusion::default()),
        ..Default::default()
    });
    // As Fogbound draws: the forward pass over the pre-pass's depth.
    renderer.set_depth_reuse(true);
    renderer.set_scalability(Scalability {
        texture_budget_mb: budget,
        ..Default::default()
    });
    // As a game on the wall clock runs: reads land when they land, never waited for.
    renderer.set_deterministic_streaming(false);
    renderer
}

fn frame(renderer: &mut Renderer, world: &World) -> Duration {
    let start = Instant::now();
    renderer.render_world(world).expect("frame renders");
    renderer
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the GPU finishes the frame");
    start.elapsed()
}

fn report(label: &str, times: &mut [Duration]) {
    times.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let median = ms(times[times.len() / 2]);
    let p99 = ms(times[((times.len() - 1) as f64 * 0.99).round() as usize]);
    println!(
        "  {label}: median {median:.2} ms ({:.0} fps), 99th percentile {p99:.2} ms ({:.0} fps)",
        1000.0 / median,
        1000.0 / p99
    );
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 20) as f64
}

fn main() {
    let options = options();

    // Whole: every level resident, no feedback.
    let mut whole = renderer(&options, 0);
    let mut scene = field(&mut whole, &options);
    let info = whole.info();
    println!("{} ({})", info.adapter_name, info.backend);
    println!(
        "{} tiles x 3 maps of {}² (BC7 colour, BC5 normal, BC7 metallic-roughness), {}x{}, TAA, AO, depth reuse",
        options.tiles, options.size, options.width, options.height
    );
    place(&mut scene, 0.0);
    for _ in 0..60 {
        frame(&mut whole, &scene.world);
    }
    let mut still: Vec<Duration> = (0..options.frames).map(|_| frame(&mut whole, &scene.world)).collect();
    println!("whole (texture_budget_mb 0): textures {:.1} MiB on the GPU", mib(whole.texture_bytes()));
    report("camera still", &mut still);
    let mut moving: Vec<Duration> = (0..options.frames)
        .map(|i| {
            place(&mut scene, i as f32 / options.frames as f32);
            frame(&mut whole, &scene.world)
        })
        .collect();
    report("camera moving", &mut moving);
    drop(whole);

    // Streamed.
    let mut streamed = renderer(&options, options.budget);
    let mut scene = field(&mut streamed, &options);
    place(&mut scene, 0.0);
    let started = Instant::now();
    let mut settled_after = None;
    for i in 0..400 {
        frame(&mut streamed, &scene.world);
        if streamed.settle_texture_streaming(4) && i > 8 {
            settled_after = Some(i + 1);
            break;
        }
    }
    let stats = streamed.texture_streaming_stats();
    println!(
        "streamed (texture_budget_mb {}): textures {:.1} MiB on the GPU, the streamed ones {:.1} MiB; \
         settled after {} frames ({:.1} s): {} reads, {:.1} MiB read, {} swaps, {} levels evicted",
        options.budget,
        mib(streamed.texture_bytes()),
        mib(stats.resident_bytes),
        settled_after.map_or("more than 400".to_owned(), |f| f.to_string()),
        started.elapsed().as_secs_f64(),
        stats.reads_started,
        mib(stats.bytes_read),
        stats.swaps,
        stats.evictions,
    );
    for _ in 0..60 {
        frame(&mut streamed, &scene.world);
    }
    let mut still: Vec<Duration> = (0..options.frames)
        .map(|_| frame(&mut streamed, &scene.world))
        .collect();
    report("camera still, settled", &mut still);
    let before = streamed.texture_streaming_stats();
    let mut moving: Vec<Duration> = (0..options.frames)
        .map(|i| {
            place(&mut scene, i as f32 / options.frames as f32);
            frame(&mut streamed, &scene.world)
        })
        .collect();
    let after = streamed.texture_streaming_stats();
    report("camera moving", &mut moving);
    println!(
        "  while moving: {} reads, {:.1} MiB read, {} swaps, {} levels evicted; resident {:.1} MiB at the end",
        after.reads_started - before.reads_started,
        mib(after.bytes_read - before.bytes_read),
        after.swaps - before.swaps,
        after.evictions - before.evictions,
        mib(after.resident_bytes),
    );
}
