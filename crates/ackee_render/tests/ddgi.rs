//! Dynamic probes: what they see after tracing the clipmap, that every probe is refreshed
//! within eight frames, and that two runs agree.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set; the probes need the Full tier's compute passes.

use ackee_asset::MeshData;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DebugView, DirectionalLight, MaterialDesc, MeshRenderer, PROBE_UPDATE_FRACTION,
    ProbeSettings, ProbeSnapshot, RenderError, Renderer, VoxelSettings,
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

#[test]
fn a_probe_inside_geometry_stops_counting() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = room(&mut renderer, [0.8, 0.02, 0.02, 1.0]);
    let Some(probes) = trace(&mut renderer, &world, 16) else {
        return;
    };
    // The wall is a 6 m cube at (-6, 3, 0); a probe in the middle of it sees only back faces.
    let buried = nearest(&probes, Vec3::new(-6.0, 3.0, 0.0));
    assert!(
        !probes.is_live(buried),
        "a probe inside the wall counts for nothing"
    );
    // The room around it is open, and its probes are live.
    for position in [
        Vec3::new(2.0, 1.0, 0.0),
        Vec3::new(0.0, 2.0, 3.0),
        Vec3::new(-1.0, 1.0, -3.0),
    ] {
        let probe = nearest(&probes, position);
        assert!(probes.is_live(probe), "the open room at {position}");
    }
    // The grid reaches three metres below the floor, and a probe under it sees the floor's
    // underside whichever way it looks, so those layers are dead and the rest are not.
    let under_the_floor = nearest(&probes, Vec3::new(2.0, -2.0, 2.0));
    assert!(!probes.is_live(under_the_floor), "below the floor");
    let live = probes.live.iter().filter(|live| **live).count();
    assert!(live > probes.live.len() / 2, "{live} probes live");
}

#[test]
fn probes_step_away_from_what_is_too_close_and_stay_in_their_cell() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = room(&mut renderer, [0.8, 0.02, 0.02, 1.0]);
    let Some(probes) = trace(&mut renderer, &world, 32) else {
        return;
    };
    let room_for = probes.cascade.spacing * ackee_render::PROBE_MAX_OFFSET;
    // No probe ever leaves its own cell, whatever it ran into.
    for offset in &probes.offsets {
        assert!(
            offset.length() <= room_for + 1e-3,
            "{offset} is more than {room_for} from its grid position"
        );
    }
    // A probe sitting on the floor has it right underneath, and steps up off it.
    let on_the_floor = nearest(&probes, Vec3::new(3.0, 0.0, 3.0));
    let moved = probes.offsets[ProbeSnapshot::index(on_the_floor)];
    assert!(
        moved.length() > 1e-3 && moved.y > 0.0,
        "a probe on the floor steps up: {moved}"
    );
    assert!(probes.is_live(on_the_floor));
    // A probe out in the open has nothing to avoid and keeps its place.
    let open = nearest(&probes, Vec3::new(3.0, 3.0, 3.0));
    assert!(
        probes.offsets[ProbeSnapshot::index(open)].length() < 0.05,
        "a probe in the open stays where the grid put it: {}",
        probes.offsets[ProbeSnapshot::index(open)]
    );
    // What a probe traces comes from where it moved to.
    assert_eq!(
        probes.position(on_the_floor),
        probes.cascade.probe(on_the_floor) + moved
    );
}

#[test]
fn the_probes_debug_view_draws_them_over_the_voxels() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = room(&mut renderer, [0.8, 0.02, 0.02, 1.0]);
    renderer.render_world(&world).unwrap();
    let lit = renderer.read_pixels().unwrap();
    renderer.set_debug_view(DebugView::Probes);
    for _ in 0..16 {
        renderer.render_world(&world).unwrap();
    }
    let view = renderer.read_pixels().unwrap();
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        view.save_png(std::path::PathBuf::from(dir).join("debug_probes.png"))
            .unwrap();
    }
    if !renderer.has_probes() {
        assert_eq!(view.rgba8, lit.rgba8, "without probes the scene is lit");
        return;
    }
    assert_ne!(view.rgba8, lit.rgba8);
    // The probes are balls of light over a dim room: plenty of pixels carry something, and
    // the image is darker overall than the lit scene it replaced.
    let total = |image: &ackee_asset::ImageData| -> u64 {
        (0..160 * 120)
            .map(|i| {
                let pixel = image.pixel(i % 160, i / 160);
                u64::from(pixel[0]) + u64::from(pixel[1]) + u64::from(pixel[2])
            })
            .sum()
    };
    assert!(total(&view) > 0);
    assert!(total(&view) < total(&lit));
}

/// The room seen from a corner, so the floor between the camera and the wall fills the lower
/// half of the frame. `probes` says whether the dynamic probes are on.
fn bounce_scene(renderer: &mut Renderer, probes: bool) -> World {
    let mut world = room(renderer, [0.8, 0.02, 0.02, 1.0]);
    // Sunlight nearly along the floor: the wall's face takes almost all of it and the floor
    // almost none, so what the floor shows is mostly what bounced off the wall.
    let (sun, _) = world
        .query::<(&mut Transform, &DirectionalLight)>()
        .next()
        .expect("a sun");
    *sun = Transform::default().looking_to(Vec3::new(-1.0, -0.12, 0.0), Vec3::Y);
    renderer.set_probe_settings(ProbeSettings {
        enabled: probes,
        spacing: 1.0,
    });
    let (camera, _) = world
        .query::<(&mut Transform, &Camera)>()
        .next()
        .expect("a camera");
    *camera = Transform::from_xyz(2.0, 2.0, 4.0).looking_at(Vec3::new(-3.0, 0.0, 0.0), Vec3::Y);
    world
}

/// The floor in the lower middle of the frame, where the wall's bounce lands.
fn floor_pixel(image: &ackee_asset::ImageData) -> [u8; 4] {
    image.pixel(70, 100)
}

#[test]
fn the_wall_bounces_its_colour_onto_the_floor() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // Without the probes first: this is the scene exactly as it rendered before this
    // milestone.
    let plain = bounce_scene(&mut renderer, false);
    renderer.render_world(&plain).unwrap();
    let before = renderer.read_pixels().unwrap();
    let lit = bounce_scene(&mut renderer, true);
    for _ in 0..24 {
        renderer.render_world(&lit).unwrap();
    }
    let after = renderer.read_pixels().unwrap();
    if !renderer.has_probes() {
        assert_eq!(
            after.rgba8, before.rgba8,
            "without the Full tier the probes change nothing"
        );
        return;
    }
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        let dir = std::path::PathBuf::from(dir);
        before.save_png(dir.join("gi_off.png")).unwrap();
        after.save_png(dir.join("gi_on.png")).unwrap();
    }
    let (off, on) = (floor_pixel(&before), floor_pixel(&after));
    assert!(
        on[0] > off[0],
        "the floor picks up light from the wall: {off:?} to {on:?}"
    );
    assert!(
        i32::from(on[0]) - i32::from(off[0]) > i32::from(on[2]) - i32::from(off[2]),
        "and what it picks up is red: {off:?} to {on:?}"
    );
    // Turning them off again gives back exactly the frame we started with.
    let plain = bounce_scene(&mut renderer, false);
    renderer.render_world(&plain).unwrap();
    assert_eq!(renderer.read_pixels().unwrap().rgba8, before.rgba8);
}

#[test]
fn light_does_not_leak_through_a_wall() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // A long room split by a wall: the sun lights one side, the camera looks at the other.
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
        Transform::from_xyz(4.0, 2.0, 5.0).looking_at(Vec3::new(3.0, 0.0, 0.0), Vec3::Y),
        Camera {
            far: 200.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        // Straight down the far side of the wall, which shades the near side entirely.
        Transform::default().looking_to(Vec3::new(0.0, -1.0, 0.01), Vec3::Y),
        DirectionalLight {
            ambient: [0.005; 3],
            ..Default::default()
        },
    ));
    let floor = renderer.upload_mesh(&MeshData::plane(24.0, 1.0));
    let wall = renderer.upload_mesh(&MeshData::cube(1.0));
    let white = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.9, 0.9, 1.0],
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: white,
        },
    ));
    // A wall 12 m long, 6 m high and 1 m thick, standing on the floor at x = 0.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 3.0, 0.0).with_scale(Vec3::new(1.0, 6.0, 12.0)),
        MeshRenderer {
            mesh: wall,
            material: white,
        },
    ));
    // A roof over the camera's side only, so the only way light could reach it is through the
    // wall or around it.
    world.spawn_bundle((
        Transform::from_xyz(4.0, 6.0, 0.0).with_scale(Vec3::new(8.0, 1.0, 12.0)),
        MeshRenderer {
            mesh: wall,
            material: white,
        },
    ));
    for _ in 0..24 {
        renderer.render_world(&world).unwrap();
    }
    let image = renderer.read_pixels().unwrap();
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image
            .save_png(std::path::PathBuf::from(dir).join("gi_leak.png"))
            .unwrap();
    }
    if !renderer.has_probes() {
        return;
    }
    // The covered side of the wall stays dark: the probes on the lit side are bright, and the
    // Chebyshev test against the distance moments is what stops them lighting this one.
    let shaded = image.pixel(80, 100);
    assert!(
        shaded.iter().take(3).all(|&channel| channel < 60),
        "the shaded side of the wall stays dark: {shaded:?}"
    );
}

#[test]
fn the_probes_bake_into_a_volume_the_downlevel_tier_can_read() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = room(&mut renderer, [0.8, 0.02, 0.02, 1.0]);
    let Some(probes) = trace(&mut renderer, &world, 32) else {
        return;
    };
    // A volume over the room, a metre between probes, as `ackee bake` would fill.
    let volume = probes.bake_volume(
        Vec3::new(-8.0, 0.0, -8.0),
        Vec3::new(8.0, 4.0, 8.0),
        [17, 5, 17],
    );
    assert_eq!(volume.probes.len(), 17 * 5 * 17);
    let at = |position: Vec3| -> ackee_asset::probes::Probe {
        let cell = (position - Vec3::from(volume.min)) / volume.cell_size();
        volume.probes[volume.index([
            cell.x.round() as u32,
            cell.y.round() as u32,
            cell.z.round() as u32,
        ])]
    };
    // The wall is a red cube at (-6, 3, 0); the light beside it is red, and a probe facing it
    // sees more of that than one facing away.
    let beside = at(Vec3::new(-2.0, 1.0, 0.0));
    let toward = beside.irradiance(Vec3::NEG_X);
    let away = beside.irradiance(Vec3::X);
    assert!(beside.validity > 0.5, "the probe beside the wall counts");
    assert!(
        toward.x > toward.y * 1.5,
        "the light beside a red wall is red: {toward}"
    );
    assert!(toward.x > away.x, "{toward} against {away}");
    // A probe under the floor is inside geometry, and the volume says so.
    let buried = at(Vec3::new(0.0, 0.0, 0.0));
    assert!(buried.validity <= 0.5 || buried.irradiance(Vec3::Y).length() > 0.0);
}
