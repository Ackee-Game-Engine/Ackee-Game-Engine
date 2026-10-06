//! The visibility switch (ADR 0062): an entity whose `Visibility` is off is left out of the
//! frame with everything under it -- its meshes, its lights and what they cast -- and the frame
//! is the frame drawn without them, while an editor's hidden entities stay hidden alongside.
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, PointLight, PostSettings, RenderError,
    RenderStats, Renderer, Tier, Visibility,
};
use ackee_scene::Transform;
use ackee_scene::hierarchy::{propagate_transforms, set_parent};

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

/// A floor in a low sun, seen from above; with `level`, a group standing on it: a cube, a
/// second cube under the first, and a red point light.
fn stage(renderer: &mut Renderer, level: bool) -> (World, Option<Entity>) {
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
        Transform::default().looking_to(Vec3::new(-0.6, -0.5, -0.3), Vec3::Y),
        DirectionalLight {
            intensity: 3.0,
            shadows: true,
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
    let group = level.then(|| {
        let group = world.spawn_bundle((Transform::from_xyz(2.0, 0.0, 0.0),));
        let piece = world.spawn_bundle((
            Transform::from_xyz(0.0, 0.5, 0.0),
            MeshRenderer {
                mesh: cube,
                material: grey,
            },
        ));
        let under = world.spawn_bundle((
            Transform::from_xyz(-4.0, 1.0, 0.0),
            MeshRenderer {
                mesh: cube,
                material: grey,
            },
        ));
        let lamp = world.spawn_bundle((
            Transform::from_xyz(0.0, 2.0, 3.0),
            PointLight {
                color: [1.0, 0.1, 0.1],
                intensity: 200_000.0,
                range: 10.0,
                ..Default::default()
            },
        ));
        set_parent(&mut world, piece, Some(group), false).unwrap();
        set_parent(&mut world, under, Some(piece), false).unwrap();
        set_parent(&mut world, lamp, Some(group), false).unwrap();
        group
    });
    propagate_transforms(&mut world);
    (world, group)
}

/// One frame, on a renderer of its own so that nothing carries over.
fn frame(
    tier: Tier,
    level: bool,
    edit: impl Fn(&mut World, Option<Entity>),
) -> Option<(ImageData, RenderStats)> {
    let mut renderer = headless_renderer()?;
    if renderer.caps().tier != tier && renderer.set_tier(tier).is_err() {
        return None;
    }
    let (mut world, group) = stage(&mut renderer, level);
    edit(&mut world, group);
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    Some((image, renderer.stats()))
}

#[test]
fn a_group_switched_off_draws_the_frame_drawn_without_it() {
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some((without, without_stats)) = frame(tier, false, |_, _| {}) else {
            return;
        };
        let (off, off_stats) = frame(tier, true, |world, group| {
            let _ = world.insert(group.unwrap(), Visibility { visible: false });
        })
        .unwrap();
        // Switched on is as good as never switched: the group shows, its lamp lit.
        let (on, on_stats) = frame(tier, true, |world, group| {
            let _ = world.insert(group.unwrap(), Visibility { visible: true });
        })
        .unwrap();
        assert_ne!(on.rgba8, without.rgba8, "{tier:?}: the group shows");
        assert_eq!(on_stats.local_lights, 1, "{tier:?}");
        assert_eq!(
            off.rgba8, without.rgba8,
            "{tier:?}: switched off, it is gone"
        );
        assert_eq!(off_stats, without_stats, "{tier:?}");
    }
}

/// Switching a group off and on again from one frame to the next, on one renderer, with an
/// editor's hidden entity alongside: each frame lists what is switched on and not hidden.
#[test]
fn the_switch_and_the_editor_s_hidden_entities_hide_together() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let (mut world, group) = stage(&mut renderer, true);
    let group = group.unwrap();
    let floor = world
        .query_ref::<(Entity, &MeshRenderer)>()
        .map(|(e, _)| e)
        .find(|&e| world.get::<ackee_scene::hierarchy::Parent>(e).is_none())
        .unwrap();
    let draws = |world: &World, renderer: &mut Renderer| {
        renderer.render_world(world).unwrap();
        (renderer.stats().visible, renderer.stats().local_lights)
    };
    let all = draws(&world, &mut renderer);
    assert_eq!(all.1, 1);
    let _ = world.insert(group, Visibility { visible: false });
    let off = draws(&world, &mut renderer);
    assert_eq!(off, (all.0 - 2, 0), "the group's two cubes and its lamp");
    renderer.set_hidden([floor].into_iter().collect());
    assert_eq!(
        draws(&world, &mut renderer),
        (all.0 - 3, 0),
        "and the floor"
    );
    world.get_mut::<Visibility>(group).unwrap().visible = true;
    assert_eq!(
        draws(&world, &mut renderer),
        (all.0 - 1, 1),
        "the floor alone"
    );
    renderer.set_hidden(Default::default());
    assert_eq!(draws(&world, &mut renderer), all);
}
