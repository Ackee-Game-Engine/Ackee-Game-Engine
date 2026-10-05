//! The GPU bake against the CPU bake, on the scenes `bake.rs` and `keyframes.rs` know the
//! answers for.
//!
//! The GPU traces the CPU's paths with the CPU's random numbers, so the two differ only where
//! floating point does: GPU `sin`, `cos`, `sqrt` and division are not correctly rounded, and the
//! driver fuses multiplies and adds that Rust keeps apart. Almost every path is the same path
//! to within a few ulps. Now and then one is not: a ray that grazes a triangle's edge or a
//! box's face hits on one side and misses on the other, and from there that one path goes
//! somewhere else entirely. What a probe can differ by is therefore a little everywhere
//! ([`Tolerance::relative`]) plus a few whole paths' worth here and there
//! ([`Tolerance::paths`]), and the atmosphere adds the table it samples (`gpu/sky.rs`: a
//! fraction of a percent of the SH, more at sunset).
//!
//! The numbers were set from the differences measured on an RTX 4070 (Vulkan), with a margin
//! of about three; each test prints what it measured, so a run with `--nocapture` on another
//! GPU shows how close it came.
//!
//! Every test opens its own device, so they run under cargo-nextest (a process a test) as well
//! as under `cargo test`. Without a GPU they pass with a message, unless `ACKEE_REQUIRE_GPU=1`,
//! which makes a missing GPU a failure.

use std::path::{Path, PathBuf};

use ackee_asset::environment::CubeMap;
use ackee_asset::probes::{Probe, ProbeVolumeData};
use ackee_bake::bvh::{Bvh, Triangle};
use ackee_bake::gpu::{GpuBaker, cpu_draws};
use ackee_bake::scene::{BakeScene, DirectionalLight, LocalLight, Material, Sky};
use ackee_bake::tracer::{BakeSettings, bake_probe, bake_volume};
use ackee_bake::{BakeDevice, Baker};
use glam::Vec3;

/// The GPU, or `None` (with a message) on a machine without one.
fn gpu() -> Option<GpuBaker> {
    match GpuBaker::new() {
        Ok(gpu) => {
            println!("baking on {}", gpu.adapter_name());
            Some(gpu)
        }
        Err(reason) => {
            if std::env::var("ACKEE_REQUIRE_GPU").is_ok_and(|v| v == "1") {
                panic!("ACKEE_REQUIRE_GPU=1, but there is no GPU to bake on: {reason}");
            }
            eprintln!("skipped: no GPU to bake on ({reason})");
            None
        }
    }
}

/// How far a GPU probe may be from the CPU's.
#[derive(Debug, Clone, Copy)]
struct Tolerance {
    /// Of the probe's own brightness (its largest band-0 coefficient), on every coefficient:
    /// rounding along every path.
    relative: f32,
    /// Whole paths that may have gone elsewhere, each worth at most `path` (the brightest
    /// radiance one path can carry, in coefficient units: 4 pi / samples times it).
    paths: f32,
    /// The brightest radiance a single path can bring back, for `paths`.
    path: f32,
    /// Distances, as a share of the volume's maximum distance, on top of `paths` paths' worth
    /// (each 1 / samples of it).
    distance: f32,
    /// The largest share of probes whose validity may differ.
    validity: f32,
}

/// The differences between two bakes of the same probes, for the messages.
#[derive(Debug, Default)]
struct Measured {
    /// The largest SH difference over the probe's brightness.
    relative: f32,
    /// The largest SH difference, in units of one path's worth.
    paths: f32,
    distance: f32,
    validity: f32,
}

fn compare(
    what: &str,
    cpu: &[Probe],
    gpu: &[Probe],
    samples: u32,
    max_distance: f32,
    tolerance: Tolerance,
) {
    assert_eq!(cpu.len(), gpu.len(), "{what}: probe counts");
    let path_worth = 4.0 * std::f32::consts::PI / samples as f32 * tolerance.path;
    let mut measured = Measured::default();
    let mut validity_differs = 0;
    for (i, (c, g)) in cpu.iter().zip(gpu).enumerate() {
        let brightness = c.sh[0]
            .iter()
            .chain(&g.sh[0])
            .fold(0.0f32, |m, v| m.max(v.abs()));
        for band in 0..4 {
            for channel in 0..3 {
                let (a, b) = (c.sh[band][channel], g.sh[band][channel]);
                let error = (a - b).abs();
                assert!(error.is_finite(), "{what}: probe {i} is not finite: {g:?}");
                measured.relative = measured.relative.max(error / brightness.max(1e-6));
                measured.paths = measured.paths.max(error / path_worth.max(1e-12));
                let allowed = tolerance.relative * brightness + tolerance.paths * path_worth;
                assert!(
                    error <= allowed,
                    "{what}: probe {i} band {band} channel {channel}: CPU {a}, GPU {b} \
                     (difference {error}, allowed {allowed})\nCPU {c:?}\nGPU {g:?}"
                );
            }
        }
        let distance = (c.distance - g.distance).abs() / max_distance;
        measured.distance = measured.distance.max(distance * samples as f32);
        assert!(
            distance <= tolerance.distance + tolerance.paths / samples as f32,
            "{what}: probe {i} distance: CPU {}, GPU {}",
            c.distance,
            g.distance
        );
        if c.validity != g.validity {
            validity_differs += 1;
        }
    }
    measured.validity = validity_differs as f32 / cpu.len() as f32;
    println!(
        "{what}: {} probes, SH within {:.2e} of brightness or {:.2} paths, distance within \
         {:.2} paths, validity differs at {:.1} %",
        cpu.len(),
        measured.relative,
        measured.paths,
        measured.distance,
        measured.validity * 100.0
    );
    assert!(
        measured.validity <= tolerance.validity,
        "{what}: validity differs at {validity_differs} of {} probes",
        cpu.len()
    );
}

/// What every scene without an atmosphere is held to, from what an RTX 4070 (Vulkan)
/// measured over the scenes below:
///
/// - Rounding: the worst coefficient was 7e-7 of its probe's brightness (a few ulps of f32,
///   carried through sums of hundreds of paths). Held to 1e-5, about fifteen times that.
/// - Paths that went elsewhere: the worst probe was 2.2 paths' worth in distance and 0.14 in
///   SH -- a probe sitting exactly on a cube's face, whose rays leave along the surface and hit
///   or miss it by a rounding. Held to 4 paths in both.
/// - Validity: never differed. Held to one probe in a hundred, which is a probe whose
///   back-face count was a path or two from the limit.
const EXACT_SKY: Tolerance = Tolerance {
    relative: 1e-5,
    paths: 4.0,
    path: 0.0,
    distance: 1e-5,
    validity: 0.01,
};

fn tolerance(path: f32) -> Tolerance {
    Tolerance { path, ..EXACT_SKY }
}

fn settings(samples: u32, bounces: u32) -> BakeSettings {
    BakeSettings {
        samples,
        bounces,
        ..Default::default()
    }
}

fn grey(albedo: f32) -> Material {
    Material {
        albedo: Vec3::splat(albedo),
        emissive: Vec3::ZERO,
        double_sided: false,
    }
}

fn scene(triangles: Vec<Triangle>, materials: Vec<Material>, sky: Sky) -> BakeScene {
    BakeScene {
        bvh: Bvh::new(triangles),
        materials,
        directional: Vec::new(),
        local: Vec::new(),
        sky,
    }
}

/// A quad of two triangles facing along `normal`, centred at `center`, `size` wide.
fn quad(center: Vec3, normal: Vec3, size: f32, material: u32) -> [Triangle; 2] {
    let (u, v) = normal.any_orthonormal_pair();
    let (u, v) = if u.cross(v).dot(normal) > 0.0 {
        (u, v)
    } else {
        (v, u)
    };
    let h = size * 0.5;
    let corner = |a: f32, b: f32| center + u * a * h + v * b * h;
    [
        Triangle {
            a: corner(-1.0, -1.0),
            b: corner(1.0, -1.0),
            c: corner(1.0, 1.0),
            material,
        },
        Triangle {
            a: corner(-1.0, -1.0),
            b: corner(1.0, 1.0),
            c: corner(-1.0, 1.0),
            material,
        },
    ]
}

/// A cube of half-size `half` around `center`, faces pointing in (a room) or out (a solid).
fn cube(center: Vec3, half: f32, inward: bool, material: u32) -> Vec<Triangle> {
    [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ]
    .into_iter()
    .flat_map(|axis| {
        let normal = if inward { -axis } else { axis };
        quad(center + axis * half, normal, half * 2.0, material)
    })
    .collect()
}

/// Bakes the same volume on both and compares them.
fn both(
    what: &str,
    gpu: &mut GpuBaker,
    scene: &BakeScene,
    (min, max, counts): (Vec3, Vec3, [u32; 3]),
    settings: BakeSettings,
    tolerance: Tolerance,
) -> (ProbeVolumeData, ProbeVolumeData) {
    let cpu = bake_volume(scene, min, max, counts, settings);
    let (on_gpu, timings) = gpu
        .bake_volume_timed(scene, min, max, counts, settings)
        .unwrap();
    println!(
        "{what}: {} dispatches, the slowest {:.1} ms",
        timings.dispatches, timings.slowest_ms
    );
    assert_eq!(
        (cpu.min, cpu.max, cpu.counts),
        (on_gpu.min, on_gpu.max, on_gpu.counts)
    );
    compare(
        what,
        &cpu.probes,
        &on_gpu.probes,
        settings.samples,
        cpu.max_distance(),
        tolerance,
    );
    (cpu, on_gpu)
}

#[test]
fn the_shaders_random_numbers_are_the_cpus() {
    let Some(mut gpu) = gpu() else { return };
    for (seed, index) in [(0x00ac_ee00, 0), (0x00ac_ee00, 7), (12345, 100_000)] {
        let on_gpu = gpu.random_draws(seed, index, 4096).unwrap();
        let on_cpu = cpu_draws(seed, index, 4096);
        let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&on_gpu), bits(&on_cpu), "seed {seed}, probe {index}");
    }
}

#[test]
fn a_closed_room_matches() {
    let Some(mut gpu) = gpu() else { return };
    let room = scene(
        cube(Vec3::ZERO, 1.0, true, 0),
        vec![grey(0.8)],
        Sky::Hemisphere(Vec3::splat(5.0)),
    );
    let (cpu, on_gpu) = both(
        "closed room",
        &mut gpu,
        &room,
        (Vec3::splat(-0.6), Vec3::splat(0.6), [3, 3, 3]),
        settings(256, 3),
        tolerance(5.0),
    );
    // At the centre no light gets in (a probe nearer a corner sees the odd ray slip through
    // the seam between two walls, on both).
    assert_eq!(cpu.probes[13].sh, [[0.0; 3]; 4]);
    assert_eq!(on_gpu.probes[13].sh, [[0.0; 3]; 4]);
    // Inside a solid block every ray hits a back face.
    let solid = scene(
        cube(Vec3::ZERO, 1.0, false, 0),
        vec![grey(0.8)],
        Sky::Hemisphere(Vec3::ONE),
    );
    let (cpu, on_gpu) = both(
        "solid block",
        &mut gpu,
        &solid,
        (Vec3::splat(-0.5), Vec3::splat(0.5), [2, 2, 2]),
        settings(128, 1),
        tolerance(1.0),
    );
    assert!(cpu.probes.iter().all(|p| p.validity == 0.0));
    assert!(on_gpu.probes.iter().all(|p| p.validity == 0.0));
}

/// A white floor in sunlight under a blue hemisphere, a red wall, a lamp and a spot light.
fn sunlit_yard() -> BakeScene {
    let mut triangles = quad(Vec3::ZERO, Vec3::Y, 40.0, 0).to_vec();
    triangles.extend(quad(Vec3::new(1.0, 1.0, 0.0), Vec3::NEG_X, 4.0, 1));
    triangles.extend(cube(Vec3::new(-2.0, 0.5, 1.5), 0.5, false, 2));
    BakeScene {
        bvh: Bvh::new(triangles),
        materials: vec![
            grey(0.8),
            Material {
                albedo: Vec3::new(0.9, 0.05, 0.05),
                emissive: Vec3::ZERO,
                double_sided: false,
            },
            Material {
                albedo: Vec3::new(0.3, 0.6, 0.3),
                emissive: Vec3::ZERO,
                double_sided: true,
            },
        ],
        directional: vec![DirectionalLight {
            direction: Vec3::new(0.3, -1.0, 0.2).normalize(),
            radiance: Vec3::splat(3.0),
        }],
        local: vec![
            LocalLight {
                position: Vec3::new(-1.0, 2.0, -1.0),
                color: Vec3::new(2.0, 1.5, 1.0),
                range: 6.0,
                cone: None,
            },
            LocalLight {
                position: Vec3::new(0.0, 3.0, 2.0),
                color: Vec3::new(0.5, 0.5, 4.0),
                range: 8.0,
                cone: Some((Vec3::NEG_Y, 1.0 / (0.95 - 0.8), -0.8 / (0.95 - 0.8))),
            },
        ],
        sky: Sky::Hemisphere(Vec3::new(0.3, 0.4, 0.6)),
    }
}

/// The brightest radiance a path brings back from `sunlit_yard`: the sky's brightest, or a
/// sunlit, lamplit white bounce.
const YARD_PATH: f32 = 6.0;

#[test]
fn a_sunlit_yard_matches() {
    let Some(mut gpu) = gpu() else { return };
    let yard = sunlit_yard();
    let volume = (
        Vec3::new(-3.0, 0.5, -3.0),
        Vec3::new(3.0, 2.5, 3.0),
        [4, 3, 4],
    );
    both(
        "sunlit yard",
        &mut gpu,
        &yard,
        volume,
        settings(256, 2),
        tolerance(YARD_PATH),
    );
    both(
        "sunlit yard, direct only",
        &mut gpu,
        &yard,
        volume,
        settings(64, 0),
        tolerance(YARD_PATH),
    );
}

#[test]
fn bakes_on_one_gpu_are_the_same_bytes() {
    let Some(mut gpu) = gpu() else { return };
    let yard = sunlit_yard();
    let bake = |gpu: &mut GpuBaker| {
        gpu.bake_volume(
            &yard,
            Vec3::new(-3.0, 0.5, -3.0),
            Vec3::new(3.0, 2.5, 3.0),
            [5, 3, 5],
            settings(128, 3),
        )
        .unwrap()
    };
    let first = bake(&mut gpu);
    let bytes = |v: &ProbeVolumeData| ackee_asset::cooked::encode_light_probes(v);
    assert_eq!(
        bytes(&first),
        bytes(&bake(&mut gpu)),
        "the same device twice"
    );
    // Split into a dispatch for every 64 invocations and a group for every three probes.
    let mut fine = GpuBaker::new().unwrap();
    fine.split_finely(64, 3);
    assert_eq!(bytes(&first), bytes(&bake(&mut fine)), "split finely");
    // A second device: a new process's bake, as far as one process can tell.
    let mut again = GpuBaker::new().unwrap();
    assert_eq!(bytes(&first), bytes(&bake(&mut again)), "a second device");
    let reseeded = gpu
        .bake_volume(
            &yard,
            Vec3::new(-3.0, 0.5, -3.0),
            Vec3::new(3.0, 2.5, 3.0),
            [5, 3, 5],
            BakeSettings {
                seed: 7,
                ..settings(128, 3)
            },
        )
        .unwrap();
    assert_ne!(first, reseeded, "the seed matters");
}

#[test]
fn an_emissive_panel_matches() {
    let Some(mut gpu) = gpu() else { return };
    let mut triangles = quad(Vec3::new(0.0, 2.0, 0.0), Vec3::NEG_Y, 3.0, 0).to_vec();
    triangles.extend(quad(Vec3::ZERO, Vec3::Y, 20.0, 1));
    let panel = scene(
        triangles,
        vec![
            Material {
                albedo: Vec3::ZERO,
                emissive: Vec3::new(4.0, 3.0, 1.0),
                double_sided: false,
            },
            grey(0.7),
        ],
        Sky::None,
    );
    both(
        "emissive panel",
        &mut gpu,
        &panel,
        (
            Vec3::new(-2.0, 0.3, -2.0),
            Vec3::new(2.0, 1.7, 2.0),
            [4, 3, 4],
        ),
        settings(256, 2),
        tolerance(4.0),
    );
    // One probe, at the configuration `bake.rs` checks the panel's brightness with.
    let cpu = bake_probe(&panel, Vec3::new(0.0, 1.0, 0.0), 10.0, 0, settings(4096, 1));
    let on_gpu = gpu
        .bake_probe(&panel, Vec3::new(0.0, 1.0, 0.0), 10.0, 0, settings(4096, 1))
        .unwrap();
    compare(
        "emissive panel, one probe",
        &[cpu],
        &[on_gpu],
        4096,
        10.0,
        tolerance(4.0),
    );
}

/// A cube map with a bright patch, a horizon and a dark ground, so its SH has all four bands.
fn environment() -> CubeMap {
    CubeMap::from_fn(16, |d| {
        let sun = Vec3::new(0.4, 0.7, -0.6).normalize();
        let glow = d.dot(sun).max(0.0).powi(16) * 6.0;
        let sky = if d.y > 0.0 {
            Vec3::new(0.3, 0.5, 0.9) * (0.5 + d.y)
        } else {
            Vec3::new(0.15, 0.12, 0.1)
        };
        sky + Vec3::splat(glow)
    })
}

#[test]
fn an_environment_sky_matches() {
    let Some(mut gpu) = gpu() else { return };
    let mut triangles = quad(Vec3::ZERO, Vec3::Y, 30.0, 0).to_vec();
    triangles.extend(cube(Vec3::new(1.5, 1.0, 0.0), 1.0, false, 0));
    let mut lit = scene(
        triangles,
        vec![grey(0.6)],
        Sky::Environment(environment(), 1.5),
    );
    lit.directional.push(DirectionalLight {
        direction: -Vec3::new(0.4, 0.7, -0.6).normalize(),
        radiance: Vec3::splat(2.0),
    });
    both(
        "environment sky",
        &mut gpu,
        &lit,
        (
            Vec3::new(-3.0, 0.5, -3.0),
            Vec3::new(3.0, 3.0, 3.0),
            [4, 3, 4],
        ),
        settings(256, 2),
        tolerance(1.5 * 7.0),
    );
}

/// The procedural sky: the GPU samples a table of it (`gpu/sky.rs`), so it is held to the
/// table's error as well as the rounding. Measured on an RTX 4070 (Vulkan): 0.04 % of a
/// probe's brightness with the sun 35 degrees up, and 0.22 % with it 3 degrees up, where the
/// sky's gradients are steepest (most of it from the floor's bounces looking along the bright
/// horizon under the sun). Held to 0.75 %, about three times the worst.
#[test]
fn an_atmosphere_sky_matches() {
    let Some(mut gpu) = gpu() else { return };
    for elevation in [35f32, 3.0] {
        let e = elevation.to_radians();
        let sun = Vec3::new(e.cos() * 0.6, e.sin(), e.cos() * -0.8);
        let mut triangles = quad(Vec3::ZERO, Vec3::Y, 30.0, 0).to_vec();
        triangles.extend(cube(Vec3::new(1.5, 1.0, 0.0), 1.0, false, 0));
        let colour = Vec3::new(1.0, 0.96, 0.9) * 2.0;
        let mut outdoors = scene(
            triangles,
            vec![grey(0.5)],
            Sky::Atmosphere {
                air: Box::default(),
                altitude_km: 0.2,
                sun,
                sun_colour: colour,
            },
        );
        outdoors.directional.push(DirectionalLight {
            direction: -sun,
            radiance: colour,
        });
        // A path's worth: the sky's brightest radiance away from the sun's halo.
        both(
            &format!("atmosphere sky, sun {elevation} degrees up"),
            &mut gpu,
            &outdoors,
            (
                Vec3::new(-3.0, 0.5, -3.0),
                Vec3::new(3.0, 3.0, 3.0),
                [3, 2, 3],
            ),
            settings(64, 1),
            Tolerance {
                relative: 7.5e-3,
                ..tolerance(colour.x * 0.3)
            },
        );
    }
}

/// A volume big enough to be split into several dispatches, and an empty scene.
#[test]
fn many_probes_and_an_empty_scene() {
    let Some(mut gpu) = gpu() else { return };
    let yard = sunlit_yard();
    let (_, on_gpu) = both(
        "many probes",
        &mut gpu,
        &yard,
        (
            Vec3::new(-8.0, 0.5, -8.0),
            Vec3::new(8.0, 3.0, 8.0),
            [48, 4, 48],
        ),
        settings(64, 2),
        tolerance(YARD_PATH),
    );
    assert_eq!(on_gpu.probes.len(), 48 * 4 * 48);

    // Nothing to hit: the sky alone, and with no sky, nothing.
    for sky in [Sky::Hemisphere(Vec3::new(1.0, 0.8, 0.6)), Sky::None] {
        let empty = scene(Vec::new(), Vec::new(), sky);
        let (cpu, on_gpu) = both(
            "empty scene",
            &mut gpu,
            &empty,
            (Vec3::splat(-1.0), Vec3::splat(1.0), [2, 2, 2]),
            settings(128, 2),
            tolerance(1.0),
        );
        for (c, g) in cpu.probes.iter().zip(&on_gpu.probes) {
            assert_eq!(c.distance, g.distance, "every ray misses");
            assert_eq!(g.validity, 1.0);
        }
    }
    // No probes at all.
    let empty = scene(Vec::new(), Vec::new(), Sky::None);
    let none = gpu
        .bake_probes_timed(&empty, &[], settings(64, 2))
        .unwrap()
        .0;
    assert!(none.is_empty());
}

/// `keyframes.rs`'s scene: a sun the clock turns over a floor, baked at three hours through
/// [`Baker`], the way `ackee bake --gpu` bakes it.
const LEVEL: &str = r#"(
    entities: [
        (
            transform: (rotation: (-45.0, 0.0, 0.0)),
            directional_light: Some((intensity: 3.0, ambient: (0.02, 0.02, 0.03), shadows: true, sun: true)),
        ),
        (
            transform: (scale: (40.0, 1.0, 40.0)),
            mesh: Some(Plane(uv_repeat: 1.0)),
            material: Some((base_color: (0.8, 0.8, 0.8, 1.0), roughness: 1.0)),
        ),
        (
            transform: (translation: (2.0, 1.0, 0.0)),
            mesh: Some(Cube),
            material: Some((base_color: (0.7, 0.3, 0.2, 1.0))),
        ),
        (
            name: Some("Day probes"),
            transform: (translation: (0.0, 1.0, 0.0)),
            light_probes: Some((
                size: (4.0, 2.0, 4.0), spacing: 2.0, samples: 128, bounces: 2,
                file: "lighting/day.probes", times: [6.0, 12.0, 18.0],
            )),
        ),
    ],
)"#;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee-gpu-bake-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn keyframed_hours_match() {
    let Some(_) = gpu() else { return };
    let dir = scratch("keyframes");
    let level = dir.join("level.ron");
    std::fs::write(&level, LEVEL).unwrap();
    let file = ackee_scene::format::SceneFile::load(&level).unwrap();
    let cpu = Baker::cpu().bake_scene(&file, &dir).unwrap();
    let mut baker = Baker::new(BakeDevice::Gpu).unwrap();
    assert_eq!(baker.device(), BakeDevice::Gpu);
    let on_gpu = baker.bake_scene(&file, &dir).unwrap();
    assert_eq!(cpu.len(), 3);
    assert_eq!(on_gpu.len(), 3);
    for (c, g) in cpu.iter().zip(&on_gpu) {
        assert_eq!((&c.path, c.hour), (&g.path, g.hour));
        compare(
            &format!("keyframe {:?}", c.hour),
            &c.data.probes,
            &g.data.probes,
            128,
            c.data.max_distance(),
            tolerance(3.0),
        );
    }
    // Nothing is written until asked.
    assert!(!dir.join("lighting").exists());
    let written = baker.bake_scene_file(&level).unwrap();
    assert_eq!(written, on_gpu, "a GPU bake repeats");
    assert!(Path::new(&written[0].path).is_file());
    let _ = std::fs::remove_dir_all(&dir);
}
