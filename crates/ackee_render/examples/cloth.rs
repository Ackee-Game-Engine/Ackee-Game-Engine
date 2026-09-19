//! Frame times for a two-thousand-vertex cape on a posed character, for `docs/perf.md`.
//!
//! The roadmap budgets 0.5 ms of the portrait's ten for cloth at 1080p. What that budget is
//! spent on is one compute dispatch a garment -- a workgroup that gathers the skinned pose,
//! solves every colour of every iteration of every substep, rebuilds the normals and scatters
//! the result back into the posed copy -- so the pass is in the per-pass breakdown this prints
//! alongside the skinning pass it sits behind and the frame as a whole.
//!
//! ```text
//! cargo run --release -p ackee_render --example cloth -- [--width 1920] [--height 1080]
//!     [--frames 300] [--vertices 2000] [--capes 1] [--self-collision] [--iterations 4]
//!     [--substeps 2] [--supplied] [--downlevel]
//! ```
//!
//! `--self-collision` turns on the coarse spatial hash, which is off by default and is the
//! expensive half of the solve. `--supplied` steps the cape on the CPU instead and hands the
//! particles in, which is what the Downlevel tier does and what a deterministic replay does
//! everywhere. `WGPU_BACKEND` picks the backend (`vulkan`, `dx12`).

use std::time::{Duration, Instant};

use ackee_anim::xpbd::{Capsule, ClothSettings, ClothSim};
use ackee_asset::MeshData;
use ackee_core::math::Vec3;
use ackee_core::profile;
use ackee_ecs::{Entity, World};
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, ClothCapsule, ClothParams, ClothRenderer,
    DirectionalLight, MaterialDesc, MeshRenderer, PostSettings, Renderer, Tier, build_cloth,
};
use ackee_scene::Transform;

struct Options {
    width: u32,
    height: u32,
    frames: usize,
    vertices: usize,
    capes: usize,
    self_collision: bool,
    iterations: u32,
    substeps: u32,
    supplied: bool,
    downlevel: bool,
}

fn options() -> Options {
    let mut options = Options {
        width: 1920,
        height: 1080,
        frames: 300,
        vertices: 2_000,
        capes: 1,
        self_collision: false,
        iterations: 4,
        substeps: 2,
        supplied: false,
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
            "--vertices" => options.vertices = number(),
            "--capes" => options.capes = number(),
            "--iterations" => options.iterations = number() as u32,
            "--substeps" => options.substeps = number() as u32,
            "--self-collision" => options.self_collision = true,
            "--supplied" => options.supplied = true,
            "--downlevel" => options.downlevel = true,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// A cape of about `vertices` vertices hanging from a collar at shoulder height.
///
/// Pinned along its top edge and painted fully free below it, which is the shape a garment on a
/// character actually has: the collar follows the skin and the rest of it is the simulation's.
fn cape(vertices: usize) -> MeshData {
    // Rounded down, so a cape asked for in round numbers stays inside the two thousand
    // particles a CPU-stepped garment is budgeted and both paths draw the same cape.
    let cells = ((vertices as f32).sqrt().floor() as u32).max(2) - 1;
    let row = cells + 1;
    let mut mesh = MeshData::default();
    for y in 0..row {
        for x in 0..row {
            let across = (x as f32 / cells as f32 - 0.5) * 0.9;
            let down = y as f32 / cells as f32 * 1.1;
            mesh.positions.push([across, 1.45 - down, -0.16]);
            mesh.normals.push([0.0, 0.0, -1.0]);
            mesh.uvs
                .push([x as f32 / cells as f32, y as f32 / cells as f32]);
            mesh.cloth.push(if y == 0 { 0.0 } else { 1.0 });
        }
    }
    for y in 0..cells {
        for x in 0..cells {
            let a = y * row + x;
            mesh.indices
                .extend_from_slice(&[a, a + 1, a + row, a + 1, a + row + 1, a + row]);
        }
    }
    mesh
}

/// A torso for the cape to fall against: a capsule-shaped body the solve also collides with.
fn torso(segments: u32) -> MeshData {
    let mut mesh = MeshData::default();
    for ring in 0..=segments {
        let t = ring as f32 / segments as f32;
        let y = 0.4 + t * 1.2;
        let radius = 0.22 * (0.7 + 0.3 * (t * std::f32::consts::PI).sin());
        for index in 0..=segments {
            let azimuth = index as f32 / segments as f32 * std::f32::consts::TAU;
            let normal = Vec3::new(azimuth.cos(), 0.0, azimuth.sin());
            mesh.positions
                .push([normal.x * radius, y, normal.z * radius]);
            mesh.normals.push(normal.to_array());
            mesh.uvs.push([index as f32 / segments as f32, t]);
        }
    }
    let row = segments + 1;
    for ring in 0..segments {
        for index in 0..segments {
            let a = ring * row + index;
            mesh.indices
                .extend_from_slice(&[a, a + row, a + 1, a + 1, a + row, a + row + 1]);
        }
    }
    mesh
}

/// The capsules a cape collides with: the torso, and the two upper arms beside it.
fn capsules() -> Vec<ClothCapsule> {
    vec![
        ClothCapsule {
            a: Vec3::new(0.0, 0.55, 0.0),
            b: Vec3::new(0.0, 1.45, 0.0),
            radius: 0.2,
        },
        ClothCapsule {
            a: Vec3::new(-0.26, 1.4, 0.0),
            b: Vec3::new(-0.3, 1.0, 0.0),
            radius: 0.07,
        },
        ClothCapsule {
            a: Vec3::new(0.26, 1.4, 0.0),
            b: Vec3::new(0.3, 1.0, 0.0),
            radius: 0.07,
        },
    ]
}

fn params(options: &Options) -> ClothParams {
    ClothParams {
        max_distance: f32::INFINITY,
        wind: 1.0,
        self_collision: options.self_collision,
        iterations: options.iterations,
        substeps: options.substeps,
        ..Default::default()
    }
}

fn scene(renderer: &mut Renderer, options: &Options, mesh: &MeshData) -> (World, Vec<Entity>) {
    let cape_mesh = renderer.upload_mesh(mesh);
    let body_mesh = renderer.upload_mesh(&torso(32));
    let cloth_material = renderer.create_material(MaterialDesc {
        base_color: [0.42, 0.09, 0.11, 1.0],
        roughness: 0.75,
        double_sided: true,
        ..Default::default()
    });
    let skin_material = renderer.create_material(MaterialDesc {
        base_color: [0.62, 0.45, 0.38, 1.0],
        roughness: 0.55,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.2, 3.0).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y),
        Camera {
            fov_y_radians: 40f32.to_radians(),
            near: 0.05,
            far: 60.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.4, -0.9, -0.6).normalize(), Vec3::Y),
        DirectionalLight {
            intensity: 4.0,
            ambient: [0.05, 0.055, 0.065],
            ..Default::default()
        },
    ));
    let mut entities = Vec::new();
    for index in 0..options.capes.max(1) {
        // Side by side, so several capes are several garments rather than one drawn again.
        let at = Vec3::new(
            (index as f32 - (options.capes as f32 - 1.0) * 0.5) * 1.4,
            0.0,
            0.0,
        );
        world.spawn_bundle((
            Transform::from_translation(at),
            MeshRenderer {
                mesh: body_mesh,
                material: skin_material,
            },
        ));
        entities.push(world.spawn_bundle((
            Transform::from_translation(at),
            MeshRenderer {
                mesh: cape_mesh,
                material: cloth_material,
            },
            ClothRenderer {
                params: params(options),
                capsules: capsules(),
                wind: Vec3::new(0.0, 0.0, -2.5),
                simulate: !options.supplied,
                ..Default::default()
            },
        )));
    }
    (world, entities)
}

fn main() {
    let options = options();
    let mesh = cape(options.vertices);
    let topology = build_cloth(&mesh).expect("the cape is painted");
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
    let (mut world, entities) = scene(&mut renderer, &options, &mesh);

    // The CPU simulation the `--supplied` path hands in, one per cape.
    let settings = ClothSettings {
        max_distance: f32::INFINITY,
        wind: 1.0,
        ..Default::default()
    };
    let indices: Vec<u32> = topology.triangles.iter().flatten().copied().collect();
    let bodies: Vec<Capsule> = capsules()
        .iter()
        .map(|capsule| Capsule {
            a: capsule.a,
            b: capsule.b,
            radius: capsule.radius,
        })
        .collect();
    let mut simulations: Vec<ClothSim> = (0..entities.len())
        .map(|_| ClothSim::new(&topology.rest, &indices, &topology.paint, &settings))
        .collect();

    let mut frame = |renderer: &mut Renderer, world: &mut World| {
        if options.supplied {
            for (index, entity) in entities.iter().enumerate() {
                simulations[index].step(
                    &topology.rest,
                    &bodies,
                    Vec3::new(0.0, 0.0, -2.5),
                    &settings,
                    1.0 / 60.0,
                );
                let stepped: std::sync::Arc<[Vec3]> = simulations[index].positions().into();
                if let Some(cloth) = world.get_mut::<ClothRenderer>(*entity) {
                    cloth.positions = Some(stepped);
                }
            }
        }
        let start = Instant::now();
        // A fixed tick, so the solve advances by the same step whatever the frame took.
        renderer.step_simulations(1.0 / 60.0);
        renderer.render_world(world).expect("frame renders");
        renderer
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        start.elapsed()
    };
    for _ in 0..60 {
        frame(&mut renderer, &mut world);
    }
    let stats = renderer.stats().cloth;

    // The GPU timings come back a frame or two after the frame they belong to, so the profiler
    // records the timed run and the totals are read once it is over.
    profile::set_capacity(options.frames + 8);
    profile::set_enabled(true);
    let mut times: Vec<Duration> = Vec::with_capacity(options.frames);
    for index in 0..options.frames {
        profile::begin_frame(index as u64);
        times.push(frame(&mut renderer, &mut world));
        profile::end_frame();
    }
    for _ in 0..4 {
        frame(&mut renderer, &mut world);
    }
    profile::set_enabled(false);

    let info = renderer.info();
    times.sort();
    let mean = times.iter().sum::<Duration>() / times.len() as u32;
    let percentile = |p: f64| times[((times.len() - 1) as f64 * p).round() as usize];
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "{} ({}), {:?} tier",
        info.adapter_name, info.backend, info.tier,
    );
    let colours = topology.colour_counts();
    println!(
        "{}x{}: {} capes of {} vertices ({} particles, {} constraints in {} colours)",
        options.width,
        options.height,
        options.capes,
        mesh.vertex_count(),
        topology.particle_count(),
        topology.constraints.len(),
        colours.len(),
    );
    println!(
        "colour sizes: {:?}",
        colours.iter().take(16).collect::<Vec<_>>(),
    );
    println!(
        "solved: {} garments, {} particles on the GPU, {} handed in, {} sweeps a frame, \
         self-collision {}",
        stats.cloths, stats.simulated, stats.supplied, stats.sweeps, options.self_collision,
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
    let mut cloth = Duration::ZERO;
    for (name, total, count) in &passes {
        let each = *total / *count;
        if name.contains("cloth") {
            cloth += each;
        }
        println!("  {name:<34} {:.3} ms", ms(each));
    }
    println!(
        "cloth in total: {:.3} ms against a budget of 0.500 ms",
        ms(cloth),
    );
}
