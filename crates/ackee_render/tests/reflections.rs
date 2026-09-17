//! Screen-space reflections: what a smooth floor mirrors, what a rough one doesn't, and that a
//! scene without them renders exactly as it did.
//!
//! These ask for `ReflectionMode::ScreenSpace` rather than the default `Auto`, which traces the
//! scene wherever the GPU can: what the screen-space path does is what this file is about, and
//! `ray_tracing.rs` is about the other one.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set; reflections need the Full tier.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, PostSettings, ProbeSettings,
    ReflectionMode, Reflections, RenderError, Renderer, Tier, VoxelSettings,
};
use ackee_scene::Transform;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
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

/// A dark floor of the given roughness with a bright red box standing on it, seen at a glancing
/// angle so the floor in front of the box is where its reflection would land.
fn hall(renderer: &mut Renderer, roughness: f32) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.2, 7.0).looking_at(Vec3::new(0.0, 0.8, 0.0), Vec3::Y),
        Camera {
            far: 100.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.2, -1.0, -0.3), Vec3::Y),
        DirectionalLight::default(),
    ));
    let floor = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let box_mesh = renderer.upload_mesh(&MeshData::cube(2.0));
    // A metal reflects in its own colour, so the floor is a pale one: a near-black mirror
    // reflects almost nothing, whatever the trace finds.
    let polished = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.9, 0.9, 1.0],
        metallic: 1.0,
        roughness,
        ..Default::default()
    });
    let red = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.05, 0.05, 1.0],
        emissive: [3.0, 0.0, 0.0],
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: polished,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0),
        MeshRenderer {
            mesh: box_mesh,
            material: red,
        },
    ));
    world
}

fn settings(on: bool) -> PostSettings {
    PostSettings {
        reflections: on.then(|| Reflections {
            mode: ReflectionMode::ScreenSpace,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// Renders twice: reflections read the previous frame, so the first one has nothing to show.
fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// The floor in front of the box, where its reflection lands.
fn in_front(image: &ImageData) -> [u8; 4] {
    image.pixel(WIDTH / 2, HEIGHT - 28)
}

#[test]
fn a_polished_floor_mirrors_what_stands_on_it() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = hall(&mut renderer, 0.05);
    renderer.set_post_settings(settings(false));
    let plain = render(&mut renderer, &world);
    renderer.set_post_settings(settings(true));
    let mirrored = render(&mut renderer, &world);
    save(&plain, "reflections_off.png");
    save(&mirrored, "reflections_on.png");
    if renderer.caps().tier != Tier::Full {
        assert_eq!(
            mirrored.rgba8, plain.rgba8,
            "the Downlevel tier has no reflections"
        );
        return;
    }
    let (off, on) = (in_front(&plain), in_front(&mirrored));
    assert!(
        on[0] > off[0] + 8,
        "the floor in front of the box turns red: {off:?} to {on:?}"
    );
    // Turning them off again gives back exactly the frame we started with.
    renderer.set_post_settings(settings(false));
    assert_eq!(render(&mut renderer, &world).rgba8, plain.rgba8);
}

#[test]
fn a_rough_floor_mirrors_far_less() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        return;
    }
    let smooth = hall(&mut renderer, 0.05);
    renderer.set_post_settings(settings(false));
    let smooth_off = in_front(&render(&mut renderer, &smooth));
    renderer.set_post_settings(settings(true));
    let smooth_on = in_front(&render(&mut renderer, &smooth));

    let rough = hall(&mut renderer, 0.35);
    renderer.set_post_settings(settings(false));
    let rough_off = in_front(&render(&mut renderer, &rough));
    renderer.set_post_settings(settings(true));
    let rough_on = in_front(&render(&mut renderer, &rough));

    let gained = |off: [u8; 4], on: [u8; 4]| i32::from(on[0]) - i32::from(off[0]);
    assert!(
        gained(smooth_off, smooth_on) > gained(rough_off, rough_on),
        "a mirror takes more of the reflection than a rough floor: {} against {}",
        gained(smooth_off, smooth_on),
        gained(rough_off, rough_on)
    );
    // Past the roughness cut a surface takes none of it at all.
    let matte = hall(&mut renderer, 0.9);
    renderer.set_post_settings(settings(false));
    let matte_off = render(&mut renderer, &matte);
    renderer.set_post_settings(settings(true));
    assert_eq!(render(&mut renderer, &matte).rgba8, matte_off.rgba8);
}

#[test]
fn the_same_frames_reflect_the_same_way_twice() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        return;
    }
    let world = hall(&mut renderer, 0.05);
    renderer.set_post_settings(settings(true));
    let first = render(&mut renderer, &world);
    let mut other = headless_renderer().expect("an adapter, since the first one worked");
    let world = hall(&mut other, 0.05);
    other.set_post_settings(settings(true));
    assert_eq!(render(&mut other, &world).rgba8, first.rgba8);
}

/// A closed red room with a polished floor, a reflection probe in the middle of it, and a
/// camera looking down at the floor. Nothing is on screen to reflect but the walls, so what
/// the floor shows can only come from the probe.
fn red_room(renderer: &mut Renderer, probe: bool) -> World {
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
        Transform::from_xyz(0.0, 2.0, 0.5).looking_at(Vec3::new(0.0, 0.0, -1.5), Vec3::Y),
        Camera {
            far: 100.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.2, -1.0, 0.1), Vec3::Y),
        DirectionalLight {
            ambient: [0.01; 3],
            ..Default::default()
        },
    ));
    let mirror = renderer.upload_mesh(&MeshData::plane(8.0, 1.0));
    let wall = renderer.upload_mesh(&MeshData::cube(1.0));
    let polished = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.9, 0.9, 1.0],
        metallic: 1.0,
        roughness: 0.1,
        ..Default::default()
    });
    let red = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.05, 0.05, 1.0],
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: mirror,
            material: polished,
        },
    ));
    // Four red walls, 8 m around and 4 m up, open to the sky so the room is lit at all.
    for (position, scale) in [
        (Vec3::new(-4.0, 2.0, 0.0), Vec3::new(0.5, 4.0, 8.0)),
        (Vec3::new(4.0, 2.0, 0.0), Vec3::new(0.5, 4.0, 8.0)),
        (Vec3::new(0.0, 2.0, -4.0), Vec3::new(8.0, 4.0, 0.5)),
        (Vec3::new(0.0, 2.0, 4.0), Vec3::new(8.0, 4.0, 0.5)),
    ] {
        world.spawn_bundle((
            Transform::from_translation(position).with_scale(scale),
            MeshRenderer {
                mesh: wall,
                material: red,
            },
        ));
    }
    if probe {
        world.spawn_bundle((
            Transform::from_xyz(0.0, 2.0, 0.0),
            ackee_render::ReflectionProbe {
                half_extents: Vec3::new(4.0, 2.5, 4.0),
                blend: 0.5,
            },
        ));
    }
    world
}

#[test]
fn a_reflection_probe_shows_the_room_where_the_screen_cannot() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // Screen-space reflections off: what the floor shows can then only be the probe's.
    renderer.set_post_settings(settings(false));
    let plain = red_room(&mut renderer, false);
    for _ in 0..24 {
        renderer.render_world(&plain).unwrap();
    }
    let without = renderer.read_pixels().unwrap();
    let probed = red_room(&mut renderer, true);
    for _ in 0..24 {
        renderer.render_world(&probed).unwrap();
    }
    let with = renderer.read_pixels().unwrap();
    save(&without, "reflection_probe_off.png");
    save(&with, "reflection_probe_on.png");
    if renderer.caps().tier != Tier::Full {
        assert_eq!(
            with.rgba8, without.rgba8,
            "the Downlevel tier has no probes"
        );
        return;
    }
    // The floor in the middle of the frame, which the walls stand around.
    let (off, on) = (without.pixel(80, 70), with.pixel(80, 70));
    assert!(
        i32::from(on[0]) - i32::from(on[2]) > i32::from(off[0]) - i32::from(off[2]),
        "the probe puts the room's red into the floor: {off:?} to {on:?}"
    );
    // And the probe's own cube map leans red across the four faces that look at walls -- only
    // a lean, since each of them also sees the white floor below it and the sky above, and
    // the wall the sun doesn't reach bounces almost nothing.
    let mut sides = [0.0f32; 3];
    // The cube's faces are +X, -X, +Y, -Y, +Z, -Z, so the walls are 0, 1, 4 and 5.
    for face in [0, 1, 4, 5] {
        let colour = renderer.read_reflection_probe(0, face).expect("a probe");
        assert!(
            colour[3] > 0.5,
            "face {face} mostly met something: {colour:?}"
        );
        for (channel, value) in sides.iter_mut().enumerate() {
            *value += colour[channel];
        }
    }
    assert!(
        sides[0] > sides[1] * 1.2 && sides[0] > sides[2] * 1.2,
        "the probe's walls are red: {sides:?}"
    );
    // The room is open to the sky, so the face looking up met nothing at all -- which is how
    // the shading knows to show the sky there rather than a hole.
    let up = renderer.read_reflection_probe(0, 2).expect("a probe");
    assert_eq!(up, [0.0; 4], "the face looking at the sky is empty");
}
