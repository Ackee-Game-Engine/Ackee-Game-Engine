//! Frame times for a hundred thousand strands of hair, for `docs/perf.md`.
//!
//! The roadmap budgets 3 ms of the portrait's ten for hair, with self-shadow, at 1080p. What
//! that budget is spent on is five passes -- the simulation, the expansion, the deep opacity
//! maps, the strand draw and the resolve that puts it over the frame -- so all five are in the
//! per-pass breakdown this prints, alongside the frame as a whole.
//!
//! ```text
//! cargo run --release -p ackee_render --example hair -- [--width 1920] [--height 1080]
//!     [--frames 300] [--strands 100000] [--children 63] [--no-shadow] [--cards] [--downlevel]
//! ```
//!
//! `--cards` draws the far level of detail instead, which is what the same head costs when it
//! is across the room and what the Downlevel tier draws at any distance. `WGPU_BACKEND` picks
//! the backend (`vulkan`, `dx12`).

use std::time::{Duration, Instant};

use ackee_asset::MeshData;
use ackee_core::math::Vec3;
use ackee_core::profile;
use ackee_ecs::World;
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, DirectionalLight, GroomData, HairCapsule, HairMaterial,
    HairPhysics, HairRenderer, HairSettings, MaterialDesc, MeshRenderer, PostSettings, Renderer,
    Tier,
};
use ackee_scene::Transform;

struct Options {
    width: u32,
    height: u32,
    frames: usize,
    strands: usize,
    children: u32,
    shadow: bool,
    cards: bool,
    downlevel: bool,
    simulate: bool,
}

fn options() -> Options {
    let mut options = Options {
        width: 1920,
        height: 1080,
        frames: 300,
        strands: 100_000,
        children: 63,
        shadow: true,
        cards: false,
        downlevel: false,
        simulate: true,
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
            "--strands" => options.strands = number(),
            "--children" => options.children = number() as u32,
            "--no-shadow" => options.shadow = false,
            "--no-simulation" => options.simulate = false,
            "--cards" => options.cards = true,
            "--downlevel" => options.downlevel = true,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// A scalp of `guides` strands over a head-sized sphere, each hanging out and down.
fn scalp(guides: usize, children: u32) -> GroomData {
    let mut groom = GroomData {
        name: "perf scalp".into(),
        children,
        clump: 0.45,
        frizz: 0.12,
        // Eighty microns at the root and twenty at the tip, which is what a human hair is.
        root_width: 0.000_08,
        tip_width: 0.000_02,
        root_colour: [0.10, 0.055, 0.03],
        tip_colour: [0.26, 0.15, 0.08],
        ..Default::default()
    };
    // A spiral rather than rings, so the guides are spread evenly over the scalp however many
    // there are (the golden-angle arrangement a sunflower has).
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    for index in 0..guides {
        // The crown down to the ear line.
        let t = (index as f32 + 0.5) / guides as f32;
        let polar = 0.12 + t.sqrt() * 1.25;
        let azimuth = index as f32 * golden;
        let out = Vec3::new(
            polar.sin() * azimuth.cos(),
            polar.cos(),
            polar.sin() * azimuth.sin(),
        );
        groom.first_point.push(groom.positions.len() as u32);
        for k in 0..8 {
            let along = k as f32 / 7.0;
            let point =
                out * (0.1 + along * 0.09) - Vec3::Y * (along * along * 0.13) + Vec3::Y * 1.6;
            groom.positions.push(point.to_array());
        }
    }
    groom
}

fn sphere(radius: f32, segments: u32, centre: Vec3) -> MeshData {
    let mut mesh = MeshData::default();
    for ring in 0..=segments {
        let polar = ring as f32 / segments as f32 * std::f32::consts::PI;
        for index in 0..=segments {
            let azimuth = index as f32 / segments as f32 * std::f32::consts::TAU;
            let normal = Vec3::new(
                polar.sin() * azimuth.cos(),
                polar.cos(),
                polar.sin() * azimuth.sin(),
            );
            mesh.positions.push((centre + normal * radius).to_array());
            mesh.normals.push(normal.to_array());
            mesh.uvs.push([
                index as f32 / segments as f32,
                ring as f32 / segments as f32,
            ]);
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

fn scene(renderer: &mut Renderer, options: &Options, guides: usize) -> World {
    let groom = scalp(guides, options.children);
    let handle = renderer.upload_groom(&groom);
    let mut world = World::new();
    // A portrait framing: the head fills the frame, which is the worst case for hair because
    // every strand is a triangle the rasterizer has to look at.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.62, 0.55).looking_at(Vec3::new(0.0, 1.6, 0.0), Vec3::Y),
        Camera {
            fov_y_radians: 36f32.to_radians(),
            near: 0.05,
            far: 20.0,
            clear_color: [0.01, 0.012, 0.016, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.45, -0.75, -0.5).normalize(), Vec3::Y),
        DirectionalLight {
            intensity: 3.0,
            ambient: [0.05, 0.055, 0.07],
            shadows: true,
            ..Default::default()
        },
    ));
    let head = renderer.upload_mesh(&sphere(0.098, 48, Vec3::new(0.0, 1.6, 0.0)));
    let skin = renderer.create_material(MaterialDesc {
        base_color: [0.78, 0.6, 0.52, 1.0],
        roughness: 0.42,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: head,
            material: skin,
        },
    ));
    let (lod_cards, lod_strands) = match options.cards {
        // Far beyond anything on screen: the whole groom draws as cards.
        true => (1e9, 2e9),
        false => (0.0, 1.0),
    };
    world.spawn_bundle((
        Transform::default(),
        HairRenderer {
            groom: handle,
            simulate: options.simulate,
            physics: HairPhysics::default(),
            // The skull, as a ragdoll would give it.
            capsules: vec![HairCapsule {
                a: Vec3::new(0.0, 1.55, 0.0),
                b: Vec3::new(0.0, 1.62, 0.0),
                radius: 0.09,
            }],
            material: HairMaterial {
                lod_cards,
                lod_strands,
                ..Default::default()
            },
            ..Default::default()
        },
    ));
    world
}

fn main() {
    let options = options();
    // Guides times children plus the guides themselves come to the strand count asked for.
    let guides = options
        .strands
        .div_ceil(options.children as usize + 1)
        .max(1);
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
    renderer.set_hair_settings(HairSettings {
        self_shadow: options.shadow,
        ..Default::default()
    });
    let world = scene(&mut renderer, &options, guides);
    let frame = |renderer: &mut Renderer| {
        let start = Instant::now();
        // A fixed tick, so the simulation advances by the same step whatever the frame took.
        renderer.step_hair(1.0 / 60.0);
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
    let stats = renderer.stats().hair;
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
        "{} ({}), {:?} tier",
        info.adapter_name, info.backend, info.tier,
    );
    println!(
        "{}x{}: {} guides x {} children = {} strands, {} points; cards {}; self-shadow {}",
        options.width,
        options.height,
        guides,
        options.children,
        stats.strands.max(stats.cards),
        stats.points,
        stats.cards,
        stats.deep_opacity,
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
    let mut hair = Duration::ZERO;
    for (name, total, count) in &passes {
        let each = *total / *count;
        if name.contains("hair") {
            hair += each;
        }
        println!("  {name:<34} {:.3} ms", ms(each));
    }
    println!(
        "hair in total: {:.3} ms against a budget of 3.000 ms",
        ms(hair),
    );
}
