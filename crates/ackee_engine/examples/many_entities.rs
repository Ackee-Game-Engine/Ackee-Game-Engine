//! What the parallel schedule is worth: a world with more of everything than a scene has, run
//! through the game schedule with no window and no GPU, timed per frame.
//!
//! ```text
//! cargo run --release -p ackee_engine --example many_entities
//! ACKEE_THREADS=1 cargo run --release -p ackee_engine --example many_entities
//! cargo run --release -p ackee_engine --example many_entities -- --frames 600 --meshes 20000
//! ```
//!
//! It prints the mean and the 95th percentile frame time, and the thread count they were
//! measured at. Run it twice, once with `ACKEE_THREADS=1`, and the ratio is what the phase
//! bought. Warm-up frames are left out of both numbers.
//!
//! Deliberately no renderer: this measures the simulation, which is what the schedule owns.
//! Skinned meshes get a `SkinnedMeshRenderer` because the animation system writes joint
//! matrices into it, not because anything draws them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_core::{FixedTime, Handle, Time, tasks};
use ackee_ecs::World;
use ackee_engine::game::add_game_systems;
use ackee_engine::schedule::Schedule;
use ackee_render::animation::{Animator, SpriteAnimator};
use ackee_render::{ParticleEmitter, SkinnedMeshRenderer, Sprite};
use ackee_scene::Transform;
use ackee_scene::format::{ParticlesDesc, SpriteAnimationDesc};

use ackee_asset::animation::{AnimationClip, Channel, Joint, Keyframes, Skeleton};

struct Options {
    frames: u64,
    warmup: u64,
    meshes: usize,
    emitters: usize,
    sprites: usize,
    joints: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            frames: 300,
            warmup: 30,
            meshes: 10_000,
            emitters: 2_000,
            sprites: 5_000,
            joints: 30,
        }
    }
}

fn parse_options() -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| -> Result<usize, String> {
            args.next()
                .ok_or_else(|| format!("{name} needs a number"))?
                .parse()
                .map_err(|_| format!("{name} needs a number"))
        };
        match arg.as_str() {
            "--frames" => options.frames = value("--frames")? as u64,
            "--warmup" => options.warmup = value("--warmup")? as u64,
            "--meshes" => options.meshes = value("--meshes")?,
            "--emitters" => options.emitters = value("--emitters")?,
            "--sprites" => options.sprites = value("--sprites")?,
            "--joints" => options.joints = value("--joints")?,
            "--help" | "-h" => {
                return Err(
                    "usage: many_entities [--frames N] [--warmup N] [--meshes N] \
                     [--emitters N] [--sprites N] [--joints N]"
                        .into(),
                );
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(options)
}

/// A chain of `joints` bones with one clip that turns every one of them: enough work per
/// entity that sampling is not free, and shared by every animator through an `Arc`.
fn skeleton_and_clips(joints: usize) -> (Arc<Skeleton>, Arc<Vec<AnimationClip>>) {
    let joints = joints.max(1);
    let skeleton = Skeleton {
        joints: (0..joints)
            .map(|i| Joint {
                name: format!("joint{i}"),
                parent: i.checked_sub(1),
                rest: Default::default(),
            })
            .collect(),
        inverse_bind: (0..joints)
            .map(|i| Mat4::from_translation(Vec3::new(0.0, -(i as f32), 0.0)))
            .collect(),
        root: Mat4::IDENTITY,
    };
    let wave = AnimationClip {
        name: "Wave".into(),
        duration: 2.0,
        channels: (0..joints)
            .map(|joint| Channel {
                joint,
                times: vec![0.0, 1.0, 2.0],
                values: Keyframes::Rotation(vec![
                    Quat::IDENTITY,
                    Quat::from_rotation_y(0.5),
                    Quat::IDENTITY,
                ]),
                step: false,
            })
            .collect(),
        morph_channels: Vec::new(),
    };
    (Arc::new(skeleton), Arc::new(vec![wave]))
}

fn build(options: &Options) -> World {
    let mut world = World::new();
    world.insert_resource(Time::default());
    world.insert_resource(FixedTime::new(Duration::from_micros(16_667)));

    let (skeleton, clips) = skeleton_and_clips(options.joints);
    for i in 0..options.meshes {
        let mut animator = Animator::new(skeleton.clone(), clips.clone());
        animator.play("Wave", 0.0, true);
        // A fifth of them sample on the fixed step instead, as a ragdoll-driven character does.
        animator.fixed_step = i % 5 == 0;
        world.spawn_bundle((
            Transform::from_translation(Vec3::new(i as f32 % 100.0, 0.0, i as f32 / 100.0)),
            animator,
            SkinnedMeshRenderer {
                // Nothing draws these: the animation system only writes `joints` into them.
                mesh: Handle::from_raw_parts(0, 0),
                material: Handle::from_raw_parts(0, 0),
                joints: Vec::new(),
            },
        ));
    }

    for i in 0..options.emitters {
        world.spawn_bundle((
            Transform::from_translation(Vec3::new(i as f32 % 50.0, 1.0, i as f32 / 50.0)),
            ParticleEmitter::new(
                ParticlesDesc {
                    rate: 64.0,
                    lifetime: [1.0, 2.0],
                    ..Default::default()
                },
                None,
                // Seeded per emitter, so the world is the same however the walk is split.
                i as u64 + 1,
            ),
        ));
    }

    for i in 0..options.sprites {
        world.spawn_bundle((
            Transform::from_translation(Vec3::new(i as f32 % 80.0, 2.0, i as f32 / 80.0)),
            Sprite::default(),
            SpriteAnimator::new(
                [4, 4],
                0,
                vec![SpriteAnimationDesc {
                    name: "idle".into(),
                    first: 0,
                    last: 15,
                    fps: 12.0,
                    looping: true,
                }],
            ),
        ));
    }
    world
}

fn percentile(sorted: &[Duration], fraction: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let index = ((sorted.len() - 1) as f64 * fraction).round() as usize;
    sorted[index]
}

fn main() -> std::process::ExitCode {
    let options = match parse_options() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return std::process::ExitCode::FAILURE;
        }
    };

    let mut world = build(&options);
    let mut schedule = Schedule::new();
    add_game_systems(&mut schedule, false);

    let step = Duration::from_micros(16_667);
    let mut samples = Vec::with_capacity(options.frames as usize);
    for frame in 0..(options.warmup + options.frames) {
        world
            .resource_mut::<Time>()
            .expect("inserted in build")
            .update_with_delta(step);
        let started = Instant::now();
        schedule.run(&mut world);
        let elapsed = started.elapsed();
        if frame >= options.warmup {
            samples.push(elapsed);
        }
    }

    samples.sort_unstable();
    let total: Duration = samples.iter().sum();
    let mean = total / samples.len().max(1) as u32;
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "{} meshes, {} emitters, {} sprites, {} joints",
        options.meshes, options.emitters, options.sprites, options.joints
    );
    println!(
        "threads {}  frames {}  mean {:.3} ms  p95 {:.3} ms  min {:.3} ms",
        tasks::thread_count(),
        samples.len(),
        ms(mean),
        ms(percentile(&samples, 0.95)),
        ms(samples[0]),
    );
    std::process::ExitCode::SUCCESS
}
