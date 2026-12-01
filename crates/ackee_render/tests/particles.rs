//! Particles: the Full tier's compute simulation draws what the CPU path draws, handles large
//! counts, and lit emitters take the scene's light.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, ParticleEmitter, PointLight,
    PostSettings, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;
use ackee_scene::format::ParticlesDesc;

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

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// A camera 6 m from the origin, a dim sun, and an emitter at the origin updated for
/// `seconds` in steps of 1/60 s.
fn scene(desc: ParticlesDesc, seconds: f32) -> (World, Entity) {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 6.0).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.5), Vec3::Y),
        DirectionalLight {
            intensity: 0.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    let transform = Transform::default();
    let mut emitter = ParticleEmitter::new(desc, None, 42);
    for _ in 0..(seconds * 60.0).round() as u32 {
        emitter.update(1.0 / 60.0, &transform);
    }
    let entity = world.spawn_bundle((transform, emitter));
    (world, entity)
}

fn fountain() -> ParticlesDesc {
    ParticlesDesc {
        rate: 300.0,
        burst: 200,
        max_particles: 2000,
        lifetime: [1.5, 2.5],
        speed: [2.0, 4.0],
        spread_degrees: 35.0,
        gravity: [0.0, -4.0, 0.0],
        drag: 0.8,
        size: [0.12, 0.04],
        color_start: [1.0, 0.8, 0.3, 1.0],
        color_end: [0.8, 0.2, 0.1, 0.0],
        additive: false,
        ..Default::default()
    }
}

fn quiet(renderer: &mut Renderer) {
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        ..Default::default()
    });
}

#[test]
fn the_compute_simulation_draws_what_the_cpu_draws() {
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: no Full tier to compare");
        return;
    }
    quiet(&mut renderer);
    let (world, _) = scene(fountain(), 1.2);
    let gpu = render(&mut renderer, &world);
    let stats = renderer.stats();
    assert!(stats.gpu_particles);
    assert!(stats.particles > 300, "{}", stats.particles);
    renderer.set_tier(Tier::Downlevel).unwrap();
    quiet(&mut renderer);
    let cpu = render(&mut renderer, &world);
    assert!(!renderer.stats().gpu_particles);
    save(&gpu, "particles_gpu.png");
    save(&cpu, "particles_cpu.png");
    let differing = gpu
        .rgba8
        .iter()
        .zip(&cpu.rgba8)
        .filter(|(a, b)| a.abs_diff(**b) > 2)
        .count();
    let lit = gpu.rgba8.iter().filter(|&&c| c > 30).count();
    assert!(lit > 500, "the fountain is visible: {lit}");
    assert_eq!(differing, 0, "compute and CPU particles differ");
}

/// The `particle_density` graphics setting (ADR 0153) draws a share of an emitter's particles
/// and steps every one: the frame has fewer, the emitter the game reads has them all, an
/// emitter that says `keep_density` is drawn whole, and back at 1 the frame is the first one.
#[test]
fn the_particle_density_draws_a_share_and_leaves_the_emitter_whole() {
    use ackee_render::Scalability;
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let tiers: &[Tier] = match renderer.caps().tier {
        Tier::Full => &[Tier::Full, Tier::Downlevel],
        Tier::Downlevel => &[Tier::Downlevel],
    };
    let at = |particle_density| Scalability {
        particle_density,
        ..Default::default()
    };
    // How much light the frame holds: the fountain blends over itself, so fewer particles
    // show as a dimmer fountain before they show as a smaller one.
    let lit = |image: &ImageData| {
        image
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
            .sum::<u64>()
    };
    let differing = |a: &ImageData, b: &ImageData| {
        a.rgba8
            .iter()
            .zip(&b.rgba8)
            .filter(|(a, b)| a.abs_diff(**b) > 2)
            .count()
    };
    for &tier in tiers {
        renderer.set_tier(tier).unwrap();
        quiet(&mut renderer);
        let (world, entity) = scene(fountain(), 1.2);
        let alive = world
            .get::<ParticleEmitter>(entity)
            .unwrap()
            .particles
            .len() as u32;
        assert!(alive > 300, "{alive}");
        renderer.set_scalability(at(1.0));
        let whole = render(&mut renderer, &world);
        assert_eq!(renderer.stats().particles, alive, "{tier:?}: every one");
        renderer.set_scalability(at(0.25));
        let thin = render(&mut renderer, &world);
        let drawn = renderer.stats().particles;
        let share = f64::from(drawn) / f64::from(alive);
        assert!(
            (0.17..0.33).contains(&share),
            "{tier:?}: a quarter of the fountain: {drawn} of {alive}"
        );
        assert!(
            lit(&thin) * 10 < lit(&whole) * 8,
            "{tier:?}: a thinner fountain: {} of {} of light",
            lit(&thin),
            lit(&whole)
        );
        assert_eq!(
            world
                .get::<ParticleEmitter>(entity)
                .unwrap()
                .particles
                .len() as u32,
            alive,
            "{tier:?}: the emitter the game steps and reads is whole"
        );
        // An emitter that must be seen whole is, at any density.
        let (kept_world, _) = scene(
            ParticlesDesc {
                keep_density: true,
                ..fountain()
            },
            1.2,
        );
        let kept = render(&mut renderer, &kept_world);
        assert_eq!(renderer.stats().particles, alive, "{tier:?}: kept whole");
        assert_eq!(differing(&kept, &whole), 0, "{tier:?}: and drawn as at 1");
        renderer.set_scalability(at(0.0));
        let none = render(&mut renderer, &world);
        assert_eq!(renderer.stats().particles, 0, "{tier:?}: none at 0");
        assert_eq!(lit(&none), 0, "{tier:?}: an empty frame");
        renderer.set_scalability(at(1.0));
        let again = render(&mut renderer, &world);
        assert_eq!(differing(&again, &whole), 0, "{tier:?}: back at 1");
    }
}

#[test]
fn the_compute_simulation_handles_many_particles() {
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: no Full tier");
        return;
    }
    quiet(&mut renderer);
    let (world, _) = scene(
        ParticlesDesc {
            rate: 0.0,
            burst: 100_000,
            max_particles: 100_000,
            lifetime: [5.0, 5.0],
            speed: [0.5, 3.0],
            spread_degrees: 180.0,
            size: [0.02, 0.02],
            ..fountain()
        },
        0.5,
    );
    let image = render(&mut renderer, &world);
    assert_eq!(renderer.stats().particles, 100_000);
    assert!(image.rgba8.iter().filter(|&&c| c > 30).count() > 2000);
    // The next frame reuses the buffers.
    assert_eq!(render(&mut renderer, &world).rgba8, image.rgba8);
}

#[test]
fn lit_particles_take_the_scene_light() {
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let tiers: &[Tier] = if renderer.caps().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    };
    // Grey smoke hanging still, with a red lamp beside it.
    let smoke = |lit| ParticlesDesc {
        rate: 0.0,
        burst: 300,
        max_particles: 300,
        lifetime: [10.0, 10.0],
        speed: [0.0, 0.0],
        area: [1.0, 1.0, 0.2],
        size: [0.4, 0.4],
        color_start: [0.8, 0.8, 0.8, 1.0],
        color_end: [0.8, 0.8, 0.8, 1.0],
        additive: false,
        lit,
        ..Default::default()
    };
    for &tier in tiers {
        renderer.set_tier(tier).unwrap();
        quiet(&mut renderer);
        let mean = |image: &ImageData| {
            let mut sum = [0u64; 3];
            let mut count = 0;
            for p in image.rgba8.as_chunks::<4>().0 {
                if p[..3].iter().any(|&c| c > 10) {
                    for c in 0..3 {
                        sum[c] += u64::from(p[c]);
                    }
                    count += 1;
                }
            }
            sum.map(|s| s / count.max(1))
        };
        let (mut world, _) = scene(smoke(false), 0.1);
        world.spawn_bundle((
            Transform::from_xyz(1.5, 1.0, 1.0),
            PointLight {
                color: [1.0, 0.1, 0.05],
                intensity: 40_000.0,
                range: 8.0,
                ..Default::default()
            },
        ));
        let unlit = render(&mut renderer, &world);
        let [r, g, b] = mean(&unlit);
        assert!(
            r.abs_diff(g) < 8 && g.abs_diff(b) < 8,
            "{tier:?}: unlit smoke keeps its grey: {r} {g} {b}"
        );

        let (mut world, _) = scene(smoke(true), 0.1);
        world.spawn_bundle((
            Transform::from_xyz(1.5, 1.0, 1.0),
            PointLight {
                color: [1.0, 0.1, 0.05],
                intensity: 40_000.0,
                range: 8.0,
                ..Default::default()
            },
        ));
        let lit = render(&mut renderer, &world);
        save(&lit, &format!("particles_lit_{tier:?}.png"));
        let [r, g, b] = mean(&lit);
        assert!(
            r > g + 30 && r > b + 30,
            "{tier:?}: the red lamp lights the smoke: {r} {g} {b}"
        );
    }
}

/// Phase 41a: curves and gradients for size, colour and alpha, a turn at birth and over life,
/// and speed and drag curves (stepped on the CPU): the compute pass, reading the baked curves,
/// draws exactly what the CPU draws from the same samples.
#[test]
fn curved_particles_draw_the_same_on_both_tiers() {
    use ackee_scene::format::{CurveDesc, GradientDesc};
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: no Full tier to compare");
        return;
    }
    quiet(&mut renderer);
    let desc = ParticlesDesc {
        size_curve: Some(CurveDesc::new(&[(0.0, 0.05), (0.3, 0.3), (1.0, 0.1)])),
        color_gradient: Some(GradientDesc::new(&[
            (0.0, [1.0, 1.0, 0.6, 1.0]),
            (0.4, [1.0, 0.4, 0.1, 1.0]),
            (1.0, [0.3, 0.3, 0.3, 1.0]),
        ])),
        alpha_curve: Some(CurveDesc::new(&[(0.0, 0.0), (0.1, 1.0), (1.0, 0.0)])),
        speed_curve: Some(CurveDesc::new(&[(0.0, 1.5), (1.0, 0.2)])),
        drag_curve: Some(CurveDesc::new(&[(0.0, 0.5), (1.0, 2.0)])),
        rotation: [0.0, 180.0],
        rotation_curve: Some(CurveDesc::new(&[(0.0, 0.0), (1.0, 270.0)])),
        texture: None,
        ..fountain()
    };
    let (world, _) = scene(desc, 1.2);
    let gpu = render(&mut renderer, &world);
    assert!(renderer.stats().gpu_particles);
    renderer.set_tier(Tier::Downlevel).unwrap();
    quiet(&mut renderer);
    let cpu = render(&mut renderer, &world);
    save(&gpu, "particles_curves_gpu.png");
    save(&cpu, "particles_curves_cpu.png");
    let differing = gpu
        .rgba8
        .iter()
        .zip(&cpu.rgba8)
        .filter(|(a, b)| a.abs_diff(**b) > 2)
        .count();
    let lit = gpu.rgba8.iter().filter(|&&c| c > 30).count();
    assert!(lit > 500, "the curved fountain is visible: {lit}");
    assert_eq!(differing, 0, "compute and CPU curves differ");
}

/// A sprite sheet of four frames, each a solid colour: red, green, blue and white.
fn sheet() -> ImageData {
    let colours = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]];
    let rgba8 = (0..16 * 16)
        .flat_map(|i| {
            let (x, y) = (i % 16, i / 16);
            let cell = (x / 8) + (y / 8) * 2;
            let [r, g, b] = colours[cell as usize];
            [r, g, b, 255]
        })
        .collect();
    ImageData {
        width: 16,
        height: 16,
        rgba8,
    }
}

/// Phase 41b: a flipbook plays through its sheet, crossfading, the same on both tiers; one
/// frame at a time it shows each frame's colour and none of the others'.
#[test]
fn flipbooks_play_the_same_on_both_tiers() {
    use ackee_scene::format::FlipbookDesc;
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let texture = renderer.upload_texture(&sheet());
    let desc = |blend| ParticlesDesc {
        rate: 0.0,
        burst: 40,
        max_particles: 40,
        lifetime: [2.0, 2.0],
        speed: [0.0, 0.0],
        area: [2.0, 1.0, 0.0],
        size: [0.5, 0.5],
        color_start: [1.0; 4],
        color_end: [1.0; 4],
        additive: false,
        flipbook: Some(FlipbookDesc {
            columns: 2,
            rows: 2,
            frames: 0,
            fps: 0.0,
            blend,
        }),
        ..Default::default()
    };
    let place = |blend, seconds: f32| {
        let (mut world, entity) = scene(desc(blend), seconds);
        world.get_mut::<ParticleEmitter>(entity).unwrap().texture = Some(texture);
        world
    };
    // A quarter of the way through life without blending: the second frame, all green.
    quiet(&mut renderer);
    let green = render(&mut renderer, &place(false, 0.75));
    save(&green, "particles_flipbook_frame1.png");
    let count = |image: &ImageData, want: [u8; 3]| {
        image
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| (0..3).all(|c| p[c].abs_diff(want[c]) < 40))
            .count()
    };
    assert!(count(&green, [0, 255, 0]) > 200, "green frame drawn");
    assert_eq!(count(&green, [255, 0, 0]), 0, "no red frame");
    if renderer.caps().tier != Tier::Full {
        return;
    }
    let world = place(true, 1.1);
    let gpu = render(&mut renderer, &world);
    renderer.set_tier(Tier::Downlevel).unwrap();
    quiet(&mut renderer);
    let cpu = render(&mut renderer, &world);
    save(&gpu, "particles_flipbook_gpu.png");
    save(&cpu, "particles_flipbook_cpu.png");
    let differing = gpu
        .rgba8
        .iter()
        .zip(&cpu.rgba8)
        .filter(|(a, b)| a.abs_diff(**b) > 2)
        .count();
    assert_eq!(differing, 0, "compute and CPU flipbooks differ");
}

/// Phase 41b: a soft particle fades where it meets the floor behind it, so the band just above
/// the floor is darker than the same particles hard-edged, and far from it they are the same.
/// Phase 41b: soft particles fade where they meet the scene, unlit and lit, on both tiers.
#[test]
fn soft_particles_fade_into_the_scene_behind_them() {
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let tiers: &[Tier] = match renderer.caps().tier {
        Tier::Full => &[Tier::Full, Tier::Downlevel],
        _ => &[Tier::Downlevel],
    };
    for &tier in tiers {
        for lit in [false, true] {
            renderer.set_tier(tier).unwrap();
            soft_particles_fade(&mut renderer, tier, lit);
        }
    }
}

fn soft_particles_fade(renderer: &mut Renderer, tier: Tier, lit: bool) {
    let floor = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let black = renderer.create_material(MaterialDesc {
        base_color: [0.0, 0.0, 0.0, 1.0],
        ..Default::default()
    });
    let smoke = |soft, burst| ParticlesDesc {
        rate: 0.0,
        burst,
        max_particles: 200,
        lifetime: [10.0, 10.0],
        speed: [0.0, 0.0],
        area: [2.0, 0.6, 0.6],
        size: [0.6, 0.6],
        color_start: [1.0, 1.0, 1.0, 0.8],
        color_end: [1.0, 1.0, 1.0, 0.8],
        additive: false,
        soft,
        lit,
        ..Default::default()
    };
    let draw = |renderer: &mut Renderer, soft, burst| {
        let (mut world, _) = scene(smoke(soft, burst), 0.1);
        // The floor through the middle of the cloud, at the emitter's height.
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.3, 0.0),
            MeshRenderer {
                mesh: floor,
                material: black,
            },
        ));
        // Lit smoke needs light to be seen by: a white lamp in front of it.
        if lit {
            world.spawn_bundle((
                Transform::from_xyz(0.0, 1.5, 3.0),
                PointLight {
                    color: [1.0, 1.0, 1.0],
                    intensity: 4000.0,
                    range: 12.0,
                    ..Default::default()
                },
            ));
        }
        quiet(renderer);
        render(renderer, &world)
    };
    let hard = draw(renderer, 0.0, 200);
    let soft = draw(renderer, 1.0, 200);
    // The floor and the lamp alone: what the smoke is measured over, since a lamp lights the
    // floor too.
    let bare = draw(renderer, 0.0, 0);
    let name = format!("{tier:?}_{}", if lit { "lit" } else { "unlit" });
    save(&hard, &format!("particles_hard_{name}.png"));
    save(&soft, &format!("particles_soft_{name}.png"));
    // Each row's brightness. The camera looks along the floor, so a view ray that passes a
    // particle more than a few rows above the floor's edge meets the floor well over a metre
    // behind it: only the last rows before the edge fade, and the rows above are untouched.
    let rows = |image: &ImageData| -> Vec<u64> {
        image
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .zip(bare.rgba8.as_chunks::<4>().0)
            .map(|(p, q)| u64::from(p[0].saturating_sub(q[0])))
            .collect::<Vec<u64>>()
            .chunks(160)
            .map(|row| row.iter().sum())
            .collect()
    };
    let (hard_rows, soft_rows) = (rows(&hard), rows(&soft));
    let edge = hard_rows
        .iter()
        .rposition(|&b| b > 0)
        .expect("the cloud is drawn");
    let band = |rows: &[u64]| rows[edge - 1..=edge].iter().sum::<u64>();
    let far = |rows: &[u64]| rows[..edge - 3].iter().sum::<u64>();
    assert!(
        band(&soft_rows) * 10 < band(&hard_rows) * 8,
        "{name}: the band above the floor fades: soft {} against hard {}",
        band(&soft_rows),
        band(&hard_rows)
    );
    assert!(
        far(&soft_rows) * 100 >= far(&hard_rows) * 99 && far(&soft_rows) > 0,
        "{name}: far from the floor they are the same: soft {} against hard {}",
        far(&soft_rows),
        far(&hard_rows)
    );
}

/// Phase 41c: on the Full tier, particles that fall through the floor with a depth collision
/// that sticks are drawn on it rather than hidden under it.
#[test]
fn depth_collision_keeps_particles_on_the_floor() {
    use ackee_scene::format::{CollisionResponse, ParticleCollisionDesc};
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: depth collision is the Full tier's");
        return;
    }
    let floor = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let black = renderer.create_material(MaterialDesc {
        base_color: [0.0, 0.0, 0.0, 1.0],
        ..Default::default()
    });
    let fall = |collision| ParticlesDesc {
        rate: 0.0,
        burst: 300,
        max_particles: 300,
        lifetime: [10.0, 10.0],
        speed: [0.0, 0.0],
        area: [2.5, 0.05, 0.5],
        gravity: [0.0, -0.24, 0.0],
        size: [0.15, 0.15],
        color_start: [1.0, 1.0, 1.0, 1.0],
        color_end: [1.0, 1.0, 1.0, 1.0],
        additive: false,
        collision,
        ..Default::default()
    };
    let draw = |renderer: &mut Renderer, collision| {
        // Born within 5 cm of the floor at 0 and fallen 12 cm in a second: 7 to 17 cm under
        // it, out of sight. The depth collision only takes a particle less than a metre
        // behind the surface in front of it, measured along the view ray, so that one far
        // behind a wall is not drawn on the wall; the camera looks along the floor, where
        // 17 cm under it is nearly a metre along the ray.
        let (mut world, _) = scene(fall(collision), 1.0);
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: floor,
                material: black,
            },
        ));
        quiet(renderer);
        render(renderer, &world)
    };
    let lit = |image: &ImageData| {
        image
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 60)
            .count()
    };
    let fallen = draw(&mut renderer, None);
    let stuck = draw(
        &mut renderer,
        Some(ParticleCollisionDesc {
            response: CollisionResponse::Stick,
            physics: false,
            depth: true,
            ..Default::default()
        }),
    );
    save(&fallen, "particles_depth_fallen.png");
    save(&stuck, "particles_depth_stuck.png");
    assert!(
        lit(&fallen) < 20,
        "under the floor, hidden: {}",
        lit(&fallen)
    );
    assert!(lit(&stuck) > 200, "on the floor, drawn: {}", lit(&stuck));
}

/// The columns a picture's lit pixels span, left and right, and how many there are.
fn lit_span(image: &ImageData, width: usize) -> (usize, usize, usize) {
    let lit: Vec<usize> = image
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(_, p)| p[0] > 60)
        .map(|(i, _)| i % width)
        .collect();
    let left = lit.iter().copied().min().unwrap_or(0);
    let right = lit.iter().copied().max().unwrap_or(0);
    (left, right, lit.len())
}

/// Phase 41d: a billboard with a stretch is drawn along its velocity, its head where the
/// particle is and its length trailing behind, the same on both tiers.
#[test]
fn stretched_particles_streak_behind_their_velocity() {
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let desc = |stretch| ParticlesDesc {
        rate: 0.0,
        burst: 12,
        max_particles: 12,
        lifetime: [10.0, 10.0],
        speed: [6.0, 6.0],
        direction: [1.0, 0.0, 0.0],
        spread_degrees: 0.0,
        area: [0.0, 1.5, 0.0],
        gravity: [0.0, 0.0, 0.0],
        size: [0.12, 0.12],
        color_start: [1.0; 4],
        color_end: [1.0; 4],
        additive: false,
        stretch,
        ..Default::default()
    };
    quiet(&mut renderer);
    // A fifth of a second at six metres a second: 1.2 m to the right of the emitter.
    let (plain_world, _) = scene(desc(0.0), 0.2);
    let (streak_world, _) = scene(desc(0.15), 0.2);
    let plain = render(&mut renderer, &plain_world);
    let streak = render(&mut renderer, &streak_world);
    save(&plain, "particles_stretch_plain.png");
    save(&streak, "particles_stretch_streak.png");
    let (plain_left, plain_right, plain_lit) = lit_span(&plain, 160);
    let (streak_left, streak_right, streak_lit) = lit_span(&streak, 160);
    assert!(plain_lit > 20, "the particles are drawn: {plain_lit}");
    assert!(
        streak_lit > plain_lit * 3,
        "a streak covers more: {streak_lit} against {plain_lit}"
    );
    assert!(
        streak_left + 8 < plain_left,
        "it trails behind (to the left): {streak_left} against {plain_left}"
    );
    assert!(
        streak_right.abs_diff(plain_right) <= 2,
        "its head is where the particle is: {streak_right} against {plain_right}"
    );
    if renderer.caps().tier != Tier::Full {
        return;
    }
    renderer.set_tier(Tier::Downlevel).unwrap();
    quiet(&mut renderer);
    let cpu = render(&mut renderer, &streak_world);
    save(&cpu, "particles_stretch_cpu.png");
    let differing = streak
        .rgba8
        .iter()
        .zip(&cpu.rgba8)
        .filter(|(a, b)| a.abs_diff(**b) > 2)
        .count();
    assert_eq!(differing, 0, "compute and CPU streaks differ");
}

/// Phase 41d: an emitter with a mesh draws each particle as that mesh, through the vertex
/// path, scaled by its size, tinted by its colour and dithered by its alpha, the same on both
/// tiers.
#[test]
fn mesh_particles_draw_as_tinted_meshes() {
    use ackee_render::MaterialTemplate;
    use ackee_scene::format::{MeshDesc, ParticleMeshDesc};
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let white = renderer.create_material(MaterialDesc {
        base_color: [1.0, 1.0, 1.0, 1.0],
        template: MaterialTemplate::Unlit,
        ..Default::default()
    });
    let desc = |alpha: f32| ParticlesDesc {
        rate: 0.0,
        burst: 10,
        max_particles: 10,
        lifetime: [10.0, 10.0],
        speed: [0.0, 0.0],
        area: [2.5, 1.0, 0.0],
        gravity: [0.0, 0.0, 0.0],
        size: [0.4, 0.4],
        rotation: [0.0, 90.0],
        color_start: [1.0, 0.1, 0.1, alpha],
        color_end: [1.0, 0.1, 0.1, alpha],
        additive: false,
        mesh: Some(ParticleMeshDesc {
            mesh: MeshDesc::Cube,
            material: None,
            orient: Default::default(),
        }),
        ..Default::default()
    };
    let place = |alpha, mesh: bool| {
        let (mut world, entity) = scene(desc(alpha), 0.5);
        if mesh {
            world.get_mut::<ParticleEmitter>(entity).unwrap().mesh = Some(MeshRenderer {
                mesh: cube,
                material: white,
            });
        }
        world
    };
    // The tint's 0.1 of green and blue is linear: through the display transform it comes out
    // near 100 of 255 (a white cube, tinted, is about (232, 99, 99)), so red is well over the
    // other two rather than the others near nothing.
    let red = |image: &ImageData| {
        image
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 150 && p[1] < 130 && p[2] < 130)
            .count()
    };
    quiet(&mut renderer);
    let billboards = render(&mut renderer, &place(1.0, false));
    let meshes_world = place(1.0, true);
    let meshes = render(&mut renderer, &meshes_world);
    let faded = render(&mut renderer, &place(0.5, true));
    save(&billboards, "particles_mesh_billboards.png");
    save(&meshes, "particles_mesh_cubes.png");
    save(&faded, "particles_mesh_faded.png");
    assert!(
        red(&meshes) > 400,
        "the cubes are drawn, tinted red: {}",
        red(&meshes)
    );
    assert!(
        red(&meshes) > red(&billboards) * 2,
        "cubes of 0.4 m cover more than soft dots: {} against {}",
        red(&meshes),
        red(&billboards)
    );
    assert!(
        renderer.stats().particles >= 10,
        "mesh particles count as particles"
    );
    let share = red(&faded) as f32 / red(&meshes) as f32;
    assert!(
        (0.3..0.7).contains(&share),
        "half the alpha draws about half the pixels: {share}"
    );
    if renderer.caps().tier != Tier::Full {
        return;
    }
    renderer.set_tier(Tier::Downlevel).unwrap();
    quiet(&mut renderer);
    let cpu = render(&mut renderer, &meshes_world);
    save(&cpu, "particles_mesh_downlevel.png");
    let differing = meshes
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .zip(cpu.rgba8.as_chunks::<4>().0)
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 8))
        .count();
    assert!(
        differing < 160 * 120 / 100,
        "both tiers draw the same cubes: {differing} pixels differ"
    );
}

/// Phase 41e: an entity's trail is drawn as a ribbon through where it has been, wide at the
/// head and narrowing to the tail as its width says, the same on both tiers; a particle's
/// trail draws behind the particle.
#[test]
fn trails_draw_ribbons_that_follow_their_width() {
    use ackee_render::TrailRenderer;
    use ackee_scene::format::TrailDesc;
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let desc = TrailDesc {
        lifetime: 1.0,
        min_distance: 0.1,
        width: [0.5, 0.0],
        color_start: [1.0; 4],
        color_end: [1.0; 4],
        additive: false,
        ..Default::default()
    };
    // Along the screen from left to right at y = 1, ending at x = 2.
    let mut trail = TrailRenderer::new(desc, None);
    for i in 0..=40 {
        trail.update(1.0 / 60.0, Vec3::new(-2.0 + i as f32 * 0.1, 1.0, 0.0));
    }
    let (mut world, emitter) = scene(
        ParticlesDesc {
            burst: 0,
            ..Default::default()
        },
        0.0,
    );
    world.despawn(emitter);
    world.spawn_bundle((Transform::default(), trail));
    quiet(&mut renderer);
    let image = render(&mut renderer, &world);
    save(&image, "particles_trail.png");
    let column = |x: usize| {
        (0..120)
            .filter(|&y| image.rgba8[(y * 160 + x) * 4] > 60)
            .count()
    };
    let (head, tail) = (column(105), column(55));
    assert!(head >= 2, "the ribbon is drawn at its head: {head}");
    assert!(
        head > tail,
        "and narrows to its tail: {head} against {tail}"
    );
    if renderer.caps().tier == Tier::Full {
        renderer.set_tier(Tier::Downlevel).unwrap();
        quiet(&mut renderer);
        let downlevel = render(&mut renderer, &world);
        assert_eq!(image.rgba8, downlevel.rgba8, "the same on both tiers");
        renderer.set_tier(Tier::Full).unwrap();
        quiet(&mut renderer);
    }
    // A fountain's particles, with trails and without.
    let streaming = |trail: Option<TrailDesc>| {
        let (world, _) = scene(
            ParticlesDesc {
                trail,
                ..fountain()
            },
            0.6,
        );
        world
    };
    let lit = |image: &ImageData| image.rgba8.iter().filter(|&&c| c > 30).count();
    let plain = render(&mut renderer, &streaming(None));
    let trailed = render(
        &mut renderer,
        &streaming(Some(TrailDesc {
            lifetime: 0.3,
            min_distance: 0.02,
            width: [0.08, 0.0],
            ..Default::default()
        })),
    );
    save(&trailed, "particles_fountain_trails.png");
    assert!(
        lit(&trailed) > lit(&plain) + 200,
        "the trails add to the fountain: {} against {}",
        lit(&trailed),
        lit(&plain)
    );
}

/// Falls a burst of particles through a floor with a depth collision, `frames` frames at 60
/// a second, rendering each frame and giving the emitter the hits read back, as the engine does
/// (Phase 41c). Returns the last frame and the emitter as it ended.
fn fall_through_depth(
    renderer: &mut Renderer,
    response: Option<ackee_scene::format::CollisionResponse>,
    frames: u32,
) -> (ImageData, ParticleEmitter) {
    use ackee_scene::format::ParticleCollisionDesc;
    let floor = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let black = renderer.create_material(MaterialDesc {
        base_color: [0.0, 0.0, 0.0, 1.0],
        ..Default::default()
    });
    let desc = ParticlesDesc {
        rate: 0.0,
        burst: 200,
        max_particles: 200,
        lifetime: [10.0, 10.0],
        speed: [0.0, 0.0],
        area: [2.0, 0.1, 0.6],
        gravity: [0.0, -4.0, 0.0],
        size: [0.12, 0.12],
        color_start: [1.0, 1.0, 1.0, 1.0],
        color_end: [1.0, 1.0, 1.0, 1.0],
        additive: false,
        collision: response.map(|response| ParticleCollisionDesc {
            response,
            bounce: 0.8,
            friction: 0.0,
            physics: false,
            depth: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    // Born 1.2 m up; the camera looks down at the floor from above and in front, so the
    // floor's depth is behind every particle on its way down.
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 3.0, 5.0).looking_at(Vec3::new(0.0, 0.3, 0.0), Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.5), Vec3::Y),
        DirectionalLight {
            intensity: 0.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: black,
        },
    ));
    let at = Transform::from_xyz(0.0, 1.2, 0.0);
    let entity = world.spawn_bundle((at, ParticleEmitter::new(desc, None, 7)));
    quiet(renderer);
    let mut image = None;
    for _ in 0..frames {
        if let Some(emitter) = world.get_mut::<ParticleEmitter>(entity) {
            emitter.update(1.0 / 60.0, &at);
        }
        image = Some(render(renderer, &world));
        let hits: Vec<ackee_render::ParticleDepthHit> = renderer
            .take_particle_depth_hits()
            .into_iter()
            .filter(|(owner, _)| *owner == entity)
            .map(|(_, hit)| hit)
            .collect();
        if let Some(emitter) = world.get_mut::<ParticleEmitter>(entity) {
            emitter.apply_depth_hits(&hits);
        }
    }
    let emitter = world.get::<ParticleEmitter>(entity).unwrap().clone();
    (image.unwrap(), emitter)
}

/// Phase 41c: on the Full tier a depth collision changes the simulation, not only the
/// drawing. Particles falling onto a floor that kills them die (the emitter is left empty and
/// draws nothing); ones that bounce come back up and are drawn above the floor, where with no
/// collision they would have gone through it; ones that stick rest on it.
#[test]
fn depth_collision_bounces_kills_and_sticks_the_simulated_particles() {
    use ackee_scene::format::CollisionResponse;
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: depth collision is the Full tier's");
        return;
    }
    let lit = |image: &ImageData| {
        image
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 60)
            .count()
    };
    // 1.2 m at 4 m/s/s is 0.77 s to the floor; a second and a half sees every one land.
    let (through, free) = fall_through_depth(&mut renderer, None, 90);
    let (killed, dead) = fall_through_depth(&mut renderer, Some(CollisionResponse::Die), 90);
    let (bounced, bouncing) =
        fall_through_depth(&mut renderer, Some(CollisionResponse::Bounce), 60);
    let (stuck, resting) = fall_through_depth(&mut renderer, Some(CollisionResponse::Stick), 90);
    save(&through, "particles_depth_sim_none.png");
    save(&killed, "particles_depth_sim_die.png");
    save(&bounced, "particles_depth_sim_bounce.png");
    save(&stuck, "particles_depth_sim_stick.png");
    // Without a collision they all fall through, out of sight.
    assert_eq!(free.particles.len(), 200);
    assert!(free.particles.iter().all(|p| free.position_of(p).y < -0.5));
    assert!(lit(&through) < 20, "under the floor: {}", lit(&through));
    // Killed by it: none left, and nothing drawn.
    assert!(dead.particles.is_empty(), "{} left", dead.particles.len());
    assert!(lit(&killed) < 5, "nothing drawn: {}", lit(&killed));
    // Bounced by it: every one still alive, none under the floor, most on their way back up
    // after their first bounce, and drawn.
    assert_eq!(bouncing.particles.len(), 200);
    let under = bouncing
        .particles
        .iter()
        .filter(|p| bouncing.position_of(p).y < -0.15)
        .count();
    assert!(under < 10, "{under} went through");
    let bounced_up = bouncing
        .particles
        .iter()
        .filter(|p| p.collided_at.is_finite())
        .count();
    assert!(bounced_up > 150, "{bounced_up} bounced");
    assert!(
        lit(&bounced) > 200,
        "drawn above the floor: {}",
        lit(&bounced)
    );
    // Stuck to it: every one resting on the floor.
    assert!(resting.particles.iter().filter(|p| p.stuck).count() > 180);
    assert!(
        resting
            .particles
            .iter()
            .filter(|p| p.stuck)
            .all(|p| resting.position_of(p).y.abs() < 0.1)
    );
    assert!(lit(&stuck) > 120, "on the floor: {}", lit(&stuck));
}

/// The classic scenes the golden frames were drawn from (`tests/golden/`): a fountain, additive
/// sparks and lit smoke under a red lamp, with only the fields a `ParticlesDesc` had before
/// Phase 41.
fn classic_scenes() -> Vec<(&'static str, World)> {
    let sparks = ParticlesDesc {
        rate: 200.0,
        burst: 100,
        max_particles: 1000,
        lifetime: [0.6, 1.2],
        speed: [3.0, 6.0],
        spread_degrees: 60.0,
        direction: [0.3, 1.0, 0.0],
        gravity: [0.0, -9.0, 0.0],
        size: [0.06, 0.02],
        color_start: [1.0, 0.9, 0.5, 1.0],
        color_end: [1.0, 0.3, 0.0, 0.5],
        additive: true,
        ..Default::default()
    };
    let smoke = ParticlesDesc {
        rate: 0.0,
        burst: 300,
        max_particles: 300,
        lifetime: [10.0, 10.0],
        speed: [0.0, 0.0],
        area: [1.0, 1.0, 0.2],
        size: [0.4, 0.4],
        color_start: [0.8, 0.8, 0.8, 1.0],
        color_end: [0.8, 0.8, 0.8, 1.0],
        additive: false,
        lit: true,
        ..Default::default()
    };
    let (mut lit, _) = scene(smoke, 0.1);
    lit.spawn_bundle((
        Transform::from_xyz(1.5, 1.0, 1.0),
        PointLight {
            color: [1.0, 0.1, 0.1],
            intensity: 40_000.0,
            range: 8.0,
            ..Default::default()
        },
    ));
    vec![
        ("fountain", scene(fountain(), 1.2).0),
        ("sparks", scene(sparks, 0.7).0),
        ("lit", lit),
    ]
}

/// Phase 41's promise: a `ParticlesDesc` without the new fields renders as it did before the
/// phase. The golden frames in `tests/golden/` were drawn by the renderer as it stood before
/// Phase 41 began (commit 64de8374), on both tiers, on the reference RTX 4070 (Vulkan). On that
/// GPU today's frames are the same bytes; elsewhere a driver may round a little differently, so
/// a few levels in a few pixels are allowed, and nothing like the scramble a mismatch between
/// the compute pass's instance layout and the billboards' (fixed in 4ea7dcb8) makes.
#[test]
fn a_particles_desc_without_the_new_fields_renders_as_before_phase_41() {
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let tiers: &[Tier] = match renderer.caps().tier {
        Tier::Full => &[Tier::Full, Tier::Downlevel],
        _ => &[Tier::Downlevel],
    };
    for &tier in tiers {
        renderer.set_tier(tier).unwrap();
        for (name, world) in classic_scenes() {
            quiet(&mut renderer);
            let image = render(&mut renderer, &world);
            let file = format!("particles_classic_{name}_{tier:?}.png");
            save(&image, &file);
            let expected = ackee_asset::load_image(golden.join(&file)).unwrap();
            assert_eq!(
                (image.width, image.height),
                (expected.width, expected.height)
            );
            let error = ackee_render::testing::mean_error(&image, &expected);
            let off = image
                .rgba8
                .chunks(4)
                .zip(expected.rgba8.chunks(4))
                .filter(|(a, b)| a[..3].iter().zip(&b[..3]).any(|(x, y)| x.abs_diff(*y) > 3))
                .count();
            if image.rgba8 != expected.rgba8 {
                eprintln!("{file}: not byte-identical (mean error {error:.4}, {off} pixels off)");
            }
            assert!(
                error < 0.1 && off <= 20,
                "{file}: the classic emitter draws differently from before Phase 41: mean \
                 error {error:.4}, {off} pixels more than 3 levels off"
            );
        }
    }
}
