//! First-person view models (`MaterialDesc::view_model`): a gun behind a wall still draws in
//! front of it, casts no shadow on the world, and keeps working under the screen-space stack
//! (the pre-pass, ambient occlusion, contact shadows, reflections, toon shading, the ink
//! outline and the temporal filter).
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set. `ACKEE_TEST_OUTPUT=<dir>` saves the frames it checks.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_render::shadows::ShadowSettings;
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, DirectionalLight, MaterialDesc, MeshRenderer,
    OutlineSettings, PostSettings, Reflections, RenderError, Renderer, Tier, ToonSettings,
};
use ackee_scene::Transform;

/// These tests take turns on the GPU, as the screen-space ones do.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;

fn headless_renderer(tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(mut renderer) => {
            if let Err(message) = renderer.set_tier(tier) {
                eprintln!("skipping {tier:?}: {message}");
                return None;
            }
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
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

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// Whether a pixel is the gun's red: red well above green and blue.
fn is_red(p: [u8; 4]) -> bool {
    i32::from(p[0]) > 2 * i32::from(p[1]).max(i32::from(p[2])) + 20
}

fn red_pixels(image: &ImageData) -> usize {
    (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
        .filter(|&(x, y)| is_red(image.pixel(x, y)))
        .count()
}

/// Where the gun sits, in the camera's own space: to the right, below the eye and between
/// 0.45 and 0.85 m in front of it -- behind a wall 0.3 m away.
const GUN_OFFSET: Vec3 = Vec3::new(0.12, -0.12, -0.65);

/// The gun's transform for a camera at `camera`: the camera's placement times the offset, the
/// way a view model parented to the camera ends up.
fn gun_transform(camera: &Transform) -> Transform {
    Transform {
        translation: camera.translation + camera.rotation * GUN_OFFSET,
        rotation: camera.rotation,
        scale: Vec3::new(0.12, 0.1, 0.4),
    }
}

struct Room {
    world: World,
    camera: Entity,
    gun: Entity,
}

/// An eye 1.6 m above a floor, a sun at an angle with shadows, a wall 0.3 m in front of the
/// eye, and a red "gun" parented (by hand) to the camera, 0.45 to 0.85 m in front of it -- on
/// the far side of the wall. `view_model` is the gun material's flag.
fn room(renderer: &mut Renderer, view_model: bool) -> Room {
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let floor = renderer.upload_mesh(&MeshData::plane(200.0, 1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.55, 0.55, 0.55, 1.0],
        roughness: 0.8,
        ..Default::default()
    });
    let wall = renderer.create_material(MaterialDesc {
        base_color: [0.35, 0.45, 0.55, 1.0],
        roughness: 0.7,
        ..Default::default()
    });
    let red = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.05, 0.03, 1.0],
        roughness: 0.5,
        view_model,
        ..Default::default()
    });
    let mut world = World::new();
    let eye = Transform::from_xyz(0.0, 1.6, 0.0).looking_to(Vec3::NEG_Z, Vec3::Y);
    let camera = world.spawn_bundle((
        eye,
        Camera {
            near: 0.1,
            far: 200.0,
            clear_color: [0.05, 0.08, 0.12, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.4, -1.0, -0.6), Vec3::Y),
        DirectionalLight {
            intensity: 3.0,
            ambient: [0.25, 0.25, 0.3],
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
    // The wall's near face is 0.3 m in front of the eye; it covers the whole view.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.5, -0.4).with_scale(Vec3::new(6.0, 3.0, 0.2)),
        MeshRenderer {
            mesh: cube,
            material: wall,
        },
    ));
    let gun = world.spawn_bundle((
        gun_transform(&eye),
        MeshRenderer {
            mesh: cube,
            material: red,
        },
    ));
    Room { world, camera, gun }
}

#[test]
fn a_view_model_draws_in_front_of_the_wall_it_is_behind() {
    let _gpu = one_at_a_time();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let behind = room(&mut renderer, false).world;
        let hidden = render(&mut renderer, &behind);
        let in_front = room(&mut renderer, true).world;
        let shown = render(&mut renderer, &in_front);
        save(&hidden, &format!("view_model_off_{tier:?}.png"));
        save(&shown, &format!("view_model_on_{tier:?}.png"));
        assert_eq!(
            red_pixels(&hidden),
            0,
            "{tier:?}: the wall hides an ordinary mesh"
        );
        let red = red_pixels(&shown);
        assert!(
            red > 400,
            "{tier:?}: the view model shows through: {red} pixels"
        );
        // The gun is to the right of and below the centre.
        assert!(
            is_red(shown.pixel(WIDTH / 2 + 20, HEIGHT / 2 + 20)),
            "{tier:?}"
        );
        // Everywhere else the frame is the one without it.
        let (x, y) = (10, 10);
        assert_eq!(hidden.pixel(x, y), shown.pixel(x, y), "{tier:?}");
    }
}

/// A camera 10 m up looking straight down at the floor, a sun leaning towards +X, and a 1 m
/// cube 5 m up and 5 m to the left: outside the view, with its shadow in the middle of it.
fn shadow_scene(renderer: &mut Renderer, cube: Option<bool>) -> ImageData {
    let mesh = renderer.upload_mesh(&MeshData::cube(1.0));
    let floor = renderer.upload_mesh(&MeshData::plane(200.0, 1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.6, 0.6, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 10.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            fov_y_radians: 30f32.to_radians(),
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(1.0, -1.0, 0.0), Vec3::Y),
        DirectionalLight {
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
    if let Some(view_model) = cube {
        let material = renderer.create_material(MaterialDesc {
            base_color: [0.6, 0.6, 0.6, 1.0],
            roughness: 1.0,
            view_model,
            ..Default::default()
        });
        world.spawn_bundle((
            Transform::from_xyz(-5.0, 5.0, 0.0),
            MeshRenderer { mesh, material },
        ));
    }
    render(renderer, &world)
}

/// Pixels darker in `shadowed` than in `lit` by 20 levels a channel on average.
fn darker(shadowed: &ImageData, lit: &ImageData) -> usize {
    shadowed
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .zip(lit.rgba8.as_chunks::<4>().0)
        .filter(|(s, l)| {
            let b = |p: &[u8; 4]| p[..3].iter().map(|&c| u32::from(c)).sum::<u32>();
            b(s) + 60 <= b(l)
        })
        .count()
}

#[test]
fn a_view_model_casts_no_shadow_on_the_world() {
    let _gpu = one_at_a_time();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let empty = shadow_scene(&mut renderer, None);
        let ordinary = shadow_scene(&mut renderer, Some(false));
        let view_model = shadow_scene(&mut renderer, Some(true));
        save(&ordinary, &format!("view_model_shadow_off_{tier:?}.png"));
        save(&view_model, &format!("view_model_shadow_on_{tier:?}.png"));
        let shadow = darker(&ordinary, &empty);
        assert!(
            shadow > 200,
            "{tier:?}: an ordinary cube's shadow: {shadow} pixels"
        );
        assert_eq!(
            darker(&view_model, &empty),
            0,
            "{tier:?}: a view model's shadow is not on the floor"
        );
        assert_eq!(view_model.rgba8, empty.rgba8, "{tier:?}");
    }
}

/// Every screen-space pass that reads the pre-pass's depth, on at once.
fn full_stack(renderer: &mut Renderer) {
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        anti_aliasing: AntiAliasing::Taa,
        ambient_occlusion: Some(AmbientOcclusion::default()),
        reflections: Some(Reflections::default()),
        ..Default::default()
    });
    renderer.set_shadow_settings(ShadowSettings {
        contact: true,
        ..Default::default()
    });
    renderer.set_toon(Some(ToonSettings::default()));
    renderer.set_outline(Some(OutlineSettings::default()));
}

#[test]
fn a_view_model_keeps_its_shape_under_the_screen_space_stack() {
    let _gpu = one_at_a_time();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        full_stack(&mut renderer);
        let room = room(&mut renderer, true);
        let mut frame = render(&mut renderer, &room.world);
        for _ in 0..8 {
            frame = render(&mut renderer, &room.world);
        }
        save(&frame, &format!("view_model_stack_{tier:?}.png"));
        let red = red_pixels(&frame);
        assert!(
            red > 300,
            "{tier:?}: the view model shows through: {red} pixels"
        );
        assert!(
            is_red(frame.pixel(WIDTH / 2 + 20, HEIGHT / 2 + 20)),
            "{tier:?}"
        );
        // The ink goes round the gun, where the true depths jump from the gun to the wall:
        // somewhere along the row through it there is a pixel much darker than both sides.
        let y = HEIGHT / 2 + 20;
        let row: Vec<i32> = (0..WIDTH)
            .map(|x| frame.pixel(x, y)[..3].iter().map(|&c| i32::from(c)).sum())
            .collect();
        let wall = row[10];
        let darkest = row.iter().copied().min().unwrap();
        assert!(
            darkest < wall / 2,
            "{tier:?}: an ink line along the row: darkest {darkest}, wall {wall}"
        );
    }
}

/// How far the temporally filtered frame strays from the unfiltered one over the gun, at worst,
/// with the camera turning `degrees` a frame and the gun turning with it -- in front of the wall
/// 0.3 m away, or with the wall moved 6 m off.
fn turning_error(
    renderer: &mut Renderer,
    reference: &mut Renderer,
    degrees: f32,
    wall: bool,
) -> f64 {
    let mut smoothed_room = room(renderer, true);
    let mut reference_room = room(reference, true);
    if !wall {
        for room in [&mut smoothed_room, &mut reference_room] {
            let walls: Vec<Entity> = room
                .world
                .query_ref::<(Entity, &Transform)>()
                .filter(|(_, t)| t.scale.x == 6.0)
                .map(|(e, _)| e)
                .collect();
            for entity in walls {
                room.world
                    .get_mut::<Transform>(entity)
                    .unwrap()
                    .translation
                    .z = -6.0;
            }
        }
    }
    let mut worst = 0.0f64;
    for frame in 0..24 {
        let yaw = (frame as f32 * degrees).to_radians();
        let eye = Transform {
            translation: Vec3::new(0.0, 1.6, 0.0),
            rotation: Quat::from_rotation_y(yaw),
            scale: Vec3::ONE,
        };
        for room in [&mut smoothed_room, &mut reference_room] {
            *room.world.get_mut::<Transform>(room.camera).unwrap() = eye;
            *room.world.get_mut::<Transform>(room.gun).unwrap() = gun_transform(&eye);
        }
        let smoothed = render(renderer, &smoothed_room.world);
        let aliased = render(reference, &reference_room.world);
        if frame == 16 {
            save(
                &smoothed,
                &format!("view_model_turning_{degrees}_{wall}_taa.png"),
            );
            save(
                &aliased,
                &format!("view_model_turning_{degrees}_{wall}_reference.png"),
            );
        }
        if frame >= 6 {
            // Every pixel the unfiltered gun covers, edges included.
            let mut sum = 0.0;
            let mut count = 0.0;
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    if !is_red(aliased.pixel(x, y)) {
                        continue;
                    }
                    let a = smoothed.pixel(x, y);
                    let b = aliased.pixel(x, y);
                    sum += (0..3).map(|c| f64::from(a[c].abs_diff(b[c]))).sum::<f64>() / 3.0;
                    count += 1.0;
                }
            }
            assert!(count > 300.0, "frame {frame}: {count} gun pixels");
            worst = worst.max(sum / count);
        }
    }
    worst
}

#[test]
fn a_view_model_turning_with_the_camera_does_not_smear() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let Some(mut reference) = headless_renderer(Tier::Full) else {
        return;
    };
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        anti_aliasing: AntiAliasing::Taa,
        ..Default::default()
    });
    // The gun stands still on the screen, so turning adds next to nothing to what the filter
    // does to it standing still (its edges antialiased, its shading settled): nothing of the
    // world it passes in front of is dragged over it. With the wall nearer than the gun's true
    // depth the filter takes the wall's motion at the gun's very edge, which is a pixel of
    // softening and no more (see the rendering chapter).
    for wall in [false, true] {
        let still = turning_error(&mut renderer, &mut reference, 0.0, wall);
        let turning = turning_error(&mut renderer, &mut reference, 1.5, wall);
        eprintln!("wall {wall}: still {still:.2}, turning {turning:.2}");
        assert!(
            turning < still + 5.0,
            "wall {wall}: turning {turning:.2} against standing still {still:.2}"
        );
    }
}
