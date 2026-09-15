//! Terrain rendering: CDLOD geometry on both tiers, the crack test, holes, shadows and the
//! screen-space passes.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::ImageData;
use ackee_core::math::{Vec3, Vec4};
use ackee_ecs::World;
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, DirectionalLight, RenderError, Renderer, TerrainDesc,
    TerrainLayerLook, TerrainRenderer, Tier,
};
use ackee_scene::Transform;
use ackee_terrain::{TerrainAsset, TerrainLayer};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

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

const RED: [f64; 4] = [1.0, 0.0, 0.0, 1.0];

fn is_red(pixel: [u8; 4]) -> bool {
    pixel[0] > 120 && pixel[1] < 40 && pixel[2] < 40
}

/// Uploads a terrain and places it at `origin`.
fn place(
    renderer: &mut Renderer,
    world: &mut World,
    asset: &TerrainAsset,
    world_size: f32,
    height_scale: f32,
    origin: Vec3,
) {
    let desc = TerrainDesc {
        tiles: asset.manifest.tiles,
        world_size,
        height_scale,
        layers: vec![TerrainLayerLook {
            albedo: [0.6, 0.6, 0.6],
            roughness: 0.9,
        }],
        detail: 2.0,
        slots: 64,
    };
    let terrain = renderer.create_terrain(&desc);
    for (x, z) in asset.manifest.tile_coords() {
        assert!(renderer.upload_terrain_tile(terrain, x, z, asset.tile(x, z)));
    }
    world.spawn_bundle((
        Transform::from_translation(origin),
        TerrainRenderer { terrain },
    ));
}

fn world_with(camera: Transform) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        camera,
        Camera {
            far: 3000.0,
            clear_color: RED,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.4), Vec3::Y),
        DirectionalLight::default(),
    ));
    world
}

fn set_camera(world: &mut World, transform: Transform) {
    let (camera, _) = world
        .query::<(&mut Transform, &Camera)>()
        .next()
        .expect("a camera");
    *camera = transform;
}

/// The world point a pixel's ray meets the plane y = `height`, if it does in front of the
/// camera.
fn ground_hit(camera: &Transform, pixel: (u32, u32), height: f32) -> Option<Vec3> {
    let aspect = WIDTH as f32 / HEIGHT as f32;
    let proj = ackee_core::math::camera::rh::proj::directx::perspective(
        60f32.to_radians(),
        aspect,
        0.1,
        3000.0,
    );
    let inverse = (proj * camera.matrix().inverse()).inverse();
    let ndc_x = (pixel.0 as f32 + 0.5) / WIDTH as f32 * 2.0 - 1.0;
    let ndc_y = 1.0 - (pixel.1 as f32 + 0.5) / HEIGHT as f32 * 2.0;
    let far = inverse * Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
    let direction = (far.truncate() / far.w - camera.translation).normalize();
    if direction.y >= -1e-4 {
        return None;
    }
    let t = (height - camera.translation.y) / direction.y;
    (t > 0.0).then(|| camera.translation + direction * t)
}

/// Done-when: a flat terrain over a red clear colour, seen from 50 camera positions across
/// level-of-detail and tile boundaries, shows no red where the view looks down onto it (on
/// every tier the adapter has).
#[test]
fn flat_terrain_has_no_cracks() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // 4 × 4 tiles of 128 m, 0.5 m cells, all at 10 m.
    let asset = TerrainAsset::from_heights((4, 4), vec![TerrainLayer::new("ground")], |_, _| 6553);
    let start = Transform::from_xyz(0.0, 5.0, 0.0);
    let mut world = world_with(start);
    place(&mut renderer, &mut world, &asset, 512.0, 100.0, Vec3::ZERO);
    let ground = 6553.0 / 65535.0 * 100.0;
    let tiers: &[Tier] = if renderer.info().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    };
    for &tier in tiers {
        renderer.set_tier(tier).unwrap();
        let mut worst = 0;
        for i in 0..50 {
            let t = i as f32 / 49.0;
            // A path across the terrain through tile corners and edges, at changing heights and
            // headings, looking slightly down.
            let position = Vec3::new(
                -200.0 + 400.0 * t,
                ground + 1.5 + 40.0 * (t * 7.0).sin().abs(),
                -128.0 + 250.0 * (t * 3.0).sin() * (1.0 - t),
            );
            let yaw = t * std::f32::consts::TAU * 2.3;
            let target =
                position + Vec3::new(yaw.cos(), -0.25 - 0.3 * (t * 5.0).cos().abs(), yaw.sin());
            let camera = Transform::from_translation(position).looking_at(target, Vec3::Y);
            set_camera(&mut world, camera);
            renderer.render_world(&world).unwrap();
            let image = renderer.read_pixels().unwrap();
            assert!(renderer.stats().terrain_nodes > 0);
            let mut red = 0;
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    // Only pixels whose ray meets the terrain well inside its edges.
                    let Some(hit) = ground_hit(&camera, (x, y), ground) else {
                        continue;
                    };
                    if hit.x.abs() > 250.0 || hit.z.abs() > 250.0 {
                        continue;
                    }
                    if is_red(image.pixel(x, y)) {
                        red += 1;
                    }
                }
            }
            if red > worst {
                worst = red;
                save(&image, &format!("terrain_crack_{tier:?}_{i}.png"));
            }
            assert_eq!(
                red, 0,
                "{red} red pixels below the horizon on {tier:?} from camera {i} at {position}"
            );
        }
    }
}

fn hills(x: u32, z: u32) -> u16 {
    let (x, z) = (x as f32 * 0.03, z as f32 * 0.021);
    ((x.sin() * z.cos() * 0.5 + 0.5) * 30000.0 + (x * 3.1).cos() * 2000.0 + 4000.0) as u16
}

/// Hills seen from above, from many heights and positions: every pixel is terrain.
#[test]
fn hilly_terrain_has_no_cracks_from_above() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let asset = TerrainAsset::from_heights((3, 3), vec![TerrainLayer::new("ground")], hills);
    let mut world = world_with(Transform::default());
    place(
        &mut renderer,
        &mut world,
        &asset,
        384.0,
        60.0,
        Vec3::new(0.0, -10.0, 0.0),
    );
    for i in 0..30 {
        let t = i as f32 / 29.0;
        // Low enough that the view stays inside the 384 m terrain.
        let position = Vec3::new(
            -60.0 + 120.0 * t,
            40.0 + 50.0 * (t * 4.0).sin().abs(),
            50.0 * (t * 9.0).cos(),
        );
        let camera = Transform::from_translation(position).looking_at(
            position + Vec3::new(0.2 * (t * 6.0).sin(), -1.0, 0.15),
            Vec3::Y,
        );
        set_camera(&mut world, camera);
        renderer.render_world(&world).unwrap();
        let image = renderer.read_pixels().unwrap();
        let red = image
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| is_red(**p))
            .count();
        if red > 0 {
            save(&image, &format!("terrain_hills_crack_{i}.png"));
        }
        assert_eq!(red, 0, "{red} red pixels from camera {i} at {position}");
    }
}

/// The same terrain on both tiers renders alike, casts shadows, and holes show what is below.
#[test]
fn terrain_renders_on_both_tiers_with_shadows_and_holes() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let mut asset = TerrainAsset::from_heights((2, 2), vec![TerrainLayer::new("ground")], hills);
    // A 20 × 20 cell hole in tile (1, 1).
    for row in 100..120 {
        for column in 100..120 {
            asset.tile_mut(1, 1).set_hole(column, row, true);
        }
    }
    let camera =
        Transform::from_xyz(-60.0, 90.0, -60.0).looking_at(Vec3::new(40.0, 0.0, 40.0), Vec3::Y);
    let mut world = world_with(camera);
    place(&mut renderer, &mut world, &asset, 256.0, 60.0, Vec3::ZERO);

    let detected = renderer.info().tier;
    let tiers: &[Tier] = if detected == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    };
    let mut images = Vec::new();
    for &tier in tiers {
        renderer.set_tier(tier).unwrap();
        renderer.render_world(&world).unwrap();
        let image = renderer.read_pixels().unwrap();
        let stats = renderer.stats();
        assert!(stats.terrain_nodes > 0, "{stats:?}");
        assert!(stats.terrain_shadow_nodes > 0, "{stats:?}");
        save(&image, &format!("terrain_{tier:?}.png"));
        // The hole (world x and z from 50 to 60 m) shows the red clear colour.
        let red = image
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| is_red(**p))
            .count();
        assert!(
            red > 20,
            "the hole shows through: {red} red pixels on {tier:?}"
        );
        images.push(image);
    }
    if let [full, downlevel] = &images[..] {
        let difference: u64 = full
            .rgba8
            .iter()
            .zip(&downlevel.rgba8)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        let mean = difference as f64 / full.rgba8.len() as f64;
        assert!(mean < 2.0, "the tiers differ by {mean} on average");
    }
    if detected == Tier::Full {
        renderer.set_tier(Tier::Full).unwrap();
    }

    // Removing every tile removes the terrain.
    let terrain = world
        .query_ref::<&TerrainRenderer>()
        .next()
        .unwrap()
        .terrain;
    for (x, z) in asset.manifest.tile_coords() {
        assert!(renderer.remove_terrain_tile(terrain, x, z));
    }
    renderer.render_world(&world).unwrap();
    assert_eq!(renderer.stats().terrain_nodes, 0);
    let image = renderer.read_pixels().unwrap();
    assert!(image.rgba8.as_chunks::<4>().0.iter().all(|p| is_red(*p)));
}

/// Terrain shades its own shadows: the far side of a ridge from the sun is darker.
#[test]
fn ridges_shadow_the_ground_behind_them() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // A wall-like ridge along Z at x = 0, 20 m high; flat ground elsewhere.
    let asset = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("ground")], |x, _| {
        if (124..132).contains(&x) { 65535 } else { 0 }
    });
    // Close enough that the ground is within the shadow distance.
    let camera = Transform::from_xyz(0.0, 60.0, 0.1).looking_at(Vec3::ZERO, Vec3::Y);
    let mut world = World::new();
    world.spawn_bundle((
        camera,
        Camera {
            far: 1000.0,
            clear_color: RED,
            ..Default::default()
        },
    ));
    // Low sun from +X: the ground on the −X side of the ridge is in shadow.
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-1.0, -0.35, 0.0), Vec3::Y),
        DirectionalLight {
            ambient: [0.05, 0.05, 0.05],
            ..Default::default()
        },
    ));
    place(&mut renderer, &mut world, &asset, 128.0, 20.0, Vec3::ZERO);
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    save(&image, "terrain_ridge_shadow.png");
    let brightness = |x: u32| {
        let p = image.pixel(x, HEIGHT / 2);
        u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])
    };
    // One side of the ridge is in its shadow, the other lit (which side is screen left depends
    // on the camera's roll, so compare them).
    let (left, right) = (brightness(WIDTH / 2 - 25), brightness(WIDTH / 2 + 25));
    assert!(
        left.max(right) > left.min(right) + 60,
        "left {left}, right {right}"
    );
}

/// With ambient occlusion and TAA on, terrain goes through the depth and motion pre-pass.
#[test]
fn terrain_draws_into_the_pre_pass() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let asset = TerrainAsset::from_heights((2, 2), vec![TerrainLayer::new("ground")], hills);
    let camera =
        Transform::from_xyz(-40.0, 50.0, -40.0).looking_at(Vec3::new(20.0, 5.0, 20.0), Vec3::Y);
    let mut world = world_with(camera);
    place(&mut renderer, &mut world, &asset, 256.0, 60.0, Vec3::ZERO);
    let mut settings = renderer.post_settings();
    settings.ambient_occlusion = Some(AmbientOcclusion::default());
    settings.anti_aliasing = AntiAliasing::Taa;
    renderer.set_post_settings(settings);
    for _ in 0..4 {
        renderer.render_world(&world).unwrap();
    }
    let image = renderer.read_pixels().unwrap();
    save(&image, "terrain_taa_ao.png");
    let terrain = image
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| !is_red(**p))
        .count();
    assert!(
        terrain > (WIDTH * HEIGHT) as usize / 2,
        "{terrain} terrain pixels"
    );
}
