//! The GPU scene: culling, instanced batches, uniform chunks on Downlevel and indirect draws
//! on Full.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::MeshData;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, OBJECT_CHUNK, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(160, 120)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A camera at (0, 12, 20) looking at the origin, a sun (with shadows if `shadows`), `count`
/// small cubes in a grid on the ground in front of it alternating between `materials`, and
/// `behind` cubes behind the camera.
fn grid_world(
    renderer: &mut Renderer,
    count: usize,
    behind: usize,
    materials: usize,
    shadows: bool,
) -> World {
    let mesh = renderer.upload_mesh(&MeshData::cube(0.4));
    let palette: Vec<_> = (0..materials)
        .map(|i| {
            renderer.create_material(MaterialDesc {
                base_color: [0.3 + 0.2 * i as f32, 0.6, 0.9 - 0.2 * i as f32, 1.0],
                ..Default::default()
            })
        })
        .collect();
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 12.0, 20.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.4, -1.0, -0.5), Vec3::Y),
        DirectionalLight {
            shadows,
            ..Default::default()
        },
    ));
    let side = (count as f32).sqrt().ceil() as usize;
    for i in 0..count {
        let (x, z) = ((i % side) as f32, (i / side) as f32);
        world.spawn_bundle((
            Transform::from_xyz(
                (x - side as f32 / 2.0) * 0.8,
                0.2,
                (z - side as f32 / 2.0) * 0.8,
            ),
            MeshRenderer {
                mesh,
                material: palette[i % materials],
            },
        ));
    }
    for i in 0..behind {
        world.spawn_bundle((
            Transform::from_xyz(i as f32, 12.0, 40.0),
            MeshRenderer {
                mesh,
                material: palette[0],
            },
        ));
    }
    world
}

#[test]
fn equal_meshes_draw_instanced_and_culled_meshes_are_skipped() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // The CPU's own batching and culling, so the GPU-driven path is off: it culls per meshlet
    // on the GPU instead and leaves these counters to the meshes it does not drive.
    // `crates/ackee_render/tests/meshlets.rs` is where that path is tested.
    let _ = renderer.set_gpu_driven(false);
    // No shadows: the tiers have different cascade counts, and this compares their objects.
    let world = grid_world(&mut renderer, 300, 40, 1, false);
    renderer.render_world(&world).unwrap();
    let stats = renderer.stats();
    assert_eq!(stats.visible, 300);
    assert_eq!(stats.culled, 40, "the cubes behind the camera");
    let full = renderer.caps().tier == Tier::Full;
    if full {
        assert_eq!(stats.forward_draws, 1, "one instanced draw: {stats:?}");
        let indirect = renderer
            .device()
            .features()
            .contains(ackee_render::wgpu::Features::INDIRECT_FIRST_INSTANCE);
        assert_eq!(stats.indirect, indirect);
    }
    let image = renderer.read_pixels().unwrap();

    // Without the culled cubes the frame is the same.
    let visible_only = grid_world(&mut renderer, 300, 0, 1, false);
    renderer.render_world(&visible_only).unwrap();
    assert!(renderer.read_pixels().unwrap().rgba8 == image.rgba8);

    // Downlevel splits the same draws at uniform chunk boundaries and renders the same.
    renderer.set_tier(Tier::Downlevel).unwrap();
    renderer.render_world(&world).unwrap();
    let stats = renderer.stats();
    assert_eq!(
        stats.forward_draws as usize,
        300usize.div_ceil(OBJECT_CHUNK)
    );
    assert!(!stats.indirect);
    assert!(
        renderer.read_pixels().unwrap().rgba8 == image.rgba8,
        "Full and Downlevel frames match"
    );
    if full {
        renderer.set_tier(Tier::Full).unwrap();
    }
}

#[test]
fn draws_batch_by_material_whatever_the_world_order() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // The CPU's batching, so the GPU-driven path is off; see the test above.
    let _ = renderer.set_gpu_driven(false);
    // 20 cubes alternating between two materials in the world.
    let world = grid_world(&mut renderer, 20, 0, 2, true);
    renderer.render_world(&world).unwrap();
    let stats = renderer.stats();
    assert_eq!(stats.visible, 20);
    assert_eq!(stats.forward_draws, 2, "{stats:?}");
    // Per cascade the cubes cast in, one batch: shadows don't need the material.
    assert!(stats.shadow_cascades > 0);
    assert_eq!(stats.shadow_casters % 20, 0, "{stats:?}");
    assert_eq!(stats.shadow_draws, stats.shadow_casters / 20, "{stats:?}");
}

#[test]
fn shadow_casters_are_culled_against_the_light() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // The CPU's per-view caster culling, so the GPU-driven path is off; see the test above.
    let _ = renderer.set_gpu_driven(false);
    let world = grid_world(&mut renderer, 4, 0, 1, true);
    renderer.render_world(&world).unwrap();
    let casters = renderer.stats().shadow_casters;
    let mut world = grid_world(&mut renderer, 4, 0, 1, true);
    // Far outside every cascade.
    let mesh = renderer.upload_mesh(&MeshData::cube(0.4));
    let material = renderer.create_material(MaterialDesc::default());
    world.spawn_bundle((
        Transform::from_xyz(500.0, 0.0, 0.0),
        MeshRenderer { mesh, material },
    ));
    renderer.render_world(&world).unwrap();
    let stats = renderer.stats();
    assert_eq!((stats.visible, stats.culled), (4, 1));
    assert_eq!(
        stats.shadow_casters, casters,
        "the far cube casts into no cascade"
    );
}

/// Materials made apart that say the same thing draw as one batch, and the picture is the one
/// two batches drew; one that differs in a single number keeps its own.
#[test]
fn materials_that_say_the_same_thing_draw_as_one() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // The CPU's batching, so the GPU-driven path is off; see the tests above.
    let _ = renderer.set_gpu_driven(false);
    let mesh = renderer.upload_mesh(&MeshData::cube(0.5));
    let mut shot = |second: MaterialDesc| {
        let mut world = grid_world(&mut renderer, 0, 0, 1, false);
        let first = renderer.create_material(MaterialDesc::default());
        let second = renderer.create_material(second);
        assert_ne!(first, second);
        for (x, material) in [(-1.0, first), (0.0, second), (1.0, first)] {
            world.spawn_bundle((
                Transform::from_xyz(x, 0.2, 0.0),
                MeshRenderer { mesh, material },
            ));
        }
        renderer.render_world(&world).unwrap();
        (
            renderer.stats().forward_draws,
            renderer.read_pixels().unwrap(),
        )
    };
    let (alike, twins) = shot(MaterialDesc::default());
    // Told apart by a number too small to show.
    let (apart, separate) = shot(MaterialDesc {
        alpha_cutoff: 0.49,
        ..Default::default()
    });
    assert_eq!((alike, apart), (1, 2));
    assert!(twins.rgba8 == separate.rgba8, "the same picture either way");
}
