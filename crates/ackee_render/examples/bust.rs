//! Frame times for a head in close-up, for `docs/perf.md`.
//!
//! The test human's head, eyes and teeth filling the frame under one rect panel, with the skin,
//! eye and teeth templates on, subsurface scattering on, and shadows, ambient occlusion and the
//! temporal filter on beside them. The roadmap budgets 1 ms of the portrait's ten for "skin and
//! eyes", and what that ms is spent on is the forward pass and the subsurface blur, so both are
//! in the per-pass breakdown this prints.
//!
//! ```text
//! cargo run --release -p ackee_render --example bust -- [--width 1920] [--height 1080]
//!     [--frames 300] [--segments 32] [--plain] [--downlevel]
//! ```
//!
//! `--plain` shades the same head with ordinary metallic-roughness materials, which is what the
//! skin and eye templates are worth measuring against: the difference between the two runs is
//! what this milestone costs. `WGPU_BACKEND` picks the backend (`vulkan`, `dx12`).

use std::time::{Duration, Instant};

use ackee_asset::test_human::{TestHumanOptions, test_human};
use ackee_core::math::Vec3;
use ackee_core::profile;
use ackee_ecs::World;
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, DiffusionProfile, DirectionalLight, EyeParams,
    MaterialDesc, MeshPart, MeshParts, MorphWeights, PostSettings, RectLight, Renderer, SkinParams,
    SkinnedMeshRenderer, SurfaceKind, TeethParams, Tier,
};
use ackee_scene::Transform;

struct Options {
    width: u32,
    height: u32,
    frames: usize,
    segments: u32,
    plain: bool,
    downlevel: bool,
}

fn options() -> Options {
    let mut options = Options {
        width: 1920,
        height: 1080,
        frames: 300,
        segments: 32,
        plain: false,
        downlevel: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || -> usize {
            args.next()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| panic!("{arg} needs a number"))
        };
        match arg.as_str() {
            "--width" => options.width = number() as u32,
            "--height" => options.height = number() as u32,
            "--frames" => options.frames = number(),
            "--segments" => options.segments = number() as u32,
            "--plain" => options.plain = true,
            "--downlevel" => options.downlevel = true,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// The head, the eyes and the teeth, each with the template that belongs to it.
///
/// The body and the clothes are in the scene as well: a bust is a head and what is under it, and
/// leaving the shoulders out would leave out the geometry the head casts its contact shadow on.
fn scene(renderer: &mut Renderer, options: &Options) -> World {
    let model = test_human(TestHumanOptions {
        segments: options.segments,
        ..Default::default()
    });
    let skin = renderer.create_material(if options.plain {
        MaterialDesc {
            base_color: [0.78, 0.6, 0.52, 1.0],
            roughness: 0.42,
            ..Default::default()
        }
    } else {
        MaterialDesc {
            surface_kind: SurfaceKind::Skin,
            base_color: [0.78, 0.6, 0.52, 1.0],
            roughness: 0.42,
            metallic: 0.0,
            subsurface: Some(DiffusionProfile::skin()),
            skin: SkinParams {
                fuzz: 0.2,
                ..Default::default()
            },
            ..Default::default()
        }
    });
    let eye = renderer.create_material(if options.plain {
        MaterialDesc {
            base_color: [0.9, 0.9, 0.95, 1.0],
            roughness: 0.1,
            ..Default::default()
        }
    } else {
        MaterialDesc {
            surface_kind: SurfaceKind::Eye,
            base_color: [0.9, 0.9, 0.95, 1.0],
            roughness: 0.08,
            metallic: 0.0,
            eye: EyeParams {
                iris_depth: 0.06,
                iris_radius: 0.28,
                ..Default::default()
            },
            subsurface: Some(DiffusionProfile::sclera()),
            ..Default::default()
        }
    });
    let teeth = renderer.create_material(if options.plain {
        MaterialDesc {
            base_color: [0.95, 0.93, 0.88, 1.0],
            roughness: 0.3,
            ..Default::default()
        }
    } else {
        MaterialDesc {
            surface_kind: SurfaceKind::Teeth,
            base_color: [0.95, 0.93, 0.88, 1.0],
            roughness: 0.28,
            metallic: 0.0,
            subsurface: Some(DiffusionProfile::teeth()),
            teeth: TeethParams::default(),
            ..Default::default()
        }
    });
    let other = renderer.create_material(MaterialDesc {
        base_color: [0.25, 0.2, 0.22, 1.0],
        roughness: 0.7,
        ..Default::default()
    });
    // The test human's primitives, in order: body, head, eyes, teeth, hair, clothes.
    let material_for = |index: usize| match index {
        0 | 1 => skin,
        2 => eye,
        3 => teeth,
        _ => other,
    };
    let mut uploaded = model
        .primitives
        .iter()
        .enumerate()
        .map(|(index, primitive)| {
            (
                renderer.upload_mesh_with_morphs(&primitive.mesh, &model.morph_names),
                material_for(index),
            )
        });
    let (mesh, material) = uploaded.next().expect("the figure has primitives");
    let parts = MeshParts {
        parts: uploaded
            .map(|(mesh, material)| MeshPart { mesh, material })
            .collect(),
    };
    let skeleton = model.skeleton.as_ref().expect("the figure is rigged");

    let mut world = World::new();
    // Close on the face: the head of the figure sits about 1.6 m up, and the camera is a third
    // of a metre in front of it, which is a portrait lens' worth of head in a 1080p frame.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.62, 0.36).looking_at(Vec3::new(0.0, 1.58, 0.0), Vec3::Y),
        Camera {
            fov_y_radians: 32f32.to_radians(),
            near: 0.05,
            far: 20.0,
            clear_color: [0.01, 0.012, 0.016, 1.0],
            ..Default::default()
        },
    ));
    // A soft key from the left and above, which is where a portrait's panel goes, and just
    // enough ambient to keep the shadow side from being black.
    world.spawn_bundle((
        Transform::from_xyz(-0.6, 2.0, 0.5).looking_at(Vec3::new(0.0, 1.6, 0.0), Vec3::Y),
        RectLight {
            color: [1.0, 0.97, 0.94],
            intensity: 900.0,
            size: [0.6, 0.9],
            range: 6.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.3, -1.0, -0.4).normalize(), Vec3::Y),
        DirectionalLight {
            intensity: 0.12,
            ambient: [0.04, 0.045, 0.06],
            shadows: true,
            ..Default::default()
        },
    ));
    // A few shapes open, so the face is doing something and the wrinkle weights have to be
    // resolved every frame rather than never.
    let mut weights = vec![0.0; model.morph_names.len()];
    for (slot, value) in [(0usize, 0.35), (17, 0.6), (25, 0.4)] {
        if let Some(weight) = weights.get_mut(slot) {
            *weight = value;
        }
    }
    world.spawn_bundle((
        Transform::default(),
        SkinnedMeshRenderer {
            mesh,
            material,
            joints: skeleton.palette(&skeleton.rest_pose()),
        },
        parts,
        MorphWeights { weights },
    ));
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
    for _ in 0..4 {
        frame(&mut renderer);
    }
    profile::set_enabled(false);
    let info = renderer.info();
    times.sort();
    let mean = times.iter().sum::<Duration>() / times.len() as u32;
    let percentile = |p: f64| times[((times.len() - 1) as f64 * p).round() as usize];
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "{} ({}), {:?} tier, {}",
        info.adapter_name,
        info.backend,
        info.tier,
        if options.plain {
            "plain metallic-roughness"
        } else {
            "skin, eye and teeth templates"
        },
    );
    println!(
        "bust at {}x{}, segments {}, pupil {:.3}",
        options.width,
        options.height,
        options.segments,
        renderer.pupil(),
    );
    println!(
        "frame: mean {:.2} ms, median {:.2} ms, 95th {:.2} ms, best {:.2} ms",
        ms(mean),
        ms(percentile(0.5)),
        ms(percentile(0.95)),
        ms(times[0]),
    );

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
