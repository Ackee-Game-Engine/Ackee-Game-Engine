//! What a frame's passes load from and store to memory (Phase 100A10): on a tile-based GPU both
//! cost bandwidth, so nothing is loaded that was not written and nothing stored that is not
//! used. A development build audits its own frames, and this reads what it found.
//!
//! Skips without a GPU unless `ACKEE_REQUIRE_GPU=1`.

use ackee_asset::MeshData;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::mobile::MobilePreset;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MaterialTemplate, MeshRenderer, OutlineSettings,
    RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

#[test]
fn no_pass_loads_or_stores_for_nothing() {
    let mut renderer = match pollster::block_on(Renderer::headless(320, 180)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(error)) => {
            assert!(std::env::var_os("ACKEE_REQUIRE_GPU").is_none(), "{error}");
            eprintln!("skipped: no GPU ({error})");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.6, -0.7, -0.3), Vec3::Y),
        DirectionalLight {
            shadows: true,
            ..Default::default()
        },
    ));
    for (at, template) in [
        (-1.0, MaterialTemplate::Lit),
        (1.0, MaterialTemplate::Transparent),
    ] {
        let material = renderer.create_material(MaterialDesc {
            template,
            ..Default::default()
        });
        world.spawn_bundle((
            Transform::from_xyz(at, 0.0, 0.0),
            MeshRenderer {
                mesh: cube,
                material,
            },
        ));
    }
    for tier in [Tier::Full, Tier::Downlevel] {
        if renderer.set_tier(tier).is_err() {
            continue;
        }
        for preset in MobilePreset::ALL {
            renderer.set_scalability(preset.settings().scalability);
            for (outline, reuse) in [
                (None, false),
                (None, true),
                (Some(OutlineSettings::default()), false),
            ] {
                renderer.set_outline(outline);
                renderer.set_depth_reuse(reuse);
                for _ in 0..3 {
                    renderer.render_world(&world).expect("a frame");
                }
            }
        }
    }
    let warnings = renderer.tile_warnings();
    assert!(warnings.is_empty(), "{warnings:#?}");
}
