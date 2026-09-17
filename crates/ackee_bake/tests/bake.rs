//! Light baking against scenes whose answers are known: open skies, closed rooms, colored
//! walls, glowing surfaces and whole scene files.

use std::path::Path;

use ackee_asset::probes::{Probe, ProbeVolumeData};
use ackee_bake::bvh::{Bvh, Triangle};
use ackee_bake::scene::{BakeScene, DirectionalLight, LocalLight, Material, Sky, gather};
use ackee_bake::tracer::{BakeSettings, bake_probe, bake_volume};
use ackee_bake::{bake_scene, bake_scene_file};
use ackee_scene::format::SceneFile;
use glam::Vec3;

fn scene(triangles: Vec<Triangle>, materials: Vec<Material>, sky: Sky) -> BakeScene {
    BakeScene {
        bvh: Bvh::new(triangles),
        materials,
        directional: Vec::new(),
        local: Vec::new(),
        sky,
    }
}

fn grey(albedo: f32) -> Material {
    Material {
        albedo: Vec3::splat(albedo),
        emissive: Vec3::ZERO,
        double_sided: false,
    }
}

/// A quad of two triangles facing along `normal`, centered at `center`, `size` wide.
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

fn settings(samples: u32, bounces: u32) -> BakeSettings {
    BakeSettings {
        samples,
        bounces,
        ..Default::default()
    }
}

fn close(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

#[test]
fn an_open_sky_gives_the_hemisphere_ambient_light() {
    let open = scene(Vec::new(), Vec::new(), Sky::Hemisphere(Vec3::ONE));
    let probe = bake_probe(&open, Vec3::ZERO, 10.0, 0, settings(8192, 2));
    // The sky is 0.6 + 0.4 y: irradiance / π is 0.6 + 0.4 * (2/3) n.y.
    for (normal, expected) in [(Vec3::Y, 0.8667), (Vec3::NEG_Y, 0.3333), (Vec3::X, 0.6)] {
        let e = probe.irradiance(normal);
        assert!(close(e.x, expected, 0.03), "{normal}: {e} vs {expected}");
    }
    assert_eq!(probe.validity, 1.0);
    assert_eq!(probe.distance, 10.0, "nothing hit: the maximum distance");

    let uniform = scene(Vec::new(), Vec::new(), Sky::Hemisphere(Vec3::ZERO));
    assert_eq!(
        bake_probe(&uniform, Vec3::ZERO, 10.0, 0, settings(64, 2)).sh,
        [[0.0; 3]; 4]
    );
}

#[test]
fn a_closed_room_keeps_the_sky_out() {
    let room = scene(
        cube(Vec3::ZERO, 1.0, true, 0),
        vec![grey(0.8)],
        Sky::Hemisphere(Vec3::splat(5.0)),
    );
    let probe = bake_probe(&room, Vec3::ZERO, 10.0, 0, settings(512, 3));
    assert_eq!(probe.sh, [[0.0; 3]; 4], "no light gets in");
    assert_eq!(probe.validity, 1.0, "the walls face the probe");
    assert!(
        (1.0..1.6).contains(&probe.distance),
        "walls 1 to 1.7 m away: {}",
        probe.distance
    );

    // Inside a solid block, the rays hit back faces: the probe is marked invalid.
    let solid = scene(
        cube(Vec3::ZERO, 1.0, false, 0),
        vec![grey(0.8)],
        Sky::Hemisphere(Vec3::ONE),
    );
    assert_eq!(
        bake_probe(&solid, Vec3::ZERO, 10.0, 0, settings(128, 1)).validity,
        0.0
    );
}

/// A white floor in sunlight and a red wall to the probe's +X side, facing it.
fn red_wall() -> BakeScene {
    let mut triangles = quad(Vec3::ZERO, Vec3::Y, 40.0, 0).to_vec();
    triangles.extend(quad(Vec3::new(1.0, 1.0, 0.0), Vec3::NEG_X, 4.0, 1));
    BakeScene {
        bvh: Bvh::new(triangles),
        materials: vec![
            grey(0.8),
            Material {
                albedo: Vec3::new(0.9, 0.05, 0.05),
                emissive: Vec3::ZERO,
                double_sided: false,
            },
        ],
        directional: vec![DirectionalLight {
            direction: Vec3::new(0.3, -1.0, 0.0).normalize(),
            radiance: Vec3::splat(3.0),
        }],
        local: Vec::new(),
        sky: Sky::None,
    }
}

#[test]
fn light_bounces_off_colored_walls() {
    let scene = red_wall();
    let probe = bake_probe(&scene, Vec3::new(0.0, 1.0, 0.0), 10.0, 0, settings(4096, 2));
    let toward_wall = probe.irradiance(Vec3::X);
    let away = probe.irradiance(Vec3::NEG_X);
    assert!(
        toward_wall.x > 2.0 * toward_wall.y,
        "the wall reflects red: {toward_wall}"
    );
    assert!(toward_wall.x > away.x, "{toward_wall} vs {away}");
    let from_below = probe.irradiance(Vec3::NEG_Y);
    assert!(
        from_below.y > 0.3 && from_below.y > probe.irradiance(Vec3::Y).y,
        "the sunlit floor lights the probe from below: {from_below}"
    );

    // No bounces: the probe sees the lit surfaces, but the wall's red doesn't reach the
    // floor it sees.
    let direct_only = bake_probe(&scene, Vec3::new(0.0, 1.0, 0.0), 10.0, 0, settings(4096, 0));
    assert!(direct_only.irradiance(Vec3::NEG_Y).y < from_below.y);
}

#[test]
fn glowing_surfaces_and_local_lights_light_probes() {
    let glow = scene(
        quad(Vec3::new(0.0, 2.0, 0.0), Vec3::NEG_Y, 50.0, 0).to_vec(),
        vec![Material {
            albedo: Vec3::ZERO,
            emissive: Vec3::new(0.0, 2.0, 0.0),
            double_sided: false,
        }],
        Sky::None,
    );
    let probe = bake_probe(&glow, Vec3::ZERO, 10.0, 0, settings(4096, 1));
    let up = probe.irradiance(Vec3::Y);
    assert!(
        close(up.y, 2.0, 0.15) && up.x == 0.0,
        "a glowing ceiling: {up}"
    );

    // A point light above a floor: the floor's direct light matches the renderer's formula.
    let mut lamp = scene(
        quad(Vec3::ZERO, Vec3::Y, 20.0, 0).to_vec(),
        vec![grey(1.0)],
        Sky::None,
    );
    lamp.local.push(LocalLight {
        position: Vec3::new(0.0, 2.0, 0.0),
        color: Vec3::ONE,
        range: 10.0,
        cone: None,
    });
    let light = lamp.direct_light(Vec3::new(0.0, 0.001, 0.0), Vec3::Y);
    let ratio = (2.0f32 * 2.0) / 100.0;
    let expected = (1.0 - ratio * ratio).powi(2) / 4.0;
    assert!(close(light.x, expected, 1e-3), "{light} vs {expected}");
}

#[test]
fn bakes_are_the_same_on_any_number_of_threads() {
    let scene = red_wall();
    let bake = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                bake_volume(
                    &scene,
                    Vec3::new(-2.0, 0.5, -2.0),
                    Vec3::new(2.0, 2.5, 2.0),
                    [4, 3, 4],
                    settings(64, 2),
                )
            })
    };
    let one = bake(1);
    assert_eq!(one.probes.len(), 48);
    assert_eq!(one, bake(4));
    assert_ne!(
        one.probes[0], one.probes[47],
        "probes differ across the volume"
    );
    let reseeded = bake_volume(
        &scene,
        Vec3::new(-2.0, 0.5, -2.0),
        Vec3::new(2.0, 2.5, 2.0),
        [4, 3, 4],
        BakeSettings {
            seed: 7,
            ..settings(64, 2)
        },
    );
    assert_ne!(one, reseeded, "the seed matters");
}

const SCENE: &str = r#"(
    entities: [
        (name: Some("Sun"), transform: (rotation: (-60.0, 20.0, 0.0)), directional_light: Some((intensity: 2.0, ambient: (0.2, 0.25, 0.3)))),
        (name: Some("Floor"), transform: (scale: (30.0, 1.0, 30.0)), mesh: Some(Plane(uv_repeat: 1.0)), material: Some((base_color: (0.7, 0.7, 0.7, 1.0)))),
        (
            name: Some("Shed"),
            transform: (translation: (4.0, 0.0, 0.0)),
            children: [
                (transform: (translation: (0.0, 1.0, 0.0), scale: (2.0, 2.0, 2.0)), mesh: Some(Cube), material: Some((base_color: (0.9, 0.2, 0.1, 1.0)))),
            ],
        ),
        (name: Some("Lamp"), transform: (translation: (-3.0, 2.0, 0.0)), point_light: Some((intensity: 2000.0, range: 6.0))),
        (name: Some("Glass"), transform: (translation: (0.0, 1.0, 3.0)), mesh: Some(Cube), material: Some((template: Transparent))),
        (name: Some("Probes"), transform: (translation: (0.0, 2.0, 0.0)), light_probes: Some((size: (12.0, 3.0, 12.0), spacing: 3.0, samples: 64, file: "lighting/test.probes"))),
    ],
)"#;

#[test]
fn scene_files_bake_their_volumes() {
    let dir = std::env::temp_dir().join(format!("ackee-bake-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = SceneFile::parse(SCENE, &dir.join("level.ron")).unwrap();

    let (gathered, volumes) = gather(&file, &dir).unwrap();
    assert_eq!(
        gathered.bvh.triangles().len(),
        2 + 12,
        "floor and shed; transparent cubes don't block light"
    );
    assert_eq!(gathered.directional.len(), 1);
    assert_eq!(gathered.local.len(), 1);
    assert_eq!(gathered.sky, Sky::Hemisphere(Vec3::new(0.2, 0.25, 0.3)));
    let shed = gathered
        .bvh
        .triangles()
        .iter()
        .filter(|t| gathered.materials[t.material as usize].albedo.x > 0.85)
        .flat_map(|t| [t.a, t.b, t.c])
        .fold(Vec3::splat(f32::MIN), Vec3::max);
    assert_eq!(
        shed,
        Vec3::new(5.0, 2.0, 1.0),
        "children use their parents' transforms"
    );
    assert_eq!(volumes.len(), 1);
    assert_eq!(volumes[0].min(), Vec3::new(-6.0, 0.5, -6.0));

    let baked = bake_scene(&file, &dir).unwrap();
    assert_eq!(baked.len(), 1);
    let volume = &baked[0].data;
    assert_eq!(volume.counts, [5, 2, 5]);
    assert_eq!(baked[0].path, dir.join("lighting/test.probes"));
    // The probe next to the shed's red wall gets red light from that side.
    let near_shed: &Probe = &volume.probes[volume.index([4, 0, 2])];
    assert_eq!(volume.position([4, 0, 2]), Vec3::new(6.0, 0.5, 0.0));
    let toward = near_shed.irradiance(Vec3::NEG_X);
    assert!(toward.x > toward.z, "{toward}");

    std::fs::write(dir.join("level.ron"), SCENE).unwrap();
    let written = bake_scene_file(&dir.join("level.ron")).unwrap();
    assert_eq!(written, baked, "baking is deterministic");
    let loaded: ProbeVolumeData =
        ackee_asset::load_light_probes(dir.join("lighting/test.probes")).unwrap();
    assert_eq!(&loaded, volume);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(bake_scene_file(Path::new("does/not/exist.ron")).is_err());
}

#[test]
fn the_demos_shadowed_area_receives_bounced_light() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/demo_assets");
    let file = SceneFile::load(&assets.join("level.ron"))
        .unwrap()
        .resolve_prefabs(&assets)
        .unwrap();
    let (mut scene, _) = gather(&file, &assets).unwrap();
    // Only the sun lights the scene, so whatever reaches the shade came off a surface.
    scene.sky = Sky::None;
    // On the floor behind the platform, in its shadow, and on open sunlit floor.
    let shaded = Vec3::new(5.0, 0.05, -8.6);
    let sunlit = Vec3::new(-2.0, 0.05, 6.0);
    assert_eq!(scene.direct_light(shaded, Vec3::Y), Vec3::ZERO, "in shadow");
    let sunlight = scene.direct_light(sunlit, Vec3::Y).x;
    assert!(sunlight > 0.5, "{sunlight}");

    // A probe half a meter above the shaded floor.
    let settings = BakeSettings {
        samples: 1024,
        bounces: 2,
        ..Default::default()
    };
    let probe = bake_probe(&scene, shaded + Vec3::Y * 0.45, 20.0, 0, settings);
    let directions = [
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Z,
        Vec3::NEG_Z,
    ];
    let bounced: Vec<f32> = directions.iter().map(|&n| probe.irradiance(n).x).collect();
    let mean = bounced.iter().sum::<f32>() / bounced.len() as f32;
    let brightest = bounced.iter().copied().fold(0.0, f32::max);
    assert!(
        mean > 0.03 * sunlight && brightest > 0.05 * sunlight,
        "bounced light in the shade {bounced:?} against direct sunlight {sunlight}"
    );
    // The most comes from the sunlit floor beyond the shadow (-Z), the least from the platform
    // side, which faces away from the sun.
    assert_eq!(brightest, probe.irradiance(Vec3::NEG_Z).x);
    assert!(probe.irradiance(Vec3::Z).x < 0.5 * brightest);
}

/// A surface sends back what the renderer would draw on it: a white floor under a sun of
/// radiance 1 leaves at 1 / pi, and a probe above it sees exactly that below.
#[test]
fn a_bounce_is_as_bright_as_the_shader_would_draw_it() {
    let mut lit = scene(
        quad(Vec3::ZERO, Vec3::Y, 200.0, 0).to_vec(),
        vec![grey(1.0)],
        Sky::None,
    );
    lit.directional.push(DirectionalLight {
        direction: Vec3::NEG_Y,
        radiance: Vec3::ONE,
    });
    let probe = bake_probe(&lit, Vec3::new(0.0, 1.0, 0.0), 10.0, 0, settings(8192, 0));
    let below = probe.irradiance(Vec3::NEG_Y).x;
    let expected = 1.0 / std::f32::consts::PI;
    assert!(close(below, expected, 0.01), "{below} vs {expected}");
    // Half the reflectance, half the light.
    lit.materials[0] = grey(0.5);
    let dimmer = bake_probe(&lit, Vec3::new(0.0, 1.0, 0.0), 10.0, 0, settings(8192, 0));
    assert!(close(
        dimmer.irradiance(Vec3::NEG_Y).x,
        expected * 0.5,
        0.01
    ));
}
