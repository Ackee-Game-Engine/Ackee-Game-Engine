//! Frame times for a crowd of skinned characters, for `docs/perf.md`.
//!
//! Renders `--characters` test humans headless, each in a pose of its own and with a few
//! blendshapes open, with shadows, ambient occlusion and the temporal filter on, waiting for
//! the GPU after every frame. Prints the frame times and, where the device can write
//! timestamps inside encoders, what each render pass cost on the GPU — the skinning pass among
//! them, which is the one this milestone added.
//!
//! ```text
//! cargo run --release -p ackee_render --example crowd -- [--characters 100] [--segments 24]
//!     [--width 1920] [--height 1080] [--frames 300] [--no-gpu-skinning] [--downlevel]
//!     [--joints 150]
//! ```
//!
//! `--joints` above the figure's 103 of its own coils the rest around it as a harness bound to
//! them (`TestHumanOptions::helper_harness`), so a 1,024-joint crowd has vertices weighted to
//! joint 1,000: the cost of a palette that long on both tiers, for Phase 25's line in
//! `docs/perf.md`.
//!
//! `--no-gpu-skinning` draws every character through the vertex shader instead, which is the
//! path the Downlevel tier takes and what the skinning pass is worth measuring against.
//! `WGPU_BACKEND` picks the backend (`vulkan`, `dx12`).

use std::time::{Duration, Instant};

use ackee_asset::test_human::{TestHumanOptions, test_human};
use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_core::profile;
use ackee_ecs::World;
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, DirectionalLight, MaterialDesc, MeshPart, MeshParts,
    MorphWeights, PostSettings, Renderer, SkinnedMeshRenderer, Tier,
};
use ackee_scene::Transform;

struct Options {
    characters: usize,
    segments: u32,
    width: u32,
    height: u32,
    frames: usize,
    gpu_skinning: bool,
    downlevel: bool,
    joints: usize,
}

fn options() -> Options {
    let mut options = Options {
        characters: 100,
        segments: 24,
        width: 1920,
        height: 1080,
        frames: 300,
        gpu_skinning: true,
        downlevel: false,
        joints: 150,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || -> usize {
            args.next()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| panic!("{arg} needs a number"))
        };
        match arg.as_str() {
            "--characters" => options.characters = number(),
            "--segments" => options.segments = number() as u32,
            "--width" => options.width = number() as u32,
            "--height" => options.height = number() as u32,
            "--frames" => options.frames = number(),
            "--no-gpu-skinning" => options.gpu_skinning = false,
            "--downlevel" => options.downlevel = true,
            "--joints" => options.joints = number(),
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// A small deterministic generator (xorshift), so the crowd is the same every run.
struct Random(u64);

impl Random {
    fn range(&mut self, min: f32, max: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        min + (max - min) * ((self.0 >> 40) as f32 / (1u64 << 24) as f32)
    }
}

fn scene(renderer: &mut Renderer, options: &Options) -> World {
    let model = test_human(TestHumanOptions {
        segments: options.segments,
        joints: options.joints,
        helper_harness: options.joints > 150,
        ..Default::default()
    });
    let skeleton = model.skeleton.clone().expect("the figure is rigged");
    let rest = skeleton.palette(&skeleton.rest_pose());
    // One upload for the whole crowd: a hundred characters share the meshes and differ only in
    // their palettes, which is exactly the case the skinning pass batches into one dispatch.
    let primitives: Vec<(_, _)> = model
        .primitives
        .iter()
        .map(|primitive| {
            let mesh = renderer.upload_mesh_with_morphs(&primitive.mesh, &model.morph_names);
            let material = renderer.create_material(MaterialDesc {
                base_color: [0.62, 0.55, 0.48, 1.0],
                roughness: 0.65,
                ..Default::default()
            });
            (mesh, material)
        })
        .collect();
    let (mesh, material) = primitives[0];
    let parts = MeshParts {
        parts: primitives[1..]
            .iter()
            .map(|&(mesh, material)| MeshPart { mesh, material })
            .collect(),
    };
    let floor = renderer.upload_mesh(&ackee_asset::MeshData::plane(60.0, 1.0));
    let ground = renderer.create_material(MaterialDesc {
        base_color: [0.3, 0.32, 0.3, 1.0],
        roughness: 0.9,
        ..Default::default()
    });

    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 2.6, 14.0).looking_at(Vec3::new(0.0, 1.0, -6.0), Vec3::Y),
        Camera {
            far: 120.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.4), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((
        Transform::default(),
        ackee_render::MeshRenderer {
            mesh: floor,
            material: ground,
        },
    ));

    // Each character gets a pose of its own -- an arm, the spine and the jaw moved by different
    // amounts -- so no two palettes are equal and nothing can be shared by accident.
    let shoulder = joint(&skeleton, "leftShoulder");
    let elbow = joint(&skeleton, "leftLowerArm");
    let spine = joint(&skeleton, "spine");
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let columns = (options.characters as f32).sqrt().ceil().max(1.0) as usize;
    for index in 0..options.characters {
        let (column, row) = (index % columns, index / columns);
        let position = Vec3::new(
            (column as f32 - columns as f32 * 0.5) * 1.6,
            0.0,
            -2.0 - row as f32 * 1.8,
        );
        let mut joints = rest.clone();
        let swing = random.range(-0.9, 0.9);
        joints[shoulder] = Mat4::from_quat(Quat::from_rotation_z(swing)) * joints[shoulder];
        joints[elbow] = Mat4::from_quat(Quat::from_rotation_x(swing * 0.8)) * joints[elbow];
        joints[spine] = Mat4::from_quat(Quat::from_rotation_y(swing * 0.3)) * joints[spine];
        // A few shapes open on every face, which is what a crowd of talking characters costs.
        let mut weights = vec![0.0; model.morph_names.len()];
        for slot in [0usize, 7, 17, 25] {
            if let Some(weight) = weights.get_mut(slot) {
                *weight = random.range(0.2, 1.0);
            }
        }
        world.spawn_bundle((
            Transform {
                translation: position,
                rotation: Quat::from_rotation_y(random.range(-0.4, 0.4)),
                ..Default::default()
            },
            SkinnedMeshRenderer {
                mesh,
                material,
                joints,
            },
            parts.clone(),
            MorphWeights { weights },
        ));
    }
    world
}

fn joint(skeleton: &ackee_asset::animation::Skeleton, name: &str) -> usize {
    skeleton
        .joints
        .iter()
        .position(|j| j.name == name)
        .unwrap_or_else(|| panic!("the figure has a joint named {name}"))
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
    renderer.set_gpu_skinning(options.gpu_skinning);
    renderer.set_post_settings(PostSettings {
        anti_aliasing: AntiAliasing::Taa,
        ambient_occlusion: Some(AmbientOcclusion::default()),
        ..Default::default()
    });
    let world = scene(&mut renderer, &options);
    let frame = |renderer: &mut Renderer| {
        let start = Instant::now();
        renderer.render_world(&world).expect("frame renders");
        renderer
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        start.elapsed()
    };
    for _ in 0..60 {
        frame(&mut renderer);
    }
    // The GPU timings come back a frame or two after the frame they belong to, so the profiler
    // records the timed run and the totals are read once it is over.
    profile::set_capacity(options.frames + 8);
    profile::set_enabled(true);
    let mut times: Vec<Duration> = Vec::with_capacity(options.frames);
    for index in 0..options.frames {
        profile::begin_frame(index as u64);
        times.push(frame(&mut renderer));
        profile::end_frame();
    }
    // A few more frames with nothing timed, so the last readbacks land.
    for _ in 0..4 {
        frame(&mut renderer);
    }
    profile::set_enabled(false);
    let stats = renderer.stats();
    let info = renderer.info();
    times.sort();
    let mean = times.iter().sum::<Duration>() / times.len() as u32;
    let percentile = |p: f64| times[((times.len() - 1) as f64 * p).round() as usize];
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "{} ({}), {:?} tier, GPU skinning {}",
        info.adapter_name,
        info.backend,
        info.tier,
        if renderer.gpu_skinning() { "on" } else { "off" },
    );
    println!(
        "{} characters at {}x{}, segments {}",
        options.characters, options.width, options.height, options.segments,
    );
    println!(
        "skinned draws {} ({} culled), dispatches {} over {} copies, {} morph records, \
         posed copies {:.1} MiB",
        stats.skinned_draws,
        stats.skinned_culled,
        stats.skinning_dispatches,
        stats.skinned_instances,
        stats.morph_records,
        stats.posed_bytes as f64 / (1024.0 * 1024.0),
    );
    println!(
        "frame: mean {:.2} ms, median {:.2} ms, 95th {:.2} ms, best {:.2} ms",
        ms(mean),
        ms(percentile(0.5)),
        ms(percentile(0.95)),
        ms(times[0]),
    );

    // Per-pass GPU time, averaged over the frames that came back with timings.
    let frames = profile::frames();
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
    if passes.is_empty() {
        println!("no GPU pass timings: this device cannot write timestamps inside encoders");
        return;
    }
    passes.sort_by_key(|(_, total, count)| std::cmp::Reverse(*total / *count));
    println!("GPU passes, mean over {} timed frames:", frames.len());
    for (name, total, count) in &passes {
        println!("  {:<34} {:.3} ms", name, ms(*total / *count));
    }
}
