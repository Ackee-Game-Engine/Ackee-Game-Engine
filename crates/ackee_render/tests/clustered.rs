//! Clustered forward shading: the compute-culled cluster lists (Full tier) match the CPU-binned
//! ones exactly, and Full and Downlevel frames agree.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set. The Full-tier comparisons are skipped on Downlevel-only GPUs.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_render::clustered::{CLUSTER_COUNT, DOWNLEVEL_LIGHTS, DOWNLEVEL_LIGHTS_PER_CLUSTER};
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, PointLight, RenderError, Renderer,
    SpotLight, Tier,
};
use ackee_scene::Transform;

fn headless_renderer(width: u32, height: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(width, height)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A small deterministic generator (xorshift), so the scene is the same every run.
struct Random(u64);

impl Random {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }

    fn range(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.next()
    }
}

/// A dim night scene: a 60 m floor, a camera looking across it, and `count` point and spot
/// lights scattered over it with ranges up to `max_range`.
fn night_market(renderer: &mut Renderer, count: usize, max_range: f32) -> World {
    let floor = renderer.upload_mesh(&MeshData::plane(60.0, 1.0));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.6, 0.6, 1.0],
        roughness: 0.7,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 6.0, 24.0).looking_at(Vec3::new(0.0, 0.0, -4.0), Vec3::Y),
        Camera {
            far: 120.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.4), Vec3::Y),
        DirectionalLight {
            intensity: 0.02,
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
    for i in 0..12 {
        world.spawn_bundle((
            Transform::from_xyz(-22.0 + 4.0 * i as f32, 0.5, -6.0 + (i % 3) as f32 * 5.0),
            MeshRenderer {
                mesh: cube,
                material,
            },
        ));
    }
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for i in 0..count {
        let position = Vec3::new(
            random.range(-28.0, 28.0),
            random.range(0.3, 4.0),
            random.range(-28.0, 20.0),
        );
        let color = [
            random.range(0.4, 1.0),
            random.range(0.3, 1.0),
            random.range(0.2, 1.0),
        ];
        let range = random.range(1.5, max_range);
        if i % 3 == 0 {
            let tilt = Quat::from_rotation_x(-random.range(1.0, 1.5))
                * Quat::from_rotation_z(random.range(-0.5, 0.5));
            let outer = random.range(0.3, 0.8);
            world.spawn_bundle((
                Transform {
                    translation: position,
                    rotation: tilt,
                    ..Default::default()
                },
                SpotLight {
                    color,
                    intensity: random.range(200.0, 2000.0),
                    range,
                    inner_angle: outer * 0.6,
                    outer_angle: outer,
                    shadows: false,
                    ..Default::default()
                },
            ));
        } else {
            world.spawn_bundle((
                Transform::from_translation(position),
                PointLight {
                    color,
                    intensity: random.range(500.0, 5000.0),
                    range,
                    shadows: false,
                    ..Default::default()
                },
            ));
        }
    }
    world
}

#[test]
fn compute_culled_cluster_lists_match_the_cpu_binning() {
    let Some(mut renderer) = headless_renderer(640, 360) else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: the GPU has no Full tier");
        return;
    }
    let world = night_market(&mut renderer, 1500, 8.0);
    renderer.render_world(&world).unwrap();
    let lights = renderer.stats().local_lights;
    assert!(lights > 1000, "most lights reach the view: {lights}");
    let gpu = renderer
        .light_clusters_gpu()
        .expect("the Full tier culls on the GPU");
    let cpu = renderer.light_clusters_cpu().unwrap();
    assert_eq!(gpu.per_cluster, cpu.per_cluster);
    let mismatched: Vec<usize> = (0..CLUSTER_COUNT)
        .filter(|&c| gpu.lights(c) != cpu.lights(c))
        .collect();
    assert!(
        mismatched.is_empty(),
        "{} of {CLUSTER_COUNT} clusters differ, first {:?}: gpu {:?} cpu {:?}",
        mismatched.len(),
        mismatched.first(),
        mismatched.first().map(|&c| gpu.lights(c)),
        mismatched.first().map(|&c| cpu.lights(c)),
    );
    let assigned: u32 = cpu.counts.iter().sum();
    assert!(
        assigned > lights,
        "lights land in several clusters: {assigned}"
    );
}

/// Mean structural similarity of two images' luminance over 8×8 windows.
fn ssim(a: &ImageData, b: &ImageData) -> f64 {
    let luma = |image: &ImageData, x: u32, y: u32| {
        let p = image.pixel(x, y);
        0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
    };
    let (c1, c2) = ((0.01 * 255.0f64).powi(2), (0.03 * 255.0f64).powi(2));
    let mut total = 0.0;
    let mut windows = 0;
    for wy in (0..a.height - 8).step_by(8) {
        for wx in (0..a.width - 8).step_by(8) {
            let (mut ma, mut mb, mut va, mut vb, mut cov) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for y in wy..wy + 8 {
                for x in wx..wx + 8 {
                    ma += luma(a, x, y);
                    mb += luma(b, x, y);
                }
            }
            ma /= 64.0;
            mb /= 64.0;
            for y in wy..wy + 8 {
                for x in wx..wx + 8 {
                    let (da, db) = (luma(a, x, y) - ma, luma(b, x, y) - mb);
                    va += da * da;
                    vb += db * db;
                    cov += da * db;
                }
            }
            let (va, vb, cov) = (va / 63.0, vb / 63.0, cov / 63.0);
            total += ((2.0 * ma * mb + c1) * (2.0 * cov + c2))
                / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            windows += 1;
        }
    }
    total / f64::from(windows)
}

#[test]
fn full_and_downlevel_frames_agree() {
    let Some(mut renderer) = headless_renderer(640, 360) else {
        return;
    };
    // Within the Downlevel budget, with ranges short enough to keep every cluster under its
    // list capacity.
    let world = night_market(&mut renderer, 200, 3.0);
    let full_tier = renderer.caps().tier == Tier::Full;
    renderer.render_world(&world).unwrap();
    let first = renderer.read_pixels().unwrap();
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        first
            .save_png(std::path::PathBuf::from(dir).join("clustered_lights.png"))
            .unwrap();
    }
    let busiest = renderer
        .light_clusters_cpu()
        .map(|c| c.counts.into_iter().max().unwrap_or(0))
        .unwrap();
    assert!(
        busiest as usize <= DOWNLEVEL_LIGHTS_PER_CLUSTER,
        "{busiest}"
    );
    renderer.set_tier(Tier::Downlevel).unwrap();
    renderer.render_world(&world).unwrap();
    let downlevel = renderer.read_pixels().unwrap();
    let similarity = ssim(&first, &downlevel);
    assert!(similarity >= 0.98, "SSIM {similarity}");
    if full_tier {
        renderer.set_tier(Tier::Full).unwrap();
    }
}

#[test]
fn each_tier_keeps_the_nearest_lights_within_its_budget() {
    let Some(mut renderer) = headless_renderer(320, 180) else {
        return;
    };
    let world = night_market(&mut renderer, 2000, 3.0);
    let full_tier = renderer.caps().tier == Tier::Full;
    if full_tier {
        renderer.render_world(&world).unwrap();
        assert!(renderer.stats().local_lights > 1000);
        renderer.set_tier(Tier::Downlevel).unwrap();
    }
    renderer.render_world(&world).unwrap();
    assert_eq!(renderer.stats().local_lights as usize, DOWNLEVEL_LIGHTS);
    if full_tier {
        renderer.set_tier(Tier::Full).unwrap();
    }
}
