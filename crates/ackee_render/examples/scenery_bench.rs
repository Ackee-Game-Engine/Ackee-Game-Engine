//! What a great many things placed by a game cost to draw (ADR 0162), for `docs/perf.md`.
//!
//! A city's worth of small scenery, every piece an entity with a mesh of its own as runtime
//! placement makes them: `--count` of them over a square `--side` metres across, of `--kinds`
//! meshes and materials, `--moving` of them moved every frame. Draws them headless and prints the
//! processor's time for a frame (what `render_world` takes) and the whole frame's with the GPU
//! waited for.
//!
//! ```text
//! cargo run --release -p ackee_render --example scenery_bench -- [--count 50000] [--kinds 24]
//!     [--side 2000] [--moving 0] [--frames 200] [--width 1920] [--height 1080] [--plain]
//! ```
//!
//! `--plain` turns the effects and the shadows off, which leaves the objects.

use std::time::{Duration, Instant};

use ackee_asset::MeshData;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_render::{Camera, DirectionalLight, MaterialDesc, MeshRenderer, PostSettings, Renderer};
use ackee_scene::Transform;

fn main() {
    let (mut count, mut kinds, mut side, mut moving) = (50_000usize, 24usize, 2000.0f32, 0usize);
    let (mut frames, mut width, mut height, mut plain) = (200usize, 1920u32, 1080u32, false);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || -> usize {
            (args.next().and_then(|v| v.parse().ok()))
                .unwrap_or_else(|| panic!("{arg} needs a number"))
        };
        match arg.as_str() {
            "--count" => count = number(),
            "--kinds" => kinds = number().max(1),
            "--side" => side = number() as f32,
            "--moving" => moving = number(),
            "--frames" => frames = number().max(1),
            "--width" => width = number() as u32,
            "--height" => height = number() as u32,
            "--plain" => plain = true,
            other => panic!("unknown argument {other}"),
        }
    }
    let mut renderer = pollster::block_on(Renderer::headless(width, height)).expect("a GPU");
    if plain {
        renderer.set_post_settings(PostSettings {
            bloom_intensity: 0.0,
            ..Default::default()
        });
    }
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, side * 0.06, side * 0.45).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            far: side * 2.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform {
            rotation: Quat::from_rotation_x(-0.9) * Quat::from_rotation_y(0.4),
            ..Transform::IDENTITY
        },
        DirectionalLight {
            shadows: !plain,
            ..Default::default()
        },
    ));
    let looks: Vec<MeshRenderer> = (0..kinds)
        .map(|i| {
            let mesh = match i % 3 {
                0 => MeshData::cube(1.0 + i as f32 * 0.05),
                1 => MeshData::cube(1.5 + i as f32 * 0.05),
                _ => MeshData::cube(2.5 + i as f32 * 0.05),
            };
            let shade = 0.3 + 0.6 * (i as f32 / kinds as f32);
            MeshRenderer {
                mesh: renderer.upload_mesh(&mesh),
                material: renderer.create_material(MaterialDesc {
                    base_color: [shade, 0.5, 1.0 - shade, 1.0],
                    ..Default::default()
                }),
            }
        })
        .collect();
    let across = (count as f32).sqrt().ceil() as usize;
    let step = side / across as f32;
    let placed: Vec<Entity> = (0..count)
        .map(|i| {
            let (x, z) = ((i % across) as f32, (i / across) as f32);
            world.spawn_bundle((
                Transform::from_xyz(x * step - side * 0.5, 0.5, z * step - side * 0.5),
                looks[i % kinds],
            ))
        })
        .collect();

    let (mut processor, mut whole) = (Vec::new(), Vec::new());
    let warmup = 30;
    for frame in 0..warmup + frames {
        for entity in placed.iter().take(moving) {
            if let Some(at) = world.get_mut::<Transform>(*entity) {
                at.translation.y = 0.5 + (frame as f32 * 0.1).sin();
            }
        }
        let started = Instant::now();
        renderer.render_world(&world).expect("a frame");
        let drawn = started.elapsed();
        renderer.wait_for_gpu().expect("the frame finishes");
        if frame >= warmup {
            processor.push(drawn);
            whole.push(started.elapsed());
        }
    }
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let middle = |times: &mut Vec<Duration>| {
        times.sort_unstable();
        (
            ms(times[times.len() / 2]),
            ms(times[times.len() * 95 / 100]),
        )
    };
    let ((cpu, cpu95), (all, all95)) = (middle(&mut processor), middle(&mut whole));
    println!(
        "{count} things of {kinds} kinds, {moving} moving: processor {cpu:.2} ms (p95 {cpu95:.2}), \
         whole frame {all:.2} ms (p95 {all95:.2})"
    );
}
