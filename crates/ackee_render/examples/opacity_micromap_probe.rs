//! What opacity micromaps (Phase 28h) take off the traced passes over foliage, for
//! `docs/perf.md`: the same foliage scene three ways —
//!
//! - **before 28h**: every BLAS unmarked, so every candidate of every material reaches the
//!   shader (`ACKEE_RAY_OPAQUE_GEOMETRY=off`, which this sets for that run);
//! - **step 0**: opaque materials' geometry marked opaque, masked ones alpha tested at every
//!   candidate (the engine with micromaps off, or on a GPU without them);
//! - **step 0 + micromaps**: the masked cards traced through the micromaps baked from them.
//!
//! The scene is a mirror-wet floor under trees of leaf cards — `--trees` of them, each a trunk
//! and `--cards` masked quads cut from a leaf atlas — with traced reflections and DDGI probes on.
//! The leaf atlas is `--texture` texels square with its mip chain, so the traced alpha test
//! samples its mip 8 as the engine does (`--no-mips` uploads it without, which the shader then
//! samples at full size: the case where a micromap has the most detail to decide).
//!
//! Each run is warmed up and then timed; the GPU passes that trace are printed as frame time
//! and frame rate, with the candidates a fan of rays through the canopy gives the shader
//! (`Renderer::trace_rays`).
//!
//! ```text
//! cargo run --release -p ackee_render --example opacity_micromap_probe -- [--width 1920]
//!     [--height 1080] [--warmup 60] [--frames 300] [--trees 48] [--cards 160]
//!     [--texture 2048] [--no-mips]
//! ```
//!
//! `WGPU_BACKEND=dx12` (with DXC 1.9 and the Agility SDK 1.619: `ACKEE_DXC_DIR`,
//! `ACKEE_AGILITY_DIR`) measures D3D12.
#![expect(
    unsafe_code,
    reason = "the run before 28h sets the environment variable the ray scene reads when made"
)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use ackee_asset::{ColorSpace, ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_core::profile;
use ackee_ecs::World;
use ackee_geometry::micromap::{AlphaPlane, BakeInput, BakeSettings, MaterialKey, bake};
use ackee_render::mega_geometry::Ray;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MaterialTemplate, MaterialTexture, MeshRenderer,
    OpacityMicromapBinding, PostSettings, ProbeSettings, ReflectionMode, Reflections, Renderer,
    TextureOptions, allow_opacity_micromaps,
};
use ackee_scene::Transform;

struct Options {
    width: u32,
    height: u32,
    warmup: usize,
    frames: usize,
    trees: usize,
    cards: usize,
    texture: u32,
    mips: bool,
}

fn options() -> Options {
    let mut options = Options {
        width: 1920,
        height: 1080,
        warmup: 60,
        frames: 300,
        trees: 48,
        cards: 160,
        texture: 2048,
        mips: true,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--no-mips" {
            options.mips = false;
            continue;
        }
        let value: u32 = args
            .next()
            .and_then(|value| value.parse().ok())
            .unwrap_or_else(|| panic!("{arg} wants a number"));
        match arg.as_str() {
            "--width" => options.width = value,
            "--height" => options.height = value,
            "--warmup" => options.warmup = value as usize,
            "--frames" => options.frames = value as usize,
            "--trees" => options.trees = value as usize,
            "--cards" => options.cards = value as usize,
            "--texture" => options.texture = value,
            other => panic!("unknown option {other}"),
        }
    }
    options
}

/// A deterministic pseudo-random sequence.
struct Lcg(u64);

impl Lcg {
    fn unit(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// A leaf-cluster atlas: a dozen lobed leaves scattered over a transparent square, as a card of
/// a broadleaf canopy is painted.
fn atlas(size: u32) -> ImageData {
    let mut random = Lcg(11);
    let leaves: Vec<(f32, f32, f32, f32)> = (0..12)
        .map(|_| {
            (
                0.15 + random.unit() * 0.7,
                0.15 + random.unit() * 0.7,
                0.08 + random.unit() * 0.1,
                random.unit() * std::f32::consts::TAU,
            )
        })
        .collect();
    let mut rgba8 = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let (u, v) = (
                (x as f32 + 0.5) / size as f32,
                (y as f32 + 0.5) / size as f32,
            );
            let mut alpha = 0.0f32;
            for &(cx, cy, radius, angle) in &leaves {
                let (dx, dy) = (u - cx, v - cy);
                let (s, c) = angle.sin_cos();
                let (along, across) = (dx * c + dy * s, -dx * s + dy * c);
                // A leaf: an ellipse twice as long as it is wide, with a notched edge.
                let r = ((along / radius).powi(2) + (across / (radius * 0.5)).powi(2)).sqrt();
                let edge = 1.0 + 0.08 * (along.atan2(across) * 9.0).sin();
                alpha = alpha.max(((edge - r) * 30.0).clamp(0.0, 1.0));
            }
            let at = ((y * size + x) * 4) as usize;
            rgba8[at..at + 4].copy_from_slice(&[52, 118, 44, (alpha * 255.0) as u8]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Before,
    Step0,
    Micromaps,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Before => "before 28h",
            Self::Step0 => "step 0",
            Self::Micromaps => "step 0 + micromaps",
        }
    }
}

struct Scene {
    world: World,
    rays: Vec<Ray>,
}

fn scene(renderer: &mut Renderer, options: &Options, micromaps: bool) -> Scene {
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        reflections: Some(Reflections {
            mode: ReflectionMode::RayTraced,
            ..Default::default()
        }),
        ..Default::default()
    });
    renderer.set_probe_settings(ProbeSettings {
        enabled: true,
        spacing: 2.0,
    });
    let mut world = World::new();
    let eye = Vec3::new(0.0, 1.7, 7.0);
    world.spawn_bundle((
        Transform::from_translation(eye).looking_at(Vec3::new(0.0, 2.0, 0.0), Vec3::Y),
        Camera {
            far: 200.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
        DirectionalLight::default(),
    ));
    let floor = renderer.upload_mesh(&MeshData::plane(80.0, 1.0));
    let wet = renderer.create_material(MaterialDesc {
        base_color: [0.3, 0.3, 0.3, 1.0],
        metallic: 0.0,
        roughness: 0.08,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: wet,
        },
    ));
    let trunk = renderer.upload_mesh(&MeshData::capsule(0.18, 1.6, 12, 3));
    let bark = renderer.create_material(MaterialDesc {
        base_color: [0.35, 0.25, 0.18, 1.0],
        roughness: 0.9,
        ..Default::default()
    });
    let image = atlas(options.texture);
    let texture = renderer.upload_texture_with(
        &image,
        TextureOptions {
            mipmaps: options.mips,
            color_space: ColorSpace::Srgb,
        },
    );
    let cutoff = 0.5;
    let leaf = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Masked,
        alpha_cutoff: cutoff,
        base_color: [1.0, 1.0, 1.0, 1.0],
        base_color_texture: Some(MaterialTexture { texture, uv_set: 0 }),
        double_sided: true,
        roughness: 0.6,
        ..Default::default()
    });
    let card = MeshData::plane(1.0, 1.0);
    let mesh = renderer.upload_mesh(&card);
    if micromaps {
        let chain = match options.mips {
            true => image.mip_chain(ColorSpace::Srgb),
            false => vec![image.clone()],
        };
        let levels = chain.len() as u32;
        let level = &chain[AlphaPlane::level_for(levels) as usize];
        let plane = AlphaPlane::from_rgba8(level.width, level.height, &level.rgba8);
        let started = Instant::now();
        let micromap = bake(
            &BakeInput {
                uvs: &card.uvs,
                indices: &card.indices,
                alpha: Some(&plane),
                base_alpha: 1.0,
                cutoff,
            },
            &BakeSettings::default(),
        );
        println!(
            "baked the card at {}x{} texels (level {} of {levels}) in {:.2} ms: {:?}",
            plane.width,
            plane.height,
            AlphaPlane::level_for(levels),
            started.elapsed().as_secs_f64() * 1000.0,
            micromap.stats()
        );
        renderer.set_opacity_micromap(
            mesh,
            &card,
            Some(OpacityMicromapBinding {
                micromap: Arc::new(micromap),
                texture: Some(texture),
                key: MaterialKey::new(
                    Some(&plane),
                    (image.width, image.height, levels),
                    0,
                    cutoff,
                    1.0,
                ),
            }),
        );
    }
    let mut random = Lcg(5);
    let side = (options.trees as f32).sqrt().ceil() as usize;
    for tree in 0..options.trees {
        let base = Vec3::new(
            (tree % side) as f32 * 3.0 - side as f32 * 1.5 + random.unit(),
            0.0,
            -((tree / side) as f32) * 3.0 + random.unit(),
        );
        world.spawn_bundle((
            Transform::from_translation(base + Vec3::Y * 1.8),
            MeshRenderer {
                mesh: trunk,
                material: bark,
            },
        ));
        for _ in 0..options.cards {
            // A crown: cards on a sphere of 1.6 m around a point above the trunk, facing every
            // which way.
            let direction = Vec3::new(
                random.unit() * 2.0 - 1.0,
                random.unit() * 2.0 - 1.0,
                random.unit() * 2.0 - 1.0,
            )
            .normalize_or_zero();
            world.spawn_bundle((
                Transform {
                    translation: base + Vec3::Y * 3.6 + direction * (0.4 + random.unit() * 1.2),
                    rotation: Quat::from_rotation_y(random.unit() * std::f32::consts::TAU)
                        * Quat::from_rotation_x(random.unit() * std::f32::consts::PI),
                    scale: Vec3::splat(0.8 + random.unit() * 0.4),
                },
                MeshRenderer {
                    mesh,
                    material: leaf,
                },
            ));
        }
    }
    // Rays from the eye through the canopy, and up through it from the floor, as reflections
    // and probes cast them.
    let mut rays = Vec::new();
    for y in 0..64 {
        for x in 0..128 {
            let target = Vec3::new(x as f32 / 128.0 * 24.0 - 12.0, y as f32 / 64.0 * 6.0, -6.0);
            rays.push(Ray {
                origin: eye.to_array(),
                tmin: 0.0,
                direction: (target - eye).normalize().to_array(),
                tmax: 100.0,
            });
            let floor = Vec3::new(
                x as f32 / 128.0 * 20.0 - 10.0,
                0.05,
                -(y as f32) / 64.0 * 16.0,
            );
            rays.push(Ray {
                origin: floor.to_array(),
                tmin: 0.0,
                direction: Vec3::new(0.2, 1.0, -0.1).normalize().to_array(),
                tmax: 100.0,
            });
        }
    }
    Scene { world, rays }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// A time as both a frame time and a frame rate, as `docs/perf.md` reports them.
fn both(duration: Duration) -> String {
    let ms = ms(duration);
    format!("{ms:.3} ms ({:.0} fps)", 1000.0 / ms.max(1e-6))
}

struct Measured {
    mode: Mode,
    frame: Duration,
    passes: Vec<(String, Duration)>,
    candidates: u64,
    hits: usize,
    rays: usize,
}

fn measure(mode: Mode, options: &Options) -> Option<Measured> {
    if mode == Mode::Before {
        // SAFETY: before any renderer of this run is made, on the only thread that reads it.
        unsafe { std::env::set_var("ACKEE_RAY_OPAQUE_GEOMETRY", "off") };
    }
    allow_opacity_micromaps(mode == Mode::Micromaps);
    let made = pollster::block_on(Renderer::headless(options.width, options.height));
    allow_opacity_micromaps(false);
    // SAFETY: as above.
    unsafe { std::env::remove_var("ACKEE_RAY_OPAQUE_GEOMETRY") };
    let mut renderer = made.expect("a GPU adapter");
    if !renderer.caps().ray_query {
        println!("{} has no ray queries", renderer.info().adapter_name);
        return None;
    }
    if mode == Mode::Micromaps && !renderer.caps().opacity_micromaps {
        println!(
            "no opacity micromaps: {}",
            renderer.why_no_opacity_micromaps().unwrap_or("unknown")
        );
        return None;
    }
    let scene = scene(&mut renderer, options, mode == Mode::Micromaps);
    let scope = renderer
        .device()
        .push_error_scope(wgpu::ErrorFilter::Validation);
    let frame = |renderer: &mut Renderer| {
        let start = Instant::now();
        renderer
            .render_world(&scene.world)
            .expect("the frame renders");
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
    if let Some(error) = pollster::block_on(scope.pop()) {
        panic!("{} raised a validation error: {error}", mode.name());
    }
    let stats = renderer.stats();
    if mode == Mode::Micromaps {
        assert!(
            stats.opacity_micromaps.meshes > 0,
            "the cards trace through their micromap"
        );
    }
    let mut passes: Vec<(String, Duration, u32)> = Vec::new();
    for record in profile::frames() {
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
    let traced = renderer
        .trace_rays(&scene.rays)
        .expect("the renderer traces");
    times.sort();
    Some(Measured {
        mode,
        frame: times[times.len() / 2],
        passes: passes
            .into_iter()
            .map(|(name, total, count)| (name, total / count))
            .collect(),
        candidates: traced.iter().map(|hit| u64::from(hit.candidates)).sum(),
        hits: traced.iter().filter(|hit| hit.is_hit()).count(),
        rays: traced.len(),
    })
}

fn main() {
    let options = options();
    println!(
        "{} trees of {} cards, a {}-texel atlas {}, {}x{}",
        options.trees,
        options.cards,
        options.texture,
        if options.mips {
            "with mips"
        } else {
            "without mips"
        },
        options.width,
        options.height
    );
    let measured: Vec<Measured> = [Mode::Before, Mode::Step0, Mode::Micromaps]
        .into_iter()
        .filter_map(|mode| measure(mode, &options))
        .collect();
    let traced = [
        "GPU ray-traced reflections",
        "GPU probe update",
        "GPU build acceleration structures",
    ];
    for run in &measured {
        println!("\n{}: frame (median) {}", run.mode.name(), both(run.frame));
        println!(
            "  {} rays, {} hits, {} candidates ({:.2} a ray)",
            run.rays,
            run.hits,
            run.candidates,
            run.candidates as f64 / run.rays as f64
        );
        let mut total = Duration::ZERO;
        for name in traced {
            if let Some((_, time)) = run.passes.iter().find(|(pass, _)| pass == name) {
                println!("  {name}: {}", both(*time));
                if name != "GPU build acceleration structures" {
                    total += *time;
                }
            }
        }
        println!("  traced passes: {}", both(total));
        let gpu: Duration = run.passes.iter().map(|(_, time)| *time).sum();
        println!("  GPU total: {}", both(gpu));
        if std::env::var_os("ACKEE_PROBE_PASSES").is_some() {
            for (name, time) in &run.passes {
                println!("    {name}: {}", both(*time));
            }
        }
    }
}
