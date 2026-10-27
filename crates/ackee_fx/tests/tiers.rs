//! 76c and 76e on the renderer: the Downlevel tier draws a grid emitter's CPU fallback at its
//! reduced count, and an effect's particle lights light the scene through the clustered lights on
//! both tiers, within the frame's budget.
//!
//! Skips (passes with a message) when no adapter is available, unless `ACKEE_REQUIRE_GPU=1`.

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_fx::{GridDesc, Module, ParticleLightDesc, Tier, from_particles, lower};
use ackee_render::particles::{PARTICLE_LIGHT_BUDGET, ParticleLights, particle_lights};
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, ParticleEmitter, PostSettings,
    RenderError, Renderer,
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

fn smoke() -> ParticlesDesc {
    ParticlesDesc {
        rate: 120.0,
        max_particles: 400,
        lifetime: [1.5, 2.0],
        speed: [0.4, 0.8],
        spread_degrees: 20.0,
        gravity: [0.0, 0.8, 0.0],
        size: [0.15, 0.4],
        color_start: [0.8, 0.8, 0.8, 0.8],
        color_end: [0.5, 0.5, 0.5, 0.0],
        ..Default::default()
    }
}

fn run(desc: &ParticlesDesc, seconds: f32) -> ParticleEmitter {
    let mut emitter = ParticleEmitter::new(desc.clone(), None, 76);
    for _ in 0..(seconds * 60.0).round() as u32 {
        emitter.update(1.0 / 60.0, &Transform::default());
    }
    emitter
}

fn camera(world: &mut World) {
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.2, 5.0).looking_at(Vec3::new(0.0, 0.6, 0.0), Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
}

#[test]
fn the_downlevel_tier_draws_a_grid_emitters_cpu_fallback() {
    let Some(mut renderer) = headless_renderer(128, 96) else {
        return;
    };
    let mut emitter = from_particles("smoke", &smoke());
    emitter.update.push(Module::Grid(GridDesc::default()));
    let full = lower(&emitter, Tier::Full);
    let down = lower(&emitter, Tier::Downlevel);
    assert_eq!(down.particles.max_particles, 100);
    let a = run(&full.particles, 2.5);
    let b = run(&down.particles, 2.5);
    assert!(b.particles.len() <= 100 && b.particles.len() * 3 < a.particles.len());
    renderer.set_tier(ackee_render::Tier::Downlevel).unwrap();
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        ..Default::default()
    });
    let mut world = World::new();
    camera(&mut world);
    let live = b.particles.len() as u32;
    world.spawn_bundle((Transform::default(), b));
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    let lit = image.rgba8.chunks(4).filter(|p| p[0] > 20).count();
    assert!(lit > 100, "the fallback draws: {lit} pixels");
    assert_eq!(renderer.stats().particles, live);
}

fn lit_floor(renderer: &mut Renderer, lights: Option<ParticleLights>) -> (f64, u32) {
    let mut world = World::new();
    camera(&mut world);
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.5), Vec3::Y),
        DirectionalLight {
            intensity: 0.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    let mesh = renderer.upload_mesh(&ackee_asset::MeshData::plane(12.0, 1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.8, 0.8, 1.0],
        roughness: 0.8,
        ..Default::default()
    });
    world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));
    let embers = run(
        &ParticlesDesc {
            rate: 40.0,
            max_particles: 64,
            lifetime: [2.0, 2.0],
            speed: [0.1, 0.2],
            color_start: [1.0, 0.6, 0.3, 1.0],
            color_end: [1.0, 0.6, 0.3, 1.0],
            size: [0.05, 0.05],
            ..Default::default()
        },
        1.0,
    );
    let entity = world.spawn_bundle((Transform::from_xyz(0.0, 0.3, 0.0), embers));
    if let Some(lights) = lights {
        let _ = world.insert(entity, lights);
    }
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    let sum: f64 = image.rgba8.chunks(4).map(|p| f64::from(p[0])).sum();
    (
        sum / (image.rgba8.len() / 4) as f64,
        renderer.stats().local_lights,
    )
}

#[test]
fn particle_lights_light_the_scene_on_both_tiers() {
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let desc = ParticleLightDesc {
        intensity: 4000.0,
        range: 3.0,
        max_lights: 6,
        ..Default::default()
    };
    let lights = ParticleLights {
        color: desc.color,
        intensity: desc.intensity,
        range: desc.range,
        max_lights: desc.max_lights,
        fade_with_alpha: desc.fade_with_alpha,
    };
    let tiers: Vec<ackee_render::Tier> = if renderer.caps().tier == ackee_render::Tier::Full {
        vec![ackee_render::Tier::Full, ackee_render::Tier::Downlevel]
    } else {
        vec![ackee_render::Tier::Downlevel]
    };
    for tier in tiers {
        renderer.set_tier(tier).unwrap();
        renderer.set_post_settings(PostSettings {
            bloom_intensity: 0.0,
            ..Default::default()
        });
        let (dark, none) = lit_floor(&mut renderer, None);
        let (lit, count) = lit_floor(&mut renderer, Some(lights));
        println!("{tier:?}: mean red {dark:.2} unlit, {lit:.2} with {count} particle lights");
        assert_eq!(none, 0, "{tier:?}");
        assert_eq!(count, 6, "{tier:?}");
        assert!(
            lit > dark + 2.0,
            "{tier:?}: the floor is no brighter ({dark} to {lit})"
        );
    }
}

#[test]
fn particle_lights_keep_the_nearest_within_the_budget() {
    let emitters: Vec<(ParticleEmitter, ParticleLights)> = (0..20)
        .map(|i| {
            let mut e = run(
                &ParticlesDesc {
                    rate: 0.0,
                    burst: 20,
                    max_particles: 20,
                    speed: [0.0, 0.0],
                    lifetime: [5.0, 5.0],
                    ..Default::default()
                },
                0.1,
            );
            for p in &mut e.particles {
                p.position += Vec3::new(i as f32 * 2.0, 0.0, 0.0);
            }
            (
                e,
                ParticleLights {
                    color: [1.0; 3],
                    intensity: 10.0,
                    range: 1.0,
                    max_lights: 8,
                    fade_with_alpha: false,
                },
            )
        })
        .collect();
    // 20 emitters of 8 lights each: 160 wanted, the nearest 64 kept.
    let kept = particle_lights(
        emitters.iter().map(|(e, l)| (e, l)),
        Vec3::ZERO,
        PARTICLE_LIGHT_BUDGET,
    );
    assert_eq!(kept.len(), PARTICLE_LIGHT_BUDGET);
    let farthest = kept.iter().map(|l| l.position.x).fold(0.0, f32::max);
    assert!(
        farthest < 16.5,
        "a far light was kept over a near one: {farthest}"
    );
}
