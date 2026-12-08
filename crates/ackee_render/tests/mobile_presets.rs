//! A frame from each mobile preset on the Full and the Downlevel tier (Phase 100A9), against
//! the reference frames in `tests/golden/`, drawn on an Apple M2. Another GPU may round a
//! little differently; a preset that draws something else does not pass.
//!
//! Skips without a GPU unless `ACKEE_REQUIRE_GPU=1`; `ACKEE_BLESS=1` writes the references.

use std::path::PathBuf;

use ackee_asset::MeshData;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::mobile::MobilePreset;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, PointLight, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

/// Cubes on a floor out to 70 m, past where Low's and Mid's shadows end, with a sun that casts
/// them and a coloured lamp.
fn scene(renderer: &mut Renderer) -> World {
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let mut material = |color: [f32; 4]| {
        renderer.create_material(MaterialDesc {
            base_color: color,
            ..Default::default()
        })
    };
    let (floor, block) = (
        material([0.5, 0.5, 0.45, 1.0]),
        material([0.8, 0.3, 0.2, 1.0]),
    );
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 4.0, 8.0).looking_at(Vec3::new(0.0, 0.5, -10.0), Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.6, -0.7, -0.3), Vec3::Y),
        DirectionalLight {
            shadows: true,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(-2.0, 1.5, 2.0),
        PointLight {
            color: [0.2, 0.4, 1.0],
            intensity: 20_000.0,
            range: 8.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, -30.0).with_scale(Vec3::new(60.0, 1.0, 90.0)),
        MeshRenderer {
            mesh: cube,
            material: floor,
        },
    ));
    for step in 0..14 {
        let side = if step % 2 == 0 { -2.5 } else { 2.5 };
        world.spawn_bundle((
            Transform::from_xyz(side, 1.0, 2.0 - 5.0 * step as f32)
                .with_scale(Vec3::new(1.0, 2.0, 1.0)),
            MeshRenderer {
                mesh: cube,
                material: block,
            },
        ));
    }
    world
}

#[test]
fn each_preset_draws_its_reference_frame_on_both_tiers() {
    let mut renderer = match pollster::block_on(Renderer::headless(320, 180)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let tiers: &[Tier] = match renderer.caps().tier {
        Tier::Full => &[Tier::Full, Tier::Downlevel],
        Tier::Downlevel => &[Tier::Downlevel],
    };
    let world = scene(&mut renderer);
    for &tier in tiers {
        renderer.set_tier(tier).unwrap();
        let mut drawn = Vec::new();
        for preset in MobilePreset::ALL {
            let settings = preset.settings();
            renderer.set_scalability(settings.scalability);
            renderer.set_render_scale(settings.render_scale);
            // A few frames for anything that settles over time.
            for _ in 0..4 {
                renderer.render_world(&world).unwrap();
            }
            let image = renderer.read_pixels().unwrap();
            let path = golden.join(format!("{}_{tier:?}.png", preset.name()));
            if std::env::var_os("ACKEE_BLESS").is_some() {
                image.save_png(&path).unwrap();
            }
            let expected = ackee_asset::load_image(&path).unwrap();
            let error = ackee_render::testing::mean_error(&image, &expected);
            assert!(error < 1.0, "{preset:?} on {tier:?}: mean error {error:.3}");
            drawn.push(image);
        }
        // Each preset's picture is its own: the settings reach the frame.
        for pair in drawn.windows(2) {
            assert_ne!(pair[0].rgba8, pair[1].rgba8, "{tier:?}");
        }
    }
}
