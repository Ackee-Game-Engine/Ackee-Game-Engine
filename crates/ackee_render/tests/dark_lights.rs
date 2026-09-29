//! Lights that are off cost nothing: a point, spot or area light whose intensity or colour is
//! zero (or near enough) is left out before the renderer hands out the light budget, the
//! cluster lists and the shadow slots.
//!
//! A game switches whole circuits of lights off by intensity, so a hundred dark lights must draw
//! the same frame at the same cost as none, and a light switched on and off every frame must
//! draw exactly what it draws when it is left on or left off. Skips (passes with a message)
//! when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_render::{
    Camera, DirectionalLight, DiscLight, MaterialDesc, MeshRenderer, PointLight, PostSettings,
    RectLight, RenderError, RenderStats, Renderer, SpotLight, Tier,
};
use ackee_scene::Transform;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(mut renderer) => {
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                ..Default::default()
            });
            Some(renderer)
        }
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A grey floor and a cube on it, seen from 12 m above, with no sun: only the local lights
/// light it.
fn stage(renderer: &mut Renderer) -> World {
    let floor = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 12.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            fov_y_radians: 90f32.to_radians(),
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z),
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
            material: grey,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.5, 0.0),
        MeshRenderer {
            mesh: cube,
            material: grey,
        },
    ));
    world
}

/// The four lights that are on: two shadowed spots and two points, round the cube.
fn spawn_lit(world: &mut World) -> Vec<Entity> {
    let spot = |x: f32, z: f32| {
        (
            Transform::from_xyz(x, 4.0, z).looking_at(Vec3::ZERO, Vec3::Y),
            SpotLight {
                intensity: 40_000.0,
                range: 15.0,
                outer_angle: 0.6,
                inner_angle: 0.4,
                shadows: true,
                ..Default::default()
            },
        )
    };
    let point = |x: f32, z: f32| {
        (
            Transform::from_xyz(x, 2.0, z),
            PointLight {
                intensity: 120_000.0,
                range: 10.0,
                ..Default::default()
            },
        )
    };
    vec![
        world.spawn_bundle(spot(-5.0, 0.0)),
        world.spawn_bundle(spot(5.0, 0.0)),
        world.spawn_bundle(point(0.0, -5.0)),
        world.spawn_bundle(point(0.0, 5.0)),
    ]
}

/// A hundred lights that are off, every one of them nearer the camera than the lit ones and
/// shadowed where it can be, so that if any were counted it would win the budget and the shadow
/// slots: intensity zero, colour black, and an intensity too small to see, across every kind.
fn spawn_dark(world: &mut World) -> Vec<Entity> {
    let mut dark = Vec::new();
    for i in 0..100 {
        let x = (i % 10) as f32 - 4.5;
        let z = (i / 10) as f32 - 4.5;
        let at = Transform::from_xyz(x, 8.0, z).looking_to(Vec3::NEG_Y, Vec3::Z);
        let (intensity, color) = match i % 3 {
            0 => (0.0, [1.0; 3]),
            1 => (5000.0, [0.0; 3]),
            _ => (1.0e-6, [1.0; 3]),
        };
        let entity = match i % 4 {
            0 => world.spawn_bundle((
                at,
                PointLight {
                    intensity,
                    color,
                    range: 20.0,
                    shadows: true,
                    ..Default::default()
                },
            )),
            1 => world.spawn_bundle((
                at,
                SpotLight {
                    intensity,
                    color,
                    range: 20.0,
                    shadows: true,
                    ..Default::default()
                },
            )),
            2 => world.spawn_bundle((
                at,
                RectLight {
                    intensity,
                    color,
                    range: 20.0,
                    ..Default::default()
                },
            )),
            _ => world.spawn_bundle((
                at,
                DiscLight {
                    intensity,
                    color,
                    range: 20.0,
                    ..Default::default()
                },
            )),
        };
        dark.push(entity);
    }
    dark
}

/// One frame of a world, on a renderer of its own so that nothing carries over.
fn frame(tier: Tier, build: impl Fn(&mut Renderer) -> World) -> Option<(ImageData, RenderStats)> {
    let mut renderer = headless_renderer()?;
    if renderer.caps().tier != tier && renderer.set_tier(tier).is_err() {
        return None;
    }
    let world = build(&mut renderer);
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    Some((image, renderer.stats()))
}

#[test]
fn a_hundred_dark_lights_draw_the_same_frame_at_the_same_cost_as_none() {
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some((lit, lit_stats)) = frame(tier, |renderer| {
            let mut world = stage(renderer);
            spawn_lit(&mut world);
            world
        }) else {
            continue;
        };
        let (crowded, crowded_stats) = frame(tier, |renderer| {
            let mut world = stage(renderer);
            spawn_dark(&mut world);
            spawn_lit(&mut world);
            spawn_dark(&mut world);
            world
        })
        .unwrap();
        assert_eq!(lit_stats.local_lights, 4, "{tier:?}");
        assert_eq!(
            crowded_stats, lit_stats,
            "{tier:?}: the same lights, the same shadow slots, the same draws"
        );
        assert_eq!(
            crowded.rgba8, lit.rgba8,
            "{tier:?}: and the same frame, byte for byte"
        );
        assert!(
            lit.rgba8.chunks(4).any(|p| p[0] > 40),
            "the lit lights do light the floor"
        );
    }
}

#[test]
fn shadow_slots_go_to_the_lit_lights_only() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let mut world = stage(&mut renderer);
    // Twelve shadowed spots, all nearer than the lit two, and all off.
    for i in 0..12 {
        world.spawn_bundle((
            Transform::from_xyz(i as f32 - 6.0, 10.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::Z),
            SpotLight {
                intensity: 0.0,
                shadows: true,
                ..Default::default()
            },
        ));
    }
    spawn_lit(&mut world);
    renderer.render_world(&world).unwrap();
    assert_eq!(
        renderer.stats().local_shadows,
        2,
        "the two lit spots, whatever the tier"
    );
    assert_eq!(renderer.stats().local_lights, 4);
}

#[test]
fn a_light_switched_every_frame_draws_what_it_draws_when_left_alone() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let mut world = stage(&mut renderer);
    let lit = spawn_lit(&mut world);
    let switched = lit[0];
    let on = SpotLight {
        intensity: 40_000.0,
        range: 15.0,
        outer_angle: 0.6,
        inner_angle: 0.4,
        shadows: true,
        ..Default::default()
    };
    let mut images: Vec<(ImageData, RenderStats)> = Vec::new();
    for frame in 0..8 {
        world.get_mut::<SpotLight>(switched).unwrap().intensity =
            if frame % 2 == 0 { on.intensity } else { 0.0 };
        renderer.render_world(&world).unwrap();
        images.push((renderer.read_pixels().unwrap(), renderer.stats()));
    }
    for (frame, (image, stats)) in images.iter().enumerate() {
        let (lights, shadows) = if frame % 2 == 0 { (4, 2) } else { (3, 1) };
        assert_eq!(
            (stats.local_lights, stats.local_shadows),
            (lights, shadows),
            "frame {frame}"
        );
        if frame >= 4 {
            // Once the exposure and any history have settled, on is on and off is off.
            assert_eq!(image.rgba8, images[frame - 2].0.rgba8, "frame {frame}");
        }
    }
    assert_ne!(images[6].0.rgba8, images[7].0.rgba8, "and the switch shows");
}

/// The renderer's cost with many dark lights, for docs/perf.md: the milliseconds a frame takes
/// (CPU and GPU, the frame read back) with the four lit lights alone, with a hundred dark ones
/// beside them, and with the hundred on at an intensity too low to see but high enough to count,
/// which is what every dark light cost before they were skipped. Each is the best of ten
/// batches of fifty frames, so that another process's burst does not land in one row. Run with
/// `cargo test -p ackee_render --release --test dark_lights -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn dark_light_cost() {
    const FRAMES: usize = 50;
    const BATCHES: usize = 10;
    let measure = |label: &str, dark: Option<f32>| {
        let mut renderer = pollster::block_on(Renderer::headless(1280, 720)).unwrap();
        let mut world = stage(&mut renderer);
        spawn_lit(&mut world);
        if let Some(intensity) = dark {
            for entity in spawn_dark(&mut world) {
                if let Some(light) = world.get_mut::<PointLight>(entity) {
                    (light.intensity, light.color) = (intensity, [1.0; 3]);
                }
                if let Some(light) = world.get_mut::<SpotLight>(entity) {
                    (light.intensity, light.color) = (intensity, [1.0; 3]);
                }
                if let Some(light) = world.get_mut::<RectLight>(entity) {
                    (light.intensity, light.color) = (intensity, [1.0; 3]);
                }
                if let Some(light) = world.get_mut::<DiscLight>(entity) {
                    (light.intensity, light.color) = (intensity, [1.0; 3]);
                }
            }
        }
        for _ in 0..20 {
            renderer.render_world(&world).unwrap();
        }
        let _ = renderer.read_pixels().unwrap();
        let mut ms = f64::INFINITY;
        for _ in 0..BATCHES {
            let start = std::time::Instant::now();
            for _ in 0..FRAMES {
                renderer.render_world(&world).unwrap();
            }
            let _ = renderer.read_pixels().unwrap();
            ms = ms.min(start.elapsed().as_secs_f64() * 1000.0 / FRAMES as f64);
        }
        let stats = renderer.stats();
        println!(
            "{label}: {ms:.3} ms a frame at 1280x720, {} lights listed, {} shadow slots, {} shadow draws",
            stats.local_lights, stats.local_shadows, stats.shadow_draws
        );
    };
    measure("4 lit", None);
    measure("4 lit + 100 dark", Some(0.0));
    measure("4 lit + 100 dim but counted (the old cost)", Some(0.01));
}
