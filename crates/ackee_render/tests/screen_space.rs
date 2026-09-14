//! Screen-space ambient occlusion, FXAA and TAA.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, DirectionalLight, MaterialDesc, MaterialTemplate,
    MeshRenderer, PostSettings, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

/// Serializes this file's tests. Local CI hung three times with the TAA tests running at once
/// (several renderers each, blocked rather than spinning, with no driver reset logged), and never
/// in 40 isolated runs, so these tests take turns on the GPU.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless_renderer(width: u32, height: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(width, height)) {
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

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

fn brightness(p: [u8; 4]) -> i32 {
    p[..3].iter().map(|&c| i32::from(c)).sum()
}

fn set(renderer: &mut Renderer, change: impl FnOnce(&mut PostSettings)) {
    let mut settings = PostSettings {
        bloom_intensity: 0.0,
        ..Default::default()
    };
    change(&mut settings);
    renderer.set_post_settings(settings);
}

/// A 1 m cube on a floor, seen from above and to the side, lit by `light`.
fn cube_on_floor(renderer: &mut Renderer, light: DirectionalLight) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(2.2, 2.0, 2.2).looking_at(Vec3::new(0.0, 0.3, 0.0), Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.5), Vec3::Y),
        light,
    ));
    let floor = renderer.upload_mesh(&MeshData::plane(20.0, 1.0));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.8, 0.8, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.5, 0.0),
        MeshRenderer {
            mesh: cube,
            material,
        },
    ));
    world
}

fn ambient_only() -> DirectionalLight {
    DirectionalLight {
        intensity: 0.0,
        ambient: [0.6, 0.6, 0.6],
        shadows: false,
        ..Default::default()
    }
}

/// The mean brightness where the floor meets the cube's near faces, and of open floor, for
/// [`cube_on_floor`] at 160 x 120.
fn contact_and_open(image: &ImageData) -> (i32, i32) {
    let mean = |xs: std::ops::Range<u32>, ys: std::ops::Range<u32>| {
        let pixels: Vec<i32> = ys
            .flat_map(|y| xs.clone().map(move |x| (x, y)))
            .map(|(x, y)| brightness(image.pixel(x, y)))
            .collect();
        pixels.iter().sum::<i32>() / pixels.len() as i32
    };
    // The crease runs along the bottom of the cube's two near faces.
    let contact = (mean(66..70, 72..76) + mean(92..96, 72..76)) / 2;
    let open = mean(20..40, 96..116);
    (contact, open)
}

#[test]
fn ambient_occlusion_darkens_creases_but_not_open_ground_or_direct_light() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let tiers: &[Tier] = if renderer.caps().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    };
    for &tier in tiers {
        renderer.set_tier(tier).unwrap();
        let world = cube_on_floor(&mut renderer, ambient_only());
        set(&mut renderer, |_| {});
        let plain = render(&mut renderer, &world);
        set(&mut renderer, |s| {
            s.ambient_occlusion = Some(AmbientOcclusion {
                radius: 0.6,
                intensity: 1.5,
            })
        });
        let occluded = render(&mut renderer, &world);
        save(&plain, &format!("ao_off_{tier:?}.png"));
        save(&occluded, &format!("ao_on_{tier:?}.png"));
        let (plain_contact, plain_open) = contact_and_open(&plain);
        let (contact, open) = contact_and_open(&occluded);
        assert!(
            contact + 30 < plain_contact,
            "{tier:?}: the crease darkens: {contact} vs {plain_contact}"
        );
        assert!(
            (open - plain_open).abs() <= 9,
            "{tier:?}: open floor stays lit: {open} vs {plain_open}"
        );

        // Direct light only: ambient occlusion has nothing to darken.
        let sunlit = cube_on_floor(
            &mut renderer,
            DirectionalLight {
                intensity: 2.0,
                ambient: [0.0; 3],
                ..Default::default()
            },
        );
        set(&mut renderer, |_| {});
        let without = render(&mut renderer, &sunlit);
        set(&mut renderer, |s| {
            s.ambient_occlusion = Some(AmbientOcclusion::default())
        });
        assert_eq!(
            render(&mut renderer, &sunlit).rgba8,
            without.rgba8,
            "{tier:?}"
        );
    }
}

/// A bright unlit cube turned against a black background: all edges and no shading.
fn edge_scene(renderer: &mut Renderer) -> (World, Entity) {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    let cube = renderer.upload_mesh(&MeshData::cube(1.5));
    let material = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [0.8, 0.8, 0.8, 1.0],
        ..Default::default()
    });
    let entity = world.spawn_bundle((
        Transform {
            rotation: Quat::from_rotation_z(0.35) * Quat::from_rotation_y(0.5),
            ..Default::default()
        },
        MeshRenderer {
            mesh: cube,
            material,
        },
    ));
    (world, entity)
}

/// Pixels between the background and the cube: anti-aliased edge pixels.
fn partial_pixels(image: &ImageData) -> usize {
    let full = brightness(image.pixel(image.width / 2, image.height / 2));
    image
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| {
            let b = brightness(**p);
            b > full / 10 && b < full * 9 / 10
        })
        .count()
}

fn mean_difference(a: &ImageData, b: &ImageData) -> f64 {
    a.rgba8
        .iter()
        .zip(&b.rgba8)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum::<u64>() as f64
        / a.rgba8.len() as f64
}

#[test]
fn fxaa_smooths_edges_and_leaves_flat_areas() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let (world, _) = edge_scene(&mut renderer);
    set(&mut renderer, |_| {});
    let aliased = render(&mut renderer, &world);
    set(&mut renderer, |s| s.anti_aliasing = AntiAliasing::Fxaa);
    let smoothed = render(&mut renderer, &world);
    save(&aliased, "aa_none.png");
    save(&smoothed, "aa_fxaa.png");
    let (before, after) = (partial_pixels(&aliased), partial_pixels(&smoothed));
    assert!(
        after > before * 3 / 2 + 20,
        "edge pixels: {before} -> {after}"
    );
    assert_eq!(
        aliased.pixel(80, 60),
        smoothed.pixel(80, 60),
        "the cube's middle"
    );
    assert_eq!(aliased.pixel(2, 2), smoothed.pixel(2, 2), "the background");
}

#[test]
fn taa_converges_to_smooth_edges_deterministically() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let (world, _) = edge_scene(&mut renderer);
    set(&mut renderer, |_| {});
    let aliased = render(&mut renderer, &world);
    set(&mut renderer, |s| s.anti_aliasing = AntiAliasing::Taa);
    let frames: Vec<ImageData> = (0..24).map(|_| render(&mut renderer, &world)).collect();
    save(&frames[23], "aa_taa.png");
    let (before, after) = (partial_pixels(&aliased), partial_pixels(&frames[23]));
    assert!(
        after > before * 3 / 2 + 20,
        "edge pixels: {before} -> {after}"
    );
    // Converged: a full jitter cycle later the image barely changes.
    assert!(
        mean_difference(&frames[15], &frames[23]) < 0.5,
        "{}",
        mean_difference(&frames[15], &frames[23])
    );
    assert!(
        mean_difference(&aliased, &frames[23]) < 3.0,
        "no blur or drift"
    );

    // A second renderer produces the same frames.
    let mut again = headless_renderer(160, 120).unwrap();
    let (world, _) = edge_scene(&mut again);
    set(&mut again, |s| s.anti_aliasing = AntiAliasing::Taa);
    let replay: Vec<ImageData> = (0..24).map(|_| render(&mut again, &world)).collect();
    assert_eq!(replay[23].rgba8, frames[23].rgba8);
}

#[test]
fn taa_follows_moving_objects_without_ghosts() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let (mut world, cube) = edge_scene(&mut renderer);
    let mut reference = headless_renderer(160, 120).unwrap();
    let (mut reference_world, reference_cube) = edge_scene(&mut reference);
    set(&mut renderer, |s| s.anti_aliasing = AntiAliasing::Taa);
    set(&mut reference, |_| {});

    // The cube slides right, 3 pixels a frame, then stops.
    let mut worst: f64 = 0.0;
    for frame in 0..40 {
        let x = -1.2 + 0.06 * frame.min(30) as f32;
        for (world, entity) in [(&mut world, cube), (&mut reference_world, reference_cube)] {
            world.get_mut::<Transform>(entity).unwrap().translation.x = x;
        }
        let smoothed = render(&mut renderer, &world);
        let aliased = render(&mut reference, &reference_world);
        if frame >= 4 {
            worst = worst.max(mean_difference(&smoothed, &aliased));
        }
        if frame == 20 {
            save(&smoothed, "taa_moving.png");
        }
        if frame == 39 {
            // Stopped for 9 frames: where the cube started is background again.
            assert_eq!(smoothed.pixel(30, 60)[..3], [0, 0, 0]);
            assert!(brightness(smoothed.pixel(115, 60)) > brightness(aliased.pixel(115, 60)) - 30);
        }
    }
    // Motion vectors keep the moving cube where it is: frames stay close to the unsmoothed ones.
    assert!(worst < 4.0, "worst mean difference {worst}");

    // The camera pans across the still cube.
    let camera = world
        .query_ref::<(Entity, &Camera)>()
        .map(|(e, _)| e)
        .next()
        .unwrap();
    let reference_camera = reference_world
        .query_ref::<(Entity, &Camera)>()
        .map(|(e, _)| e)
        .next()
        .unwrap();
    let mut worst: f64 = 0.0;
    for frame in 0..16 {
        let transform = Transform::from_xyz(0.05 * frame as f32 - 0.4, 0.0, 4.0)
            .looking_to(Vec3::NEG_Z, Vec3::Y);
        *world.get_mut::<Transform>(camera).unwrap() = transform;
        *reference_world
            .get_mut::<Transform>(reference_camera)
            .unwrap() = transform;
        let smoothed = render(&mut renderer, &world);
        let aliased = render(&mut reference, &reference_world);
        if frame >= 4 {
            worst = worst.max(mean_difference(&smoothed, &aliased));
        }
    }
    assert!(worst < 4.0, "panning: worst mean difference {worst}");
}

#[test]
fn taa_follows_skinned_animation() {
    let _gpu = one_at_a_time();
    use ackee_asset::load_gltf;
    use ackee_render::SkinnedMeshRenderer;

    let (Some(mut renderer), Some(mut reference)) =
        (headless_renderer(160, 120), headless_renderer(160, 120))
    else {
        return;
    };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/demo_assets/models/robot.gltf");
    let model = load_gltf(path).unwrap();
    let skeleton = model.skeleton.clone().unwrap();
    let clip = model.animations.iter().find(|c| c.name == "Wave").unwrap();
    let scene = |renderer: &mut Renderer| {
        let mesh = renderer.upload_mesh(&model.primitives[0].mesh);
        let material = renderer.create_material(MaterialDesc {
            base_color: [0.9, 0.6, 0.2, 1.0],
            ..Default::default()
        });
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.3, 3.0).looking_at(Vec3::new(0.0, 0.3, 0.0), Vec3::Y),
            Camera {
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.5), Vec3::Y),
            DirectionalLight::default(),
        ));
        let robot = world.spawn_bundle((
            Transform::default(),
            SkinnedMeshRenderer {
                mesh,
                material,
                joints: skeleton.palette(&skeleton.rest_pose()),
            },
        ));
        (world, robot)
    };
    let (mut world, robot) = scene(&mut renderer);
    let (mut reference_world, reference_robot) = scene(&mut reference);
    set(&mut renderer, |s| {
        s.anti_aliasing = AntiAliasing::Taa;
        s.ambient_occlusion = Some(AmbientOcclusion::default());
    });
    set(&mut reference, |s| {
        s.ambient_occlusion = Some(AmbientOcclusion::default());
    });
    let mut worst: f64 = 0.0;
    for frame in 0..30 {
        let mut pose = skeleton.rest_pose();
        clip.sample(frame as f32 / 30.0, &mut pose);
        let joints = skeleton.palette(&pose);
        for (world, entity) in [(&mut world, robot), (&mut reference_world, reference_robot)] {
            world.get_mut::<SkinnedMeshRenderer>(entity).unwrap().joints = joints.clone();
        }
        let smoothed = render(&mut renderer, &world);
        let aliased = render(&mut reference, &reference_world);
        if frame == 20 {
            save(&smoothed, "taa_skinned.png");
        }
        if frame >= 4 {
            worst = worst.max(mean_difference(&smoothed, &aliased));
        }
    }
    assert!(worst < 3.0, "worst mean difference {worst}");
}

#[test]
fn packed_depth_matches_float_depth() {
    let _gpu = one_at_a_time();
    // GPUs that can't render to 32-bit float textures get the pre-pass depth packed into 8-bit
    // channels; ambient occlusion and TAA must look the same either way.
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let float_targets = renderer.caps().float_render_targets;
    let tiers: &[Tier] = if renderer.caps().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    };
    let converged = |renderer: &mut Renderer| {
        let world = cube_on_floor(renderer, ambient_only());
        set(renderer, |s| {
            s.anti_aliasing = AntiAliasing::Taa;
            s.ambient_occlusion = Some(AmbientOcclusion {
                radius: 0.6,
                intensity: 1.5,
            });
        });
        (0..16).map(|_| render(renderer, &world)).last().unwrap()
    };
    for &tier in tiers {
        renderer.set_tier(tier).unwrap();
        renderer.set_float_render_targets(false).unwrap();
        let packed = converged(&mut renderer);
        save(&packed, &format!("packed_depth_{tier:?}.png"));
        let (contact, open) = contact_and_open(&packed);
        assert!(
            contact + 30 < open,
            "{tier:?}: the crease still darkens: {contact} vs {open}"
        );
        if float_targets {
            renderer.set_float_render_targets(true).unwrap();
            let float = converged(&mut renderer);
            let difference = mean_difference(&packed, &float);
            assert!(difference < 0.25, "{tier:?}: {difference}");
        }
    }
}
