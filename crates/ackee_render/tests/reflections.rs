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

/// Renders a world until the voxel clipmap has the scene in it, then stands probes in it and
/// renders on: a probe traces all six faces the frame it appears, and that frame should have
/// something to trace.
fn render_with_probes(
    renderer: &mut Renderer,
    world: &mut World,
    probes: &[(Vec3, ackee_render::ReflectionProbe)],
) {
    for _ in 0..12 {
        renderer.render_world(world).unwrap();
    }
    for (position, probe) in probes {
        world.spawn_bundle((Transform::from_translation(*position), *probe));
    }
    for _ in 0..4 {
        renderer.render_world(world).unwrap();
    }
}

#[test]
fn a_scene_holds_as_many_probes_as_the_renderer_does() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_post_settings(settings(false));
    let mut world = red_room(&mut renderer, false);
    // Every slot filled at once, which is the most a frame ever traces and filters: the
    // buffer of dispatches was once sized for a single probe, and a second overran it.
    // Spread across the room however many there are, so every one has walls to see.
    let count = ackee_render::MAX_REFLECTION_PROBES;
    let probes: Vec<_> = (0..count)
        .map(|slot| {
            let x = -2.8 + 5.6 * slot as f32 / (count - 1).max(1) as f32;
            (
                Vec3::new(x, 1.5, 0.0),
                ackee_render::ReflectionProbe {
                    half_extents: Vec3::new(0.4, 1.5, 3.5),
                    blend: 0.1,
                },
            )
        })
        .collect();
    render_with_probes(&mut renderer, &mut world, &probes);
    if renderer.caps().tier != Tier::Full {
        return;
    }
    for slot in 0..probes.len() {
        // The faces that look along the room at its end walls.
        for face in [4, 5] {
            let colour = renderer.read_reflection_probe(slot, face).expect("a probe");
            assert!(
                colour[3] > 0.5 && colour[0] > 0.0,
                "probe {slot} traced face {face}: {colour:?}"
            );
        }
    }
}

/// A closed grey room, dark but for two small bright panels: one on the far wall beside the
/// corner, so its glow falls across the edge between two of a probe's faces, and one overhead.
/// The scene the box-filtered mips showed as hard blocks of light.
fn panel_room(renderer: &mut Renderer) -> World {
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
        Transform::from_xyz(0.0, 2.0, 3.0).looking_at(Vec3::new(0.0, 1.5, -4.0), Vec3::Y),
        Camera {
            far: 100.0,
            ..Default::default()
        },
    ));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.2, 0.2, 0.2, 1.0],
        roughness: 0.6,
        ..Default::default()
    });
    let panel = renderer.create_material(MaterialDesc {
        base_color: [1.0, 1.0, 1.0, 1.0],
        emissive: [40.0, 40.0, 40.0],
        ..Default::default()
    });
    for (position, scale, material) in [
        (Vec3::new(0.0, -0.25, 0.0), Vec3::new(8.5, 0.5, 8.5), grey),
        (Vec3::new(0.0, 4.25, 0.0), Vec3::new(8.5, 0.5, 8.5), grey),
        (Vec3::new(-4.25, 2.0, 0.0), Vec3::new(0.5, 4.0, 8.5), grey),
        (Vec3::new(4.25, 2.0, 0.0), Vec3::new(0.5, 4.0, 8.5), grey),
        (Vec3::new(0.0, 2.0, -4.25), Vec3::new(8.5, 4.0, 0.5), grey),
        (Vec3::new(0.0, 2.0, 4.25), Vec3::new(8.5, 4.0, 0.5), grey),
        (Vec3::new(3.0, 2.0, -3.9), Vec3::new(1.0, 1.0, 0.25), panel),
        (Vec3::new(-1.0, 3.9, 1.0), Vec3::new(1.0, 0.25, 1.0), panel),
    ] {
        world.spawn_bundle((
            Transform::from_translation(position).with_scale(scale),
            MeshRenderer {
                mesh: cube,
                material,
            },
        ));
    }
    world
}

/// The direction a point of a cube face looks along, in the face's own coordinates (-1 to 1
/// across it, and beyond where a step has left the face), as reflection_probe.wgsl lays the
/// faces out.
fn face_direction(face: u32, a: [f32; 2]) -> Vec3 {
    match face {
        0 => Vec3::new(1.0, -a[1], -a[0]),
        1 => Vec3::new(-1.0, -a[1], a[0]),
        2 => Vec3::new(a[0], 1.0, a[1]),
        3 => Vec3::new(a[0], -1.0, -a[1]),
        4 => Vec3::new(a[0], -a[1], 1.0),
        _ => Vec3::new(-a[0], -a[1], -1.0),
    }
}

/// The face and texel a direction lands in: `face_direction` the other way.
fn texel_towards(d: Vec3, size: u32) -> (u32, u32, u32) {
    let (x, y, z) = (d.x.abs(), d.y.abs(), d.z.abs());
    let (face, a) = if x >= y && x >= z {
        if d.x > 0.0 {
            (0, [-d.z / x, -d.y / x])
        } else {
            (1, [d.z / x, -d.y / x])
        }
    } else if y >= z {
        if d.y > 0.0 {
            (2, [d.x / y, d.z / y])
        } else {
            (3, [d.x / y, -d.z / y])
        }
    } else if d.z > 0.0 {
        (4, [d.x / z, -d.y / z])
    } else {
        (5, [-d.x / z, -d.y / z])
    };
    let texel = |a: f32| (((a + 1.0) * 0.5 * size as f32) as u32).min(size - 1);
    (face, texel(a[0]), texel(a[1]))
}

#[test]
fn a_probes_rough_mips_carry_a_glow_across_the_faces_edges() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_post_settings(settings(false));
    let mut world = panel_room(&mut renderer);
    let probe = ackee_render::ReflectionProbe {
        half_extents: Vec3::new(4.0, 2.0, 4.0),
        blend: 0.5,
    };
    render_with_probes(
        &mut renderer,
        &mut world,
        &[(Vec3::new(0.0, 2.0, 0.0), probe)],
    );
    save(
        &renderer.read_pixels().unwrap(),
        "reflection_probe_panels.png",
    );
    if renderer.caps().tier != Tier::Full {
        return;
    }
    let luminance = |texel: &[f32; 4]| 0.2126 * texel[0] + 0.7152 * texel[1] + 0.0722 * texel[2];
    for mip in 0..ackee_render::REFLECTION_PROBE_MIPS {
        let size = ackee_render::REFLECTION_PROBE_SIZE >> mip;
        let faces: Vec<Vec<f32>> = (0..6)
            .map(|face| {
                let texels = renderer
                    .read_reflection_probe_mip(0, face, mip)
                    .expect("a probe");
                assert_eq!(texels.len(), (size * size) as usize);
                texels.iter().map(luminance).collect()
            })
            .collect();
        save(
            &strip(&faces, size),
            &format!("reflection_probe_mip{mip}.png"),
        );
        // The mips a rough wall reads: roughness 0.5 and up. The ones before them are as sharp
        // as what they show.
        if mip < 2 {
            continue;
        }
        let at = |face: u32, x: u32, y: u32| faces[face as usize][(y * size + x) as usize];
        let brightest = faces.iter().flatten().fold(0.0f32, |a, b| a.max(*b));
        assert!(brightest > 0.05, "mip {mip} sees the panels: {brightest}");
        // The biggest step between neighbouring texels within a face, and the biggest between
        // texels that are neighbours across an edge.
        let mut within = 0.0f32;
        let mut across = 0.0f32;
        let texels = 0..size as i32;
        for face in 0..6 {
            for y in 0..size {
                for x in 0..size {
                    let here = at(face, x, y);
                    for (dx, dy) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        if texels.contains(&nx) && texels.contains(&ny) {
                            within = within.max((here - at(face, nx as u32, ny as u32)).abs());
                            continue;
                        }
                        // One texel out past the edge, as a direction, lands in the texel
                        // that touches this one on the face next door.
                        let a = [
                            (nx as f32 + 0.5) / size as f32 * 2.0 - 1.0,
                            (ny as f32 + 0.5) / size as f32 * 2.0 - 1.0,
                        ];
                        let (other, ox, oy) = texel_towards(face_direction(face, a), size);
                        assert_ne!(other, face, "a step off a face leaves it");
                        across = across.max((here - at(other, ox, oy)).abs());
                    }
                }
            }
        }
        // A lobe this wide cannot change by much of its peak from one texel to the next. A
        // box filter of each face alone fails both of these: a panel is a texel or two at full
        // strength beside ones at none, and the face next door never heard of it.
        assert!(
            within < 0.5 * brightest,
            "mip {mip} is smooth within a face: a step of {within} under a peak of {brightest}"
        );
        assert!(
            across <= within * 1.5 + 0.02 * brightest,
            "mip {mip}'s faces agree along their edges: {across} across against {within} within"
        );
    }
}

/// A mip's six faces side by side, the brightest texel white, for looking at.
fn strip(faces: &[Vec<f32>], size: u32) -> ImageData {
    let brightest = faces.iter().flatten().fold(1e-6f32, |a, b| a.max(*b));
    let scale = 16;
    let (width, height) = (size * scale * 6, size * scale);
    let mut rgba8 = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let face = (x / (size * scale)) as usize;
            let texel = (y / scale) * size + (x / scale) % size;
            let value = (faces[face][texel as usize] / brightest).sqrt();
            let byte = (value * 255.0) as u8;
            rgba8.extend_from_slice(&[byte, byte, byte, 255]);
        }
    }
    ImageData {
        width,
        height,
        rgba8,
    }
}

/// A shaft of four glowing walls, each its own colour, over a mirror floor seen from straight
/// above: a floor's reflection heads up and out toward whichever wall is on its side of the
/// picture, so the four sides of the frame take every sign a reflected ray's x and z can have.
fn coloured_shaft(renderer: &mut Renderer) -> World {
    renderer.set_voxel_settings(VoxelSettings {
        enabled: true,
        ..Default::default()
    });
    renderer.set_probe_settings(ProbeSettings {
        enabled: true,
        spacing: 1.0,
    });
    let mut world = World::new();
    // Looking down, with -Z up the screen: +X is to the right and +Z at the bottom.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            far: 100.0,
            ..Default::default()
        },
    ));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let mirror = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.9, 0.9, 1.0],
        metallic: 1.0,
        roughness: 0.1,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.25, 0.0).with_scale(Vec3::new(4.0, 0.5, 4.0)),
        MeshRenderer {
            mesh: cube,
            material: mirror,
        },
    ));
    for (position, scale, colour) in [
        (
            Vec3::new(1.75, 3.0, 0.0),
            Vec3::new(0.5, 6.0, 4.0),
            [4.0, 0.0, 0.0],
        ),
        (
            Vec3::new(-1.75, 3.0, 0.0),
            Vec3::new(0.5, 6.0, 4.0),
            [0.0, 4.0, 0.0],
        ),
        (
            Vec3::new(0.0, 3.0, 1.75),
            Vec3::new(4.0, 6.0, 0.5),
            [0.0, 0.0, 4.0],
        ),
        (
            Vec3::new(0.0, 3.0, -1.75),
            Vec3::new(4.0, 6.0, 0.5),
            [4.0, 4.0, 0.0],
        ),
    ] {
        let material = renderer.create_material(MaterialDesc {
            base_color: [0.0, 0.0, 0.0, 1.0],
            emissive: colour,
            ..Default::default()
        });
        world.spawn_bundle((
            Transform::from_translation(position).with_scale(scale),
            MeshRenderer {
                mesh: cube,
                material,
            },
        ));
    }
    world
}

#[test]
fn a_probes_reflection_heads_the_way_the_ray_does_on_every_side() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_post_settings(settings(false));
    let mut world = coloured_shaft(&mut renderer);
    // A little bigger than the shaft, so the floor is inside the box and not on its edge,
    // where a probe has faded out.
    let probe = ackee_render::ReflectionProbe {
        half_extents: Vec3::new(1.75, 3.25, 1.75),
        blend: 0.2,
    };
    render_with_probes(
        &mut renderer,
        &mut world,
        &[(Vec3::new(0.0, 3.0, 0.0), probe)],
    );
    let image = renderer.read_pixels().unwrap();
    save(&image, "reflection_probe_parallax.png");
    if renderer.caps().tier != Tier::Full {
        return;
    }
    // The parallax correction once divided a signed distance by an unsigned speed, and a ray
    // heading down an axis was sent backwards through the floor: right of the middle the floor
    // showed the right wall, and left of it anything but the left one.
    let [right, left, bottom, top] = [
        image.pixel(WIDTH - 20, HEIGHT / 2),
        image.pixel(20, HEIGHT / 2),
        image.pixel(WIDTH / 2, HEIGHT - 12),
        image.pixel(WIDTH / 2, 12),
    ]
    .map(|pixel| {
        [
            i32::from(pixel[0]),
            i32::from(pixel[1]),
            i32::from(pixel[2]),
        ]
    });
    assert!(
        right[0] > right[1] + 40 && right[0] > right[2] + 40,
        "toward +X the floor mirrors the red wall: {right:?}"
    );
    assert!(
        left[1] > left[0] + 40 && left[1] > left[2] + 40,
        "toward -X the floor mirrors the green wall: {left:?}"
    );
    assert!(
        bottom[2] > bottom[0] + 40 && bottom[2] > bottom[1] + 40,
        "toward +Z the floor mirrors the blue wall: {bottom:?}"
    );
    assert!(
        top[0] > top[2] + 40 && top[1] > top[2] + 40,
        "toward -Z the floor mirrors the yellow wall: {top:?}"
    );
}
