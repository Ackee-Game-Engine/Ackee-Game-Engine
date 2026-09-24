//! The scene caps a large level meets (Phase 25): decals, fog volumes, reflection probes and
//! photometric profiles past the counts they were once held to.
//!
//! Two kinds of check. The first is that the extra ones take effect at all: sixty-four decals
//! each paint their own square, forty-eight fog volumes each dim their own patch of wall, a
//! spot light shaped by the profile in the last of sixty-four layers is shaped by it. (The
//! reflection probes' raise is `reflections.rs`, whose test fills every slot there is.) The second is that moving decals
//! and fog volumes into the cluster grid changed nothing: every frame here is rendered twice,
//! once with the clustered lists and once walking every decal and every volume the way the
//! renderer did before, and the two must agree byte for byte. That is what keeps a parity
//! sample's screenshot where it was.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set. Everything here is the Full tier's: the Downlevel tier has no decals, no fog volumes,
//! no reflection probes and no photometric profiles.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_render::decals::DecalDesc;
use ackee_render::fog::FogSettings;
use ackee_render::{
    Camera, Decal, DirectionalLight, Exposure, FogVolume, MaterialDesc, MeshRenderer, PostSettings,
    RenderError, Renderer, SpotLight, Tier,
};
use ackee_scene::Transform;
use ackee_scene::volume::VolumeShapeDesc;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 128;
/// The camera's vertical field of view, which the pixel a point lands on is worked out from.
const FOV_Y: f32 = std::f32::consts::FRAC_PI_3;

fn headless_renderer(size: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(size, size)) {
        Ok(mut renderer) => {
            if renderer.caps().tier != Tier::Full {
                eprintln!("skipping: decals, fog volumes and profiles are the Full tier's");
                return None;
            }
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                exposure: Exposure::Manual(1.0),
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

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// Where a point in front of a camera at the origin looking down -Z lands in a square frame.
fn pixel_of(point: Vec3, size: u32) -> (u32, u32) {
    let half = (FOV_Y * 0.5).tan() * -point.z;
    let (x, y) = (point.x / half, point.y / half);
    (
        ((x * 0.5 + 0.5) * size as f32) as u32,
        ((0.5 - y * 0.5) * size as f32) as u32,
    )
}

/// A small deterministic generator, so a scene of scattered decals is the same scene each run.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
}

/// A camera at the origin looking down -Z at a grey wall `distance` away, lit by a sun over
/// its shoulder, and (with `ball`) a ball in front of the wall so some decals land on a curve.
fn wall_world(renderer: &mut Renderer, distance: f32, far: f32, ball: bool) -> World {
    let wall = renderer.upload_mesh(&MeshData::plane(distance * 4.0, 1.0));
    let sphere = renderer.upload_mesh(&MeshData::sphere(1.0, 32, 16));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.7, 0.7, 0.7, 1.0],
        roughness: 0.8,
        metallic: 0.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Z, Vec3::Y),
        Camera {
            fov_y_radians: FOV_Y,
            near: 0.1,
            far,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.2, -0.3, -1.0), Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 1.0,
            ambient: [0.2; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform {
            translation: Vec3::new(0.0, 0.0, -distance),
            rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            ..Default::default()
        },
        MeshRenderer {
            mesh: wall,
            material: grey,
        },
    ));
    if ball {
        world.spawn_bundle((
            Transform::from_xyz(distance * 0.15, -distance * 0.1, -distance * 0.8)
                .with_scale(Vec3::splat(distance * 0.12)),
            MeshRenderer {
                mesh: sphere,
                material: grey,
            },
        ));
    }
    world
}

/// A 32 x 32 image with a soft round mark in it and a normal map that bulges, so a decal that
/// uses it samples both arrays and blends by the image's own alpha.
fn decal_images() -> (ImageData, ImageData) {
    let size = 32u32;
    let mut albedo = Vec::new();
    let mut normal = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let u = (x as f32 + 0.5) / size as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / size as f32 * 2.0 - 1.0;
            let r = (u * u + v * v).sqrt();
            let alpha = ((1.0 - r) * 3.0).clamp(0.0, 1.0);
            albedo.extend_from_slice(&[
                (200.0 * (1.0 - r * 0.5)) as u8,
                (60.0 + 120.0 * u.abs()) as u8,
                30,
                (alpha * 255.0) as u8,
            ]);
            let n = Vec3::new(u * 0.6, v * 0.6, 1.0).normalize();
            normal.extend_from_slice(&[
                ((n.x * 0.5 + 0.5) * 255.0) as u8,
                ((n.y * 0.5 + 0.5) * 255.0) as u8,
                ((n.z * 0.5 + 0.5) * 255.0) as u8,
                255,
            ]);
        }
    }
    let image = |rgba8| ImageData {
        width: size,
        height: size,
        rgba8,
    };
    (image(albedo), image(normal))
}

/// `count` decals scattered over the wall and the ball: overlapping, turned, some half
/// transparent so the order they blend in shows, some with an image and a normal map, some
/// fading at a slant, some reaching past the frame's edges.
fn scatter_decals(world: &mut World, count: usize, distance: f32, image: Option<u32>) {
    let mut random = Lcg(0x5eed_deca1_u64 ^ count as u64);
    let reach = (FOV_Y * 0.5).tan() * distance * 1.1;
    for i in 0..count {
        let x = random.range(-reach, reach);
        let y = random.range(-reach, reach);
        // Smaller and thinner the more there are, as the marks on a real wall are: a dense
        // scene of large boxes would pass the sixty-four a cluster lists, and past that the
        // lists are allowed to differ from walking every decal.
        let spread = (16.0 / count as f32).sqrt();
        let size = random.range(0.04, 0.3) * distance * spread;
        let turn = random.range(0.0, std::f32::consts::TAU);
        let tilt = random.range(-0.4, 0.4);
        let colour = [
            random.next(),
            random.next(),
            random.next(),
            random.range(0.4, 1.0),
        ];
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(x, y, -distance * random.range(0.75, 1.0)),
                rotation: Quat::from_rotation_z(turn) * Quat::from_rotation_x(tilt),
                scale: Vec3::new(size, size * random.range(0.5, 1.5), distance * 0.3 * spread),
            },
            Decal {
                desc: DecalDesc {
                    base_color: colour,
                    roughness: random.next(),
                    metallic: random.range(0.0, 0.5),
                    normal_strength: random.next(),
                    color_blend: random.range(0.3, 1.0),
                    surface_blend: random.next(),
                    angle_fade: random.range(40.0, 89.0),
                    edge_fade: random.range(0.0, 0.3),
                    image: image.filter(|_| i % 3 == 0),
                },
            },
        ));
    }
}

/// Renders the scene `build` makes with `count` things in it, with the clustered decal and fog
/// lists and again walking every one, and gives back both -- after checking that the things
/// are in the frame at all, against the same scene with none. `frames` is how many frames
/// each takes, for the fog's history.
fn clustered_and_walked(
    size: u32,
    frames: usize,
    count: usize,
    build: impl Fn(&mut Renderer, usize) -> World,
) -> Option<(ImageData, ImageData)> {
    let mut images = Vec::new();
    for (clustered, count) in [(true, count), (false, count), (true, 0)] {
        let mut renderer = headless_renderer(size)?;
        renderer.set_scene_lists_clustered(clustered);
        let world = build(&mut renderer, count);
        for _ in 1..frames {
            renderer.render_world(&world).unwrap();
        }
        images.push(render(&mut renderer, &world));
    }
    let without = images.pop()?;
    let walked = images.pop()?;
    let clustered = images.pop()?;
    let changed = clustered
        .rgba8
        .chunks(4)
        .zip(without.rgba8.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        changed * 10 > (size * size) as usize,
        "{count} of them change only {changed} pixels: the scene does not show them",
    );
    Some((clustered, walked))
}

fn assert_identical(clustered: &ImageData, walked: &ImageData, what: &str) {
    let differing = clustered
        .rgba8
        .chunks(4)
        .zip(walked.rgba8.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    if differing > 0
        && let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT")
    {
        let dir = std::path::PathBuf::from(dir);
        let name = what.replace(' ', "_");
        clustered
            .save_png(dir.join(format!("{name}_clustered.png")))
            .unwrap();
        walked
            .save_png(dir.join(format!("{name}_walked.png")))
            .unwrap();
    }
    assert_eq!(
        differing, 0,
        "{what}: the clustered lists and walking every one differ in {differing} pixels",
    );
}

#[test]
fn the_clustered_decal_lists_paint_exactly_what_walking_every_decal_did() {
    let _guard = gpu_lock();
    // Sixteen, the old cap, and the case every existing scene is in; then a scene well past it,
    // where a missed decal at a cluster's edge would show as a seam.
    for count in [16, 300] {
        let Some((clustered, walked)) = clustered_and_walked(SIZE, 1, count, |renderer, count| {
            let (albedo, normal) = decal_images();
            let image = renderer.decal_image(&albedo, Some(&normal));
            let mut world = wall_world(renderer, 10.0, 60.0, true);
            scatter_decals(&mut world, count, 10.0, image);
            world
        }) else {
            return;
        };
        assert_identical(&clustered, &walked, &format!("{count} decals"));
    }
}

#[test]
fn a_decal_past_the_old_sixteen_paints_its_own_square() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(SIZE) else {
        return;
    };
    let distance = 8.0;
    let mut world = wall_world(&mut renderer, distance, 50.0, false);
    let plain = render(&mut renderer, &world);
    // An eight by eight grid of small decals across the wall, each pure red, green or blue.
    let grid = 8;
    let half = (FOV_Y * 0.5).tan() * distance;
    let spacing = half * 2.0 / grid as f32;
    let mut cells = Vec::new();
    for row in 0..grid {
        for column in 0..grid {
            let index = row * grid + column;
            let centre = Vec3::new(
                -half + spacing * (column as f32 + 0.5),
                half - spacing * (row as f32 + 0.5),
                -distance,
            );
            let mut colour = [0.0, 0.0, 0.0, 1.0];
            colour[index % 3] = 1.0;
            world.spawn_bundle((
                Transform::from_translation(centre).with_scale(Vec3::new(
                    spacing * 0.35,
                    spacing * 0.35,
                    1.0,
                )),
                Decal {
                    desc: DecalDesc {
                        base_color: colour,
                        edge_fade: 0.05,
                        ..Default::default()
                    },
                },
            ));
            cells.push((centre, index % 3));
        }
    }
    let painted = render(&mut renderer, &world);
    let mut missed = Vec::new();
    for (index, &(centre, channel)) in cells.iter().enumerate() {
        let (x, y) = pixel_of(centre, SIZE);
        let pixel = painted.pixel(x, y);
        let before = plain.pixel(x, y);
        let others = (0..3).filter(|&c| c != channel).map(|c| pixel[c]).max();
        if pixel == before || Some(pixel[channel]) <= others {
            missed.push((index, pixel, before));
        }
    }
    assert!(
        missed.is_empty(),
        "every one of the {} decals paints its square in its own colour; these did not: \
         {missed:?}",
        cells.len(),
    );
}

/// `count` fog volumes of different shapes, colours, densities and turns, overlapping each
/// other and the camera, some reaching past the far plane.
fn scatter_fog(world: &mut World, count: usize, distance: f32) {
    let mut random = Lcg(0xf06_u64 ^ count as u64);
    let reach = (FOV_Y * 0.5).tan() * distance;
    for i in 0..count {
        let depth = random.range(0.0, distance * 2.0);
        let x = random.range(-reach, reach) * depth / distance;
        let y = random.range(-reach, reach) * depth / distance;
        let size = random.range(0.05, 0.5) * distance;
        let shape = if i % 2 == 0 {
            VolumeShapeDesc::Sphere { radius: size * 0.5 }
        } else {
            VolumeShapeDesc::Box {
                size: [
                    size,
                    size * random.range(0.5, 2.0),
                    size * random.range(0.5, 2.0),
                ],
            }
        };
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(x, y, -depth),
                rotation: Quat::from_rotation_y(random.range(0.0, 3.0))
                    * Quat::from_rotation_x(random.range(-0.5, 0.5)),
                ..Default::default()
            },
            FogVolume {
                shape,
                blend: random.range(0.1, 2.0),
                fog: FogSettings {
                    density: random.range(0.01, 0.2),
                    height: random.range(-2.0, 2.0),
                    falloff: random.range(0.0, 0.2),
                    albedo: [random.next(), random.next(), random.next()],
                    anisotropy: random.range(-0.5, 0.8),
                },
            },
        ));
    }
}

#[test]
fn the_clustered_fog_volume_lists_fill_the_froxels_exactly_as_walking_every_volume_did() {
    let _guard = gpu_lock();
    // The far plane is short of the fog's reach, so the froxels past it -- which the grid does
    // not cover -- are in the frame too.
    for count in [16, 120] {
        let Some((clustered, walked)) = clustered_and_walked(96, 12, count, |renderer, count| {
            renderer.set_fog(FogSettings {
                density: 0.004,
                falloff: 0.05,
                albedo: [0.9, 0.9, 1.0],
                ..Default::default()
            });
            let mut world = wall_world(renderer, 40.0, 120.0, true);
            scatter_fog(&mut world, count, 40.0);
            world
        }) else {
            return;
        };
        assert_identical(&clustered, &walked, &format!("{count} fog volumes"));
    }
}

#[test]
fn a_fog_volume_past_the_old_sixteen_thickens_its_own_patch_of_air() {
    let _guard = gpu_lock();
    let size = 96;
    let Some(mut renderer) = headless_renderer(size) else {
        return;
    };
    let distance = 40.0;
    renderer.set_fog(FogSettings {
        density: 0.0005,
        falloff: 0.0,
        albedo: [0.0; 3],
        ..Default::default()
    });
    let world_without = wall_world(&mut renderer, distance, 200.0, false);
    for _ in 0..12 {
        render(&mut renderer, &world_without);
    }
    let clear = render(&mut renderer, &world_without);

    // Forty-eight columns of black smoke halfway to the wall, eight across and six down, each
    // well inside its own patch of the frame.
    let mut world_with = wall_world(&mut renderer, distance, 200.0, false);
    let depth = distance * 0.5;
    let half = (FOV_Y * 0.5).tan() * depth;
    let (across, down) = (8, 6);
    let mut centres = Vec::new();
    for row in 0..down {
        for column in 0..across {
            let centre = Vec3::new(
                -half + 2.0 * half * (column as f32 + 0.5) / across as f32,
                half - 2.0 * half * (row as f32 + 0.5) / down as f32 * 0.9,
                -depth,
            );
            world_with.spawn_bundle((
                Transform::from_translation(centre),
                FogVolume {
                    shape: VolumeShapeDesc::Box {
                        size: [half * 0.12, half * 0.12, depth * 0.5],
                    },
                    blend: 0.1,
                    fog: FogSettings {
                        density: 0.6,
                        falloff: 0.0,
                        albedo: [0.0; 3],
                        ..Default::default()
                    },
                },
            ));
            centres.push(centre);
        }
    }
    for _ in 0..12 {
        render(&mut renderer, &world_with);
    }
    let smoky = render(&mut renderer, &world_with);
    let mut missed = Vec::new();
    for (index, &centre) in centres.iter().enumerate() {
        let (x, y) = pixel_of(centre, size);
        let (before, after) = (clear.pixel(x, y)[0], smoky.pixel(x, y)[0]);
        // Clearly darker: the froxels are coarser than the frame, so a patch this small is
        // blurred into its neighbours and never goes black, but a volume the froxels walked
        // past would leave the wall as it was, to the byte.
        if u32::from(after) * 10 >= u32::from(before) * 9 {
            missed.push((index, before, after));
        }
    }
    assert!(
        missed.is_empty(),
        "every one of the {} volumes darkens the wall behind it; these did not: {missed:?}",
        centres.len(),
    );
}

/// A rotationally symmetric profile that is `level` everywhere, bar a dark cap on the axis when
/// `ring` is set.
fn profile(level: f32, ring: bool) -> ackee_asset::ies::IesProfile {
    let angles: Vec<f32> = (0..=18).map(|i| i as f32 * 10.0).collect();
    let values: Vec<String> = angles
        .iter()
        .map(|&a| {
            let value = match ring {
                true => (1.0 - (a - 30.0f32).abs() / 30.0).max(0.01),
                false => level,
            };
            format!("{:.3}", value * 1000.0)
        })
        .collect();
    let text = format!(
        "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 19 1 1 2 0 0 0\n1 1 100\n{}\n0\n{}\n",
        angles
            .iter()
            .map(|a| format!("{a:.1}"))
            .collect::<Vec<_>>()
            .join(" "),
        values.join(" ")
    );
    ackee_asset::ies::parse_ies(&text).expect("the test file parses")
}

#[test]
fn a_photometric_profile_past_the_old_eight_shapes_its_light() {
    let _guard = gpu_lock();
    let size = 64;
    let Some(mut renderer) = headless_renderer(size) else {
        return;
    };
    // Fill every layer but one with flat profiles, each a little different so none is shared.
    let limit = ackee_render::MAX_PHOTOMETRIC_PROFILES;
    assert!(limit > 8, "the cap was raised past eight: {limit}");
    for i in 0..limit - 1 {
        let layer = renderer.photometric_profile(&profile(0.5 + i as f32 / 1000.0, false));
        assert_eq!(layer, Some(i as u32), "profile {i} takes the next layer");
    }
    let ring = renderer
        .photometric_profile(&profile(1.0, true))
        .expect("the last layer is free");
    assert_eq!(ring as usize, limit - 1);
    // The same profile again is the layer it already has; one more is past the cap.
    assert_eq!(
        renderer.photometric_profile(&profile(1.0, true)),
        Some(ring)
    );
    assert_eq!(renderer.photometric_profile(&profile(2.0, false)), None);

    // A spot light straight down onto a white floor: the ring profile, in the last layer,
    // leaves the middle dark.
    let floor = renderer.upload_mesh(&MeshData::plane(20.0, 1.0));
    let white = renderer.create_material(MaterialDesc {
        base_color: [1.0; 4],
        roughness: 1.0,
        metallic: 0.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 4.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z),
        DirectionalLight {
            intensity: 0.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: white,
        },
    ));
    let lamp = world.spawn_bundle((
        Transform::from_xyz(0.0, 3.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::Z),
        SpotLight {
            color: [1.0; 3],
            intensity: 4000.0,
            range: 50.0,
            inner_angle: 50f32.to_radians(),
            outer_angle: 60f32.to_radians(),
            shadows: false,
            ..Default::default()
        },
    ));
    let middle = |image: &ImageData| image.pixel(size / 2, size / 2)[0];
    let plain = middle(&render(&mut renderer, &world));
    if let Some(light) = world.get_mut::<SpotLight>(lamp) {
        light.profile = Some(ring);
    }
    let shaped = middle(&render(&mut renderer, &world));
    assert!(plain > 20, "the plain cone lights the floor: {plain}");
    assert!(
        u32::from(shaped) * 2 < u32::from(plain),
        "and the ring profile in layer {ring} leaves the middle dark: {plain} -> {shaped}"
    );
}
