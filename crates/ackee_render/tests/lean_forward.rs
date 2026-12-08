//! The lean forward shader (Phase 100A23): what Apple's GPUs draw plain materials with. Its
//! picture is the whole shader's, whatever the frame and the materials have.
//!
//! Skips without a GPU unless `ACKEE_REQUIRE_GPU=1`. Where the lean pipelines are not built
//! (every other GPU), both pictures are the whole shader's.

use ackee_asset::{MaterialExtensions, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MaterialTemplate, MeshRenderer, PointLight,
    RenderError, Renderer, Tier, ToonSettings,
};
use ackee_scene::Transform;

/// Boxes of plain, metal, cut-out and lacquered materials on a floor, under a sun that casts
/// their shadows through two cascades and a lamp.
fn scene(renderer: &mut Renderer, lamp: bool) -> World {
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 4.0, 8.0).looking_at(Vec3::new(0.0, 0.5, -6.0), Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.6, -0.7, -0.3), Vec3::Y),
        DirectionalLight {
            shadows: true,
            ..Default::default()
        },
    ));
    if lamp {
        world.spawn_bundle((
            Transform::from_xyz(-2.0, 1.5, 2.0),
            PointLight {
                color: [0.2, 0.4, 1.0],
                intensity: 20_000.0,
                range: 8.0,
                ..Default::default()
            },
        ));
    }
    let mut place = |desc: MaterialDesc, at: Vec3, scale: Vec3| {
        let material = renderer.create_material(desc);
        world.spawn_bundle((
            Transform::from_translation(at).with_scale(scale),
            MeshRenderer {
                mesh: cube,
                material,
            },
        ));
    };
    place(
        MaterialDesc::default(),
        Vec3::new(0.0, -0.5, -20.0),
        Vec3::new(60.0, 1.0, 70.0),
    );
    let plain = MaterialDesc {
        base_color: [0.8, 0.3, 0.2, 1.0],
        ..Default::default()
    };
    let kinds = [
        plain,
        MaterialDesc {
            metallic: 1.0,
            roughness: 0.25,
            ..plain
        },
        MaterialDesc {
            template: MaterialTemplate::Masked,
            ..plain
        },
        MaterialDesc {
            extensions: MaterialExtensions {
                clearcoat: 1.0,
                ..Default::default()
            },
            ..plain
        },
    ];
    for step in 0..16 {
        place(
            kinds[step % kinds.len()],
            Vec3::new(step as f32 % 5.0 * 1.6 - 3.2, 1.0, 2.0 - 2.5 * step as f32),
            Vec3::new(1.0, 2.0, 1.0),
        );
    }
    world
}

#[test]
fn the_lean_shader_draws_what_the_whole_one_does() {
    let mut renderer = match pollster::block_on(Renderer::headless(320, 180)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(error)) => {
            assert!(std::env::var_os("ACKEE_REQUIRE_GPU").is_none(), "{error}");
            eprintln!("skipped: no GPU ({error})");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    // Without the lamp the frame is a bare one.
    let worlds = [true, false].map(|lamp| scene(&mut renderer, lamp));
    for tier in [Tier::Full, Tier::Downlevel] {
        if renderer.set_tier(tier).is_err() {
            continue;
        }
        for (name, toon, reuse) in [
            ("plain", None, false),
            ("depth reuse", None, true),
            ("toon", Some(ToonSettings::default()), false),
        ] {
            renderer.set_toon(toon);
            renderer.set_depth_reuse(reuse);
            for world in &worlds {
                let [lean, whole] = [true, false].map(|on| {
                    renderer.set_lean_forward(on);
                    for _ in 0..8 {
                        renderer.render_world(world).expect("a frame");
                    }
                    renderer.read_pixels().expect("its pixels").rgba8
                });
                let worst = lean.iter().zip(&whole).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(worst <= Some(1), "{name} on {tier:?}: {worst:?} apart");
            }
        }
    }
}
