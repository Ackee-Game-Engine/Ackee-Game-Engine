//! Dynamic probes: what they see after tracing the clipmap, that every probe is refreshed
//! within eight frames, and that two runs agree.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set; the probes need the Full tier's compute passes.

use ackee_asset::MeshData;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, PROBE_UPDATE_FRACTION, ProbeSettings,
    ProbeSnapshot, RenderError, Renderer, VoxelSettings,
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

/// A white floor with a strongly coloured wall standing on it, under a sun, with the probes
/// and the clipmap on. The camera is at the origin, a metre up.
fn room(renderer: &mut Renderer, wall: [f32; 4]) -> World {
    renderer.set_voxel_settings(VoxelSettings {
        enabled: true,
        ..Default::default()
    });
    renderer.set_probe_settings(ProbeSettings {
        enabled: true,
        spacing: 1.0,
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0).looking_to(Vec3::NEG_Z, Vec3::Y),
        Camera {
            far: 200.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        // Travelling west and down, so it lights both the floor and the face of the wall that
        // looks back at the room. A sun straight overhead would leave that face black, and a
        // black wall bounces nothing.
        Transform::default().looking_to(Vec3::new(-1.0, -0.6, 0.0), Vec3::Y),
        DirectionalLight {
            // Almost no ambient: what the probes hold should be light that bounced off
            // something in the room, not a grey sky drowning it out.
            ambient: [0.01; 3],
            ..Default::default()
        },
    ));
    let floor = renderer.upload_mesh(&MeshData::plane(24.0, 1.0));
    let panel = renderer.upload_mesh(&MeshData::cube(6.0));
    let white = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.9, 0.9, 1.0],
        ..Default::default()
    });
    let coloured = renderer.create_material(MaterialDesc {
        base_color: wall,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: white,
        },
    ));
    // A wall 4 m to the west, its face looking back at the origin.
    world.spawn_bundle((
        Transform::from_xyz(-6.0, 3.0, 0.0),
        MeshRenderer {
            mesh: panel,
            material: coloured,
        },
    ));
    world
}

/// Renders `frames` frames and reads the finest cascade back.
fn trace(renderer: &mut Renderer, world: &World, frames: usize) -> Option<ProbeSnapshot> {
    for _ in 0..frames {
        renderer.render_world(world).unwrap();
    }
    renderer.read_probes(0)
}

fn brightness(irradiance: [f32; 3]) -> f32 {
    irradiance[0] + irradiance[1] + irradiance[2]
}

/// The probe nearest a world position.
fn nearest(probes: &ProbeSnapshot, position: Vec3) -> [u32; 3] {
    let grid = (position - probes.cascade.origin) / probes.cascade.spacing;
    [
        grid.x.round().clamp(0.0, 15.0) as u32,
        grid.y.round().clamp(0.0, 7.0) as u32,
        grid.z.round().clamp(0.0, 15.0) as u32,
    ]
}

#[test]
fn probes_pick_up_the_colour_of_what_is_around_them() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // A strongly red wall to the west.
    let world = room(&mut renderer, [0.8, 0.02, 0.02, 1.0]);
    let Some(probes) = trace(&mut renderer, &world, 32) else {
        assert!(!renderer.has_probes());
        return;
    };
    let beside_the_wall = nearest(&probes, Vec3::new(-2.0, 1.0, 0.0));
    let across_the_room = nearest(&probes, Vec3::new(6.0, 1.0, 0.0));
    let near = probes.average(beside_the_wall);
    let far = probes.average(across_the_room);
    assert!(brightness(near) > 0.0, "the probes see the room: {near:?}");
    assert!(
        near[0] > near[1] * 2.0,
        "a probe beside a red wall sees red: {near:?}"
    );
    assert!(
        near[0] > far[0],
        "the red is strongest beside the wall: {near:?} against {far:?}"
    );
    // Looking at the wall is redder than looking away from it.
    let toward = probes.irradiance_at(beside_the_wall, Vec3::NEG_X);
    let away = probes.irradiance_at(beside_the_wall, Vec3::X);
    assert!(
        toward[0] > away[0],
        "the wall is to the west: {toward:?} against {away:?}"
    );
}

#[test]
fn every_probe_is_refreshed_within_eight_frames() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = room(&mut renderer, [0.8, 0.02, 0.02, 1.0]);
    let Some(after_one) = trace(&mut renderer, &world, 1) else {
        return;
    };
    let lit = |probes: &ProbeSnapshot| -> usize {
        (0..16 * 8 * 16)
            .filter(|&index| {
                let probe = [
                    index as u32 % 16,
                    (index as u32 / 16) % 8,
                    index as u32 / (16 * 8),
                ];
                brightness(probes.average(probe)) > 0.0
            })
            .count()
    };
    let one = lit(&after_one);
    let total = 16 * 8 * 16;
    // One frame updates one probe in eight, and the rest are still black.
    assert!(
        (one as f32 - total as f32 / PROBE_UPDATE_FRACTION as f32).abs()
            < total as f32 / PROBE_UPDATE_FRACTION as f32 * 0.5,
        "{one} of {total} probes lit after one frame"
    );
    // After eight, every probe has traced at least once. The handful still black are the ones
    // inside the wall, where every ray meets the back of a surface and counts for nothing —
    // 13e is what marks those and stops them being read at all.
    let eight = lit(&trace(&mut renderer, &world, 7).unwrap());
    assert!(eight > total * 9 / 10, "{eight} of {total} probes lit");
}

#[test]
fn the_same_frames_give_the_same_probes_twice() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = room(&mut renderer, [0.8, 0.02, 0.02, 1.0]);
    let Some(first) = trace(&mut renderer, &world, 16) else {
        return;
    };
    // A second renderer from scratch, the same frames: the rays are a pure function of the
    // frame counter, so it must land in exactly the same place.
    let mut other = headless_renderer().expect("an adapter, since the first one worked");
    let world = room(&mut other, [0.8, 0.02, 0.02, 1.0]);
    let second = trace(&mut other, &world, 16).unwrap();
    assert_eq!(first, second);
}

#[test]
fn nothing_traces_until_the_probes_are_asked_for() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    assert!(!renderer.has_probes());
    assert_eq!(renderer.read_probes(0), None);
    let world = room(&mut renderer, [0.8, 0.02, 0.02, 1.0]);
    renderer.render_world(&world).unwrap();
    assert_eq!(renderer.has_probes(), renderer.read_probes(0).is_some());
    // Asking for probes asks for the clipmap they trace.
    assert_eq!(renderer.has_probes(), renderer.has_voxel_clipmap());
    renderer.set_probe_settings(ProbeSettings::default());
    assert!(!renderer.has_probes());
}
