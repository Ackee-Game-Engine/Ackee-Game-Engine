//! Terrain rendering: CDLOD geometry on both tiers, the crack test, holes, shadows, the
//! screen-space passes, and layer materials (textures, height blending, normal maps, triplanar
//! mapping and macro variation).
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{CookedTexture, ImageData, TextureData, TextureUsage};
use ackee_core::Handle;
use ackee_core::math::{Vec3, Vec4};
use ackee_ecs::World;
use ackee_render::decals::DecalDesc;
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, Decal, DirectionalLight, GpuTerrain, PostSettings,
    RenderError, Renderer, Shelter, TerrainDesc, TerrainLayerLook, TerrainLayerTextures,
    TerrainRenderer, TerrainTextureMisfit, Tier,
};
use ackee_scene::Transform;
use ackee_terrain::{TerrainAsset, TerrainLayer, TextureKind};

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
            ..Default::default()
        }],
        height_blend: 0.2,
        macro_variation: 0.0,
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

/// The mean brightness of a rectangle of the picture.
fn mean(image: &ImageData, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> f32 {
    let count = (xs.len() * ys.len() * 3) as f32;
    let mut sum = 0;
    for y in ys {
        for x in xs.clone() {
            let p = image.pixel(x, y);
            sum += u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
        }
    }
    sum as f32 / count
}

/// Inside a shelter neither the sky nor the sun lights the ground (ABI 1.60), its ends see as
/// much sky as they say, and the ground beside it is as it was.
#[test]
fn a_shelter_keeps_the_sky_off_the_ground_inside_it() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let asset = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("ground")], |_, _| 0);
    let camera = Transform::from_xyz(0.0, 40.0, 0.1).looking_at(Vec3::ZERO, Vec3::Y);
    let mut world = world_with(camera);
    place(&mut renderer, &mut world, &asset, 128.0, 20.0, Vec3::ZERO);
    // Bloom would spread the lit ground's light over the dark.
    let mut settings = renderer.post_settings();
    settings.bloom_intensity = 0.0;
    renderer.set_post_settings(settings);
    let mut shot = |shelters: Vec<Shelter>, name: &str| {
        renderer.set_shelters(shelters);
        renderer.render_world(&world).unwrap();
        let image = renderer.read_pixels().unwrap();
        save(&image, name);
        image
    };
    let open = shot(Vec::new(), "terrain_shelter_none.png");
    let tube = Shelter {
        a: Vec3::new(-20.0, 0.0, 0.0),
        b: Vec3::new(20.0, 0.0, 0.0),
        radius: 5.0,
        sky_a: 0.0,
        sky_b: 0.0,
    };
    let dark = shot(vec![tube], "terrain_shelter_dark.png");
    let (w, h) = (WIDTH / 2, HEIGHT / 2);
    let (middle, beside) = ((w - 30..w + 30, h - 8..h + 8), (w - 30..w + 30, 5..25));
    let lit = mean(&open, middle.0.clone(), middle.1.clone());
    assert!(lit > 60.0, "{lit}");
    let under = mean(&dark, middle.0, middle.1);
    assert!(under < 3.0, "the sky still lights it: {under} of {lit}");
    let (before, after) = (
        mean(&open, beside.0.clone(), beside.1.clone()),
        mean(&dark, beside.0, beside.1),
    );
    assert!((before - after).abs() < 1.0, "{before} {after}");

    // Two stretches end to end, one light and one dark: the dark one stops where it ends.
    let half = |a: f32, b: f32, sky: f32| Shelter {
        a: Vec3::new(a, 0.0, 0.0),
        b: Vec3::new(b, 0.0, 0.0),
        sky_a: sky,
        sky_b: sky,
        ..tube
    };
    let split = shot(
        vec![half(-20.0, 0.0, 0.0), half(0.0, 20.0, 1.0)],
        "terrain_shelter_split.png",
    );
    let sides = [w - 12..w - 3, w + 4..w + 13].map(|xs| mean(&split, xs, h - 5..h + 5));
    let (light, shade) = (sides[0].max(sides[1]), sides[0].min(sides[1]));
    assert!(light > lit * 0.8 && shade < 3.0, "{light} {shade} of {lit}");

    // Daylight from one end.
    let fading = shot(
        vec![Shelter { sky_a: 1.0, ..tube }],
        "terrain_shelter_fading.png",
    );
    let ends = [w - 76..w - 68, w + 68..w + 76].map(|xs| mean(&fading, xs, h - 5..h + 5));
    let (bright, dim) = (ends[0].max(ends[1]), ends[0].min(ends[1]));
    assert!(
        bright > lit * 0.7 && dim < lit * 0.5,
        "{bright} {dim} of {lit}"
    );
}

/// A frame with no toon bands, clouds, tunnels, probes or reflections is lit by shaders built
/// without them, to the same picture. A shelter far off the map is what makes the other kind of
/// frame here: nothing on the ground is inside it, and the shaders have to look.
#[test]
fn plain_light_draws_the_same_ground() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let layers = ["grass", "rock", "sand"].map(TerrainLayer::new).to_vec();
    let mut asset = TerrainAsset::from_heights((1, 1), layers, hills);
    // One layer, two and three, side by side.
    for row in 0..257 {
        for column in 0..257 {
            let weights = match column / 64 {
                0 => [255, 0, 0, 0, 0, 0, 0, 0],
                1 => [0, 120, 135, 0, 0, 0, 0, 0],
                2 => [85, 85, 85, 0, 0, 0, 0, 0],
                _ => [0, 0, 255, 0, 0, 0, 0, 0],
            };
            asset.tile_mut(0, 0).set_splat(column, row, weights);
        }
    }
    let camera = Transform::from_xyz(0.0, 60.0, 50.0).looking_at(Vec3::ZERO, Vec3::Y);
    let mut world = world_with(camera);
    place(&mut renderer, &mut world, &asset, 128.0, 20.0, Vec3::ZERO);
    let mut shot = |shelters: Vec<Shelter>, plain: bool| {
        renderer.set_shelters(shelters);
        renderer.render_world(&world).unwrap();
        assert_eq!(renderer.stats().plain_light, plain);
        renderer.read_pixels().unwrap()
    };
    let plain = shot(Vec::new(), true);
    save(&plain, "terrain_plain_light.png");
    let far = Vec3::new(5000.0, 0.0, 5000.0);
    let full = shot(
        vec![Shelter {
            a: far,
            b: far + Vec3::X * 20.0,
            radius: 5.0,
            sky_a: 0.0,
            sky_b: 0.0,
        }],
        false,
    );
    let apart = (plain.rgba8.iter().zip(&full.rgba8))
        .map(|(a, b)| a.abs_diff(*b))
        .max();
    assert!(apart <= Some(1), "a channel is {apart:?} apart");
}

/// The underground view leaves out as much of the ground as it is asked to, on both the forward
/// pass alone and with the pre-pass, and puts it back.
#[test]
fn the_ground_is_seen_through_as_far_as_asked() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let asset = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("ground")], |_, _| 0);
    let camera = Transform::from_xyz(0.0, 40.0, 0.1).looking_at(Vec3::ZERO, Vec3::Y);
    let mut world = world_with(camera);
    place(&mut renderer, &mut world, &asset, 128.0, 20.0, Vec3::ZERO);
    for pre_pass in [false, true] {
        let mut settings = renderer.post_settings();
        settings.anti_aliasing = AntiAliasing::None;
        settings.ambient_occlusion = pre_pass.then(AmbientOcclusion::default);
        renderer.set_post_settings(settings);
        for (xray, expected) in [(0.0, 0.0), (0.5, 0.5), (1.0, 1.0), (0.0, 0.0)] {
            renderer.set_terrain_xray(xray);
            renderer.render_world(&world).unwrap();
            let image = renderer.read_pixels().unwrap();
            save(&image, &format!("terrain_xray_{pre_pass}_{xray}.png"));
            let pixels = image.rgba8.as_chunks::<4>().0;
            let through = pixels.iter().filter(|p| is_red(**p)).count() as f32;
            let share = through / pixels.len() as f32;
            assert!(
                (share - expected).abs() < 0.03,
                "{share} seen through at {xray}, pre-pass {pre_pass}"
            );
        }
    }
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

/// An editor's brush dab re-uploads only the rectangle it changed: the terrain then draws
/// exactly as if the whole tile had been uploaded again, on both tiers.
#[test]
fn region_updates_draw_like_whole_uploads() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let flat = TerrainAsset::from_heights((2, 1), vec![TerrainLayer::new("ground")], |_, _| 8000);
    let mut edited = flat.clone();
    // A mound, a hole and a painted patch inside one rectangle of tile (1, 0).
    let rect = ackee_terrain::TileRect::from_corners(40, 60, 90, 120).unwrap();
    let tile = edited.tile_mut(1, 0);
    for row in rect.row..rect.row + rect.height {
        for column in rect.column..rect.column + rect.width {
            let d = ((column as f32 - 65.0).powi(2) + (row as f32 - 90.0).powi(2)).sqrt();
            tile.set_height(
                column,
                row,
                8000 + (20000.0 * (1.0 - d / 30.0).max(0.0)) as u16,
            );
            tile.set_splat(column, row, [0, 255, 0, 0, 0, 0, 0, 0]);
        }
    }
    for row in 100..110 {
        for column in 60..70 {
            tile.set_hole(column, row, true);
        }
    }
    let camera =
        Transform::from_xyz(0.0, 90.0, -80.0).looking_at(Vec3::new(20.0, 10.0, 0.0), Vec3::Y);
    let desc = TerrainDesc {
        tiles: (2, 1),
        world_size: 256.0,
        height_scale: 60.0,
        layers: vec![
            TerrainLayerLook {
                albedo: [0.6, 0.6, 0.6],
                roughness: 0.9,
                ..Default::default()
            },
            TerrainLayerLook {
                albedo: [0.1, 0.5, 0.1],
                roughness: 0.9,
                ..Default::default()
            },
        ],
        height_blend: 0.2,
        macro_variation: 0.0,
        detail: 2.0,
        slots: 64,
    };
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let mut images = Vec::new();
        // The flat terrain, the flat one with the region updated, and the edited one uploaded.
        for (first, region) in [(&flat, false), (&flat, true), (&edited, false)] {
            let terrain = renderer.create_terrain(&desc);
            for (x, z) in first.manifest.tile_coords() {
                assert!(renderer.upload_terrain_tile(terrain, x, z, first.tile(x, z)));
            }
            if region {
                assert!(renderer.update_terrain_tile_region(
                    terrain,
                    1,
                    0,
                    edited.tile(1, 0),
                    rect
                ));
            }
            let mut world = world_with(camera);
            world.spawn_bundle((Transform::default(), TerrainRenderer { terrain }));
            renderer.render_world(&world).unwrap();
            images.push(renderer.read_pixels().unwrap());
            renderer.destroy_terrain(terrain);
        }
        save(&images[1], &format!("terrain_region_{tier:?}.png"));
        assert!(
            images[1].rgba8 == images[2].rgba8,
            "a region update draws like a whole upload on {tier:?}"
        );
        let changed = images[0]
            .rgba8
            .iter()
            .zip(&images[1].rgba8)
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            changed > 400,
            "the edit shows: {changed} bytes changed on {tier:?}"
        );
    }
    let terrain = renderer.create_terrain(&desc);
    assert!(
        !renderer.update_terrain_tile_region(terrain, 0, 0, flat.tile(0, 0), rect),
        "tiles that aren't uploaded can't be updated"
    );
}

/// Phase 23, step 4: a tile written again into the slot a drawn frame used waits for the next
/// frame rather than landing in the one being drawn (with a render thread, the write would
/// otherwise reach the GPU in the middle of it), and the next frame has it: it is not a frame
/// late either. The same goes for a decal's image, written into an array the frame binds.
#[test]
fn a_tile_written_between_frames_waits_for_the_next_one_and_is_in_it() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let flat = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("ground")], |_, _| 8000);
    let raised = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("ground")], |x, _| {
        8000 + (x as u16 % 64) * 200
    });
    let camera =
        Transform::from_xyz(0.0, 90.0, -80.0).looking_at(Vec3::new(20.0, 10.0, 0.0), Vec3::Y);
    let desc = TerrainDesc {
        tiles: (1, 1),
        world_size: 128.0,
        height_scale: 60.0,
        layers: vec![TerrainLayerLook {
            albedo: [0.6, 0.6, 0.6],
            roughness: 0.9,
            ..Default::default()
        }],
        height_blend: 0.2,
        macro_variation: 0.0,
        detail: 2.0,
        slots: 4,
    };
    let terrain = renderer.create_terrain(&desc);
    assert!(renderer.upload_terrain_tile(terrain, 0, 0, flat.tile(0, 0)));
    assert!(
        renderer.deferred_gpu_writes() > 0,
        "a tile's texels wait for the frame"
    );
    let mut world = world_with(camera);
    world.spawn_bundle((Transform::default(), TerrainRenderer { terrain }));
    renderer.render_world(&world).unwrap();
    assert_eq!(
        renderer.deferred_gpu_writes(),
        0,
        "the frame made the writes"
    );
    let before = renderer.read_pixels().unwrap();

    // The same tile again: its slot, written in place.
    assert!(renderer.upload_terrain_tile(terrain, 0, 0, raised.tile(0, 0)));
    assert!(renderer.deferred_gpu_writes() > 0);
    renderer.render_world(&world).unwrap();
    assert_eq!(renderer.deferred_gpu_writes(), 0);
    let after = renderer.read_pixels().unwrap();

    // What a fresh upload of the raised tile draws, for comparison.
    let fresh = renderer.create_terrain(&desc);
    assert!(renderer.upload_terrain_tile(fresh, 0, 0, raised.tile(0, 0)));
    let mut fresh_world = world_with(camera);
    fresh_world.spawn_bundle((Transform::default(), TerrainRenderer { terrain: fresh }));
    renderer.render_world(&fresh_world).unwrap();
    let expected = renderer.read_pixels().unwrap();
    save(&after, "terrain_rewritten_tile.png");
    assert!(
        after.rgba8 != before.rgba8,
        "the frame after the write draws the new tile"
    );
    assert!(
        after.rgba8 == expected.rgba8,
        "and draws it as a fresh upload of it would"
    );

    // A decal image goes into a layer of an array the frame binds, so it waits too.
    if renderer.info().tier == Tier::Full {
        let image = ImageData {
            width: 2,
            height: 2,
            rgba8: vec![255; 16],
        };
        assert!(renderer.decal_image(&image, None).is_some());
        assert_eq!(
            renderer.deferred_gpu_writes(),
            2,
            "the albedo and the normal layer wait for the frame"
        );
        renderer.render_world(&world).unwrap();
        assert_eq!(renderer.deferred_gpu_writes(), 0);
    }
}

fn tiers(renderer: &Renderer) -> &'static [Tier] {
    if renderer.info().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    }
}

fn solid(size: u32, texel: [u8; 4]) -> TextureData {
    TextureData::Image(ImageData {
        width: size,
        height: size,
        rgba8: texel.repeat((size * size) as usize),
    })
}

/// A `size` × `size` checkerboard of `cell`-texel squares.
fn checker(size: u32, cell: u32, dark: [u8; 4], light: [u8; 4]) -> TextureData {
    let rgba8 = (0..size * size)
        .flat_map(|i| {
            let (x, y) = (i % size / cell, i / size / cell);
            if (x + y) % 2 == 0 { dark } else { light }
        })
        .collect();
    TextureData::Image(ImageData {
        width: size,
        height: size,
        rgba8,
    })
}

/// A flat 64 m, single-tile terrain whose every sample has `splat` weights, drawn with `looks`
/// and `textures`, seen from 40 m straight above (screen right is +X, screen up −Z) under a
/// sun shining along `sun`. Returns the frame.
struct Flat<'a> {
    looks: Vec<TerrainLayerLook>,
    textures: Vec<TerrainLayerTextures<'a>>,
    splat: [u8; 8],
    /// Samples with a column below 128 get `left_splat` instead, when set.
    left_splat: Option<[u8; 8]>,
    height_blend: f32,
    macro_variation: f32,
    sun: Vec3,
    world_size: f32,
    height: f32,
}

impl Default for Flat<'_> {
    fn default() -> Self {
        Self {
            looks: vec![TerrainLayerLook::default()],
            textures: Vec::new(),
            splat: [255, 0, 0, 0, 0, 0, 0, 0],
            left_splat: None,
            height_blend: 0.2,
            macro_variation: 0.0,
            sun: Vec3::NEG_Y,
            world_size: 64.0,
            height: 40.0,
        }
    }
}

impl Flat<'_> {
    fn render(&self, renderer: &mut Renderer) -> (ImageData, Vec<TerrainTextureMisfit>) {
        let layers = (0..self.looks.len())
            .map(|i| TerrainLayer::new(format!("layer {i}")))
            .collect();
        let mut asset = TerrainAsset::from_heights((1, 1), layers, |_, _| 0);
        for row in 0..257 {
            for column in 0..257 {
                let weights = match self.left_splat {
                    Some(left) if column < 128 => left,
                    _ => self.splat,
                };
                asset.tile_mut(0, 0).set_splat(column, row, weights);
            }
        }
        let terrain = renderer.create_terrain(&TerrainDesc {
            tiles: (1, 1),
            world_size: self.world_size,
            height_scale: 10.0,
            layers: self.looks.clone(),
            height_blend: self.height_blend,
            macro_variation: self.macro_variation,
            detail: 2.0,
            slots: 1,
        });
        assert!(renderer.upload_terrain_tile(terrain, 0, 0, asset.tile(0, 0)));
        let misfits = renderer.set_terrain_textures(terrain, &self.textures);
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, self.height, 0.0).looking_at(Vec3::ZERO, Vec3::NEG_Z),
            Camera {
                clear_color: [0.0, 0.0, 0.0, 1.0],
                far: 1000.0,
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(self.sun, Vec3::Z),
            DirectionalLight {
                shadows: false,
                ..Default::default()
            },
        ));
        world.spawn_bundle((Transform::default(), TerrainRenderer { terrain }));
        renderer.render_world(&world).unwrap();
        let image = renderer.read_pixels().unwrap();
        renderer.destroy_terrain(terrain);
        (image, misfits)
    }
}

fn luminance(pixel: [u8; 4]) -> i32 {
    i32::from(pixel[0]) + i32::from(pixel[1]) + i32::from(pixel[2])
}

/// Painted layers show their own albedo textures, on both tiers.
#[test]
fn layer_textures_follow_the_painted_weights() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let red = solid(16, [230, 30, 30, 255]);
    let blue = solid(16, [30, 30, 230, 255]);
    let flat = Flat {
        looks: vec![TerrainLayerLook::default(); 2],
        textures: vec![
            TerrainLayerTextures {
                albedo: Some(&red),
                ..Default::default()
            },
            TerrainLayerTextures {
                albedo: Some(&blue),
                ..Default::default()
            },
        ],
        left_splat: Some([255, 0, 0, 0, 0, 0, 0, 0]),
        splat: [0, 255, 0, 0, 0, 0, 0, 0],
        ..Default::default()
    };
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let (image, misfits) = flat.render(&mut renderer);
        assert!(misfits.is_empty());
        save(&image, &format!("terrain_layers_{tier:?}.png"));
        let left = image.pixel(WIDTH / 4, HEIGHT / 2);
        let right = image.pixel(3 * WIDTH / 4, HEIGHT / 2);
        assert!(
            left[0] > left[2] + 60,
            "the red layer on the left on {tier:?}: {left:?}"
        );
        assert!(
            right[2] > right[0] + 60,
            "the blue layer on the right on {tier:?}: {right:?}"
        );
    }
}

/// Where two layers are painted half and half, the one whose height map is higher shows.
#[test]
fn height_maps_decide_which_layer_shows_where_they_blend() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let tall_red = solid(16, [230, 30, 30, 255]);
    let tall_blue = solid(16, [30, 30, 230, 255]);
    let low_blue = solid(16, [30, 30, 230, 0]);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let blend = |blue: &TextureData, renderer: &mut Renderer| {
            let flat = Flat {
                looks: vec![TerrainLayerLook::default(); 2],
                textures: vec![
                    TerrainLayerTextures {
                        albedo: Some(&tall_red),
                        ..Default::default()
                    },
                    TerrainLayerTextures {
                        albedo: Some(blue),
                        ..Default::default()
                    },
                ],
                splat: [128, 127, 0, 0, 0, 0, 0, 0],
                ..Default::default()
            };
            flat.render(renderer).0.pixel(WIDTH / 2, HEIGHT / 2)
        };
        let even = blend(&tall_blue, &mut renderer);
        assert!(
            (i32::from(even[0]) - i32::from(even[2])).abs() < 40,
            "equal heights mix evenly on {tier:?}: {even:?}"
        );
        let red = blend(&low_blue, &mut renderer);
        assert!(
            red[0] > red[2] + 80,
            "the taller layer wins on {tier:?}: {red:?}"
        );
    }
}

/// A normal map's red channel tilts the ground toward +X and its green channel toward −Z (up
/// the image), so a sun from that side lights it more.
#[test]
fn normal_maps_tilt_the_ground_toward_their_red_and_green_axes() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let flat_normal = solid(16, [128, 128, 255, 255]);
    let toward_x = solid(16, [230, 128, 255, 255]);
    let toward_neg_z = solid(16, [128, 230, 255, 255]);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let mut brightness = |normal: &TextureData, sun: Vec3| {
            let flat = Flat {
                looks: vec![TerrainLayerLook {
                    albedo: [0.5; 3],
                    ..Default::default()
                }],
                textures: vec![TerrainLayerTextures {
                    normal: Some(normal),
                    ..Default::default()
                }],
                sun,
                ..Default::default()
            };
            luminance(flat.render(&mut renderer).0.pixel(WIDTH / 2, HEIGHT / 2))
        };
        // Suns shining down and along −X (from +X), +X, +Z (from −Z) and −Z.
        let from_pos_x = Vec3::new(-1.0, -1.0, 0.0);
        let from_neg_x = Vec3::new(1.0, -1.0, 0.0);
        let from_neg_z = Vec3::new(0.0, -1.0, 1.0);
        let from_pos_z = Vec3::new(0.0, -1.0, -1.0);
        let level = brightness(&flat_normal, from_pos_x);
        let lit = brightness(&toward_x, from_pos_x);
        let away = brightness(&toward_x, from_neg_x);
        assert!(
            lit > level + 15 && level > away + 15,
            "red on {tier:?}: {away} < {level} < {lit}"
        );
        let lit = brightness(&toward_neg_z, from_neg_z);
        let away = brightness(&toward_neg_z, from_pos_z);
        assert!(lit > away + 30, "green on {tier:?}: {away} < {lit}");
    }
}

/// A cliff is textured from the side: a checkerboard stays a checkerboard up the wall instead
/// of smearing into streaks.
#[test]
fn steep_slopes_are_textured_from_the_side() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // A 20 m wall at x = −2.25 m (columns 123 to 124) facing −X, flat ground elsewhere.
    let asset = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("rock")], |x, _| {
        if (124..132).contains(&x) { 65535 } else { 0 }
    });
    let squares = checker(64, 8, [20, 20, 20, 255], [235, 235, 235, 255]);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let terrain = renderer.create_terrain(&TerrainDesc {
            tiles: (1, 1),
            world_size: 128.0,
            height_scale: 20.0,
            layers: vec![TerrainLayerLook {
                // One-meter squares.
                size: 8.0,
                ..Default::default()
            }],
            height_blend: 0.2,
            macro_variation: 0.0,
            detail: 2.0,
            slots: 1,
        });
        assert!(renderer.upload_terrain_tile(terrain, 0, 0, asset.tile(0, 0)));
        renderer.set_terrain_textures(
            terrain,
            &[TerrainLayerTextures {
                albedo: Some(&squares),
                ..Default::default()
            }],
        );
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(-12.0, 10.0, 0.0).looking_at(Vec3::new(0.0, 10.0, 0.0), Vec3::Y),
            Camera::default(),
        ));
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::new(1.0, -0.3, 0.2), Vec3::Y),
            DirectionalLight {
                shadows: false,
                ..Default::default()
            },
        ));
        world.spawn_bundle((Transform::default(), TerrainRenderer { terrain }));
        renderer.render_world(&world).unwrap();
        let image = renderer.read_pixels().unwrap();
        save(&image, &format!("terrain_cliff_{tier:?}.png"));
        // Count dark-to-light changes up a column in the middle of the wall, against the
        // column's own brightness range.
        let column: Vec<i32> = (10..HEIGHT - 10)
            .map(|y| luminance(image.pixel(WIDTH / 2, y)))
            .collect();
        let (low, high) = (*column.iter().min().unwrap(), *column.iter().max().unwrap());
        assert!(
            high - low > 150,
            "the squares contrast on {tier:?}: {low} to {high}"
        );
        let (dark_below, light_above) = (low + (high - low) / 3, high - (high - low) / 3);
        let mut changes = 0;
        let mut light = None;
        for &value in &column {
            let now = if value > light_above {
                Some(true)
            } else if value < dark_below {
                Some(false)
            } else {
                light
            };
            if light.is_some() && now != light {
                changes += 1;
            }
            light = now;
        }
        assert!(
            changes >= 6,
            "{changes} square edges up the wall on {tier:?}"
        );
        renderer.destroy_terrain(terrain);
    }
}

/// Cooked (block-compressed where the GPU allows) textures look like the images they were
/// cooked from, and a texture whose size doesn't fit is reported and left out.
#[test]
fn cooked_layer_textures_render_like_their_images() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let albedo = checker(64, 16, [200, 120, 40, 200], [90, 160, 60, 255]);
    let normal = checker(64, 16, [160, 128, 255, 255], [100, 150, 255, 255]);
    let orm = solid(64, [255, 180, 0, 255]);
    let cook = |texture: &TextureData, usage: TextureUsage| {
        TextureData::Cooked(CookedTexture::cook(&texture.image(), usage, true))
    };
    let usage = |color, normal, data| TextureUsage {
        color,
        normal,
        data,
        sprite: false,
        mask: false,
    };
    let cooked_albedo = cook(&albedo, usage(true, false, false));
    let cooked_normal = cook(&normal, usage(false, true, false));
    let cooked_orm = cook(&orm, usage(false, false, true));
    let odd = solid(20, [0, 0, 0, 255]);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let mut render = |textures: TerrainLayerTextures| {
            Flat {
                looks: vec![TerrainLayerLook::default(); 2],
                textures: vec![
                    textures,
                    TerrainLayerTextures {
                        albedo: Some(&odd),
                        ..Default::default()
                    },
                ],
                sun: Vec3::new(-0.4, -1.0, 0.3),
                ..Default::default()
            }
            .render(&mut renderer)
        };
        let (plain, misfits) = render(TerrainLayerTextures {
            albedo: Some(&albedo),
            normal: Some(&normal),
            orm: Some(&orm),
        });
        assert_eq!(
            misfits,
            [TerrainTextureMisfit {
                layer: 1,
                kind: TextureKind::Albedo,
                size: (20, 20),
                array_size: (64, 64),
            }]
        );
        let (cooked, _) = render(TerrainLayerTextures {
            albedo: Some(&cooked_albedo),
            normal: Some(&cooked_normal),
            orm: Some(&cooked_orm),
        });
        save(&cooked, &format!("terrain_cooked_{tier:?}.png"));
        let difference: u64 = plain
            .rgba8
            .iter()
            .zip(&cooked.rgba8)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        let mean = difference as f64 / plain.rgba8.len() as f64;
        assert!(mean < 3.0, "cooked textures differ by {mean} on {tier:?}");
    }

    // The arrays stay compressed where the GPU supports BC.
    let terrain = renderer.create_terrain(&TerrainDesc {
        tiles: (1, 1),
        world_size: 64.0,
        height_scale: 1.0,
        layers: vec![TerrainLayerLook::default()],
        height_blend: 0.2,
        macro_variation: 0.0,
        detail: 2.0,
        slots: 1,
    });
    renderer.set_terrain_textures(
        terrain,
        &[TerrainLayerTextures {
            albedo: Some(&cooked_albedo),
            normal: Some(&cooked_normal),
            orm: None,
        }],
    );
    let gpu = renderer.terrain(terrain).unwrap();
    let (width, height, albedo_format, layers) = gpu.layer_array(TextureKind::Albedo);
    assert_eq!((width, height, layers), (64, 64, 2));
    let (_, _, normal_format, _) = gpu.layer_array(TextureKind::Normal);
    let (orm_width, _, orm_format, _) = gpu.layer_array(TextureKind::Orm);
    if renderer.caps().compressed_textures {
        assert_eq!(albedo_format, wgpu::TextureFormat::Bc7RgbaUnormSrgb);
        assert_eq!(normal_format, wgpu::TextureFormat::Bc5RgUnorm);
    } else {
        assert_eq!(albedo_format, wgpu::TextureFormat::Rgba8UnormSrgb);
        assert_eq!(normal_format, wgpu::TextureFormat::Rgba8Unorm);
    }
    // No ORM textures: a small plain array.
    assert_eq!(
        (orm_width, orm_format),
        (4, wgpu::TextureFormat::Rgba8Unorm)
    );
}

/// Macro variation breaks up a uniform layer's brightness across the terrain.
#[test]
fn macro_variation_varies_brightness_across_the_terrain() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let spread = |macro_variation: f32, renderer: &mut Renderer| {
        let (image, _) = Flat {
            looks: vec![TerrainLayerLook {
                albedo: [0.5; 3],
                ..Default::default()
            }],
            macro_variation,
            world_size: 512.0,
            height: 150.0,
            ..Default::default()
        }
        .render(renderer);
        save(&image, &format!("terrain_macro_{macro_variation}.png"));
        let values: Vec<i32> = (20..HEIGHT - 20)
            .step_by(8)
            .flat_map(|y| (20..WIDTH - 20).step_by(8).map(move |x| (x, y)))
            .map(|(x, y)| luminance(image.pixel(x, y)))
            .collect();
        values.iter().max().unwrap() - values.iter().min().unwrap()
    };
    let even = spread(0.0, &mut renderer);
    let varied = spread(1.0, &mut renderer);
    assert!(even < 8, "no variation: brightness spread {even}");
    assert!(varied > 40, "full variation: brightness spread {varied}");
}

/// The decal tests' ground: a flat 64 m terrain at y = 0 in a mid grey, seen at a slant so its
/// far side is in other clusters than its near side, with no bloom to carry a change from one
/// pixel to the next.
struct DecalGround {
    terrain: Handle<GpuTerrain>,
    camera: Transform,
}

impl DecalGround {
    fn new(renderer: &mut Renderer) -> Self {
        renderer.set_post_settings(PostSettings {
            bloom_intensity: 0.0,
            ..Default::default()
        });
        let asset = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("ground")], |_, _| 0);
        let terrain = renderer.create_terrain(&TerrainDesc {
            tiles: (1, 1),
            world_size: 64.0,
            height_scale: 10.0,
            layers: vec![TerrainLayerLook {
                albedo: [0.5; 3],
                roughness: 0.8,
                ..Default::default()
            }],
            height_blend: 0.2,
            macro_variation: 0.0,
            detail: 2.0,
            slots: 1,
        });
        assert!(renderer.upload_terrain_tile(terrain, 0, 0, asset.tile(0, 0)));
        Self {
            terrain,
            camera: Transform::from_xyz(0.0, 12.0, 20.0)
                .looking_at(Vec3::new(0.0, 0.0, -4.0), Vec3::Y),
        }
    }

    /// The ground under a sun shining along `sun`, and the decal `transform` places if there
    /// is one.
    fn render(
        &self,
        renderer: &mut Renderer,
        sun: Vec3,
        decal: Option<(Transform, Decal)>,
    ) -> ImageData {
        let mut world = World::new();
        world.spawn_bundle((
            self.camera,
            Camera {
                far: 3000.0,
                clear_color: RED,
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(sun, Vec3::Y),
            DirectionalLight {
                shadows: false,
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default(),
            TerrainRenderer {
                terrain: self.terrain,
            },
        ));
        if let Some(decal) = decal {
            world.spawn_bundle(decal);
        }
        renderer.render_world(&world).unwrap();
        renderer.read_pixels().unwrap()
    }
}

/// A box over the ground projecting straight down: centred at (`x`, `y`, `z`), `half` metres
/// either way across and `depth` metres up and down.
fn decal_box(x: f32, y: f32, z: f32, half: f32, depth: f32) -> Transform {
    Transform::from_xyz(x, y, z)
        .looking_to(Vec3::NEG_Y, Vec3::NEG_Z)
        .with_scale(Vec3::new(half, half, depth))
}

fn green_decal() -> Decal {
    Decal {
        desc: DecalDesc {
            base_color: [0.1, 0.9, 0.1, 1.0],
            edge_fade: 0.05,
            ..Default::default()
        },
    }
}

const SUN_FROM_ABOVE: Vec3 = Vec3::new(-0.3, -1.0, -0.4);

/// Phase 35f: a decal over the ground paints the ground inside its box, and only there. Every
/// pixel whose ground is outside the box is byte for byte what it was without the decal, and
/// every one well inside it has changed.
#[test]
fn a_decal_paints_the_ground_inside_its_box_and_nothing_outside_it() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.info().tier != Tier::Full {
        eprintln!("skipping: decals are the Full tier's");
        return;
    }
    let ground = DecalGround::new(&mut renderer);
    let (centre, half) = (Vec3::new(4.0, 0.0, -3.0), 3.0);
    let plain = ground.render(&mut renderer, SUN_FROM_ABOVE, None);
    let painted = ground.render(
        &mut renderer,
        SUN_FROM_ABOVE,
        Some((decal_box(centre.x, 0.0, centre.z, half, 1.0), green_decal())),
    );
    save(&plain, "terrain_decal_none.png");
    save(&painted, "terrain_decal.png");

    // A pixel's ground is where its centre's ray meets y = 0. Half a metre either way of the
    // box's edge is left out of both counts: the pixels the edge crosses, and its fade.
    let (mut inside, mut outside) = (0, 0);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let hit = ground_hit(&ground.camera, (x, y), 0.0)
                .filter(|hit| hit.x.abs() < 32.0 && hit.z.abs() < 32.0);
            let distance = hit.map_or(f32::INFINITY, |hit| {
                (hit.x - centre.x).abs().max((hit.z - centre.z).abs())
            });
            let (was, now) = (plain.pixel(x, y), painted.pixel(x, y));
            if distance > half + 0.5 {
                outside += 1;
                assert_eq!(
                    was, now,
                    "pixel ({x}, {y}) is outside the decal's box and changed"
                );
            } else if distance < half - 0.5 {
                inside += 1;
                assert!(
                    i32::from(now[1]) - i32::from(now[0]) > 40 && was[1].abs_diff(was[0]) < 8,
                    "pixel ({x}, {y}) is inside the decal's box and not painted: {was:?} -> {now:?}",
                );
            }
        }
    }
    assert!(
        inside > 300 && outside > 20_000,
        "{inside} pixels inside, {outside} outside"
    );
}

/// A frame whose decals do not reach the ground draws the ground byte for byte as a frame
/// with no decals: a box hovering over it is in the ground's clusters and tested by its
/// fragments, and paints none of them. And the Downlevel tier, which has no decals, draws the
/// ground under a decal as it draws it without one.
#[test]
fn ground_no_decal_reaches_is_unchanged_and_downlevel_ignores_decals() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let ground = DecalGround::new(&mut renderer);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let plain = ground.render(&mut renderer, SUN_FROM_ABOVE, None);
        let hovering = ground.render(
            &mut renderer,
            SUN_FROM_ABOVE,
            Some((decal_box(4.0, 6.0, -3.0, 3.0, 1.0), green_decal())),
        );
        assert!(
            plain.rgba8 == hovering.rgba8,
            "a decal clear of the ground changed it on {tier:?}"
        );
        if tier == Tier::Downlevel {
            let over = ground.render(
                &mut renderer,
                SUN_FROM_ABOVE,
                Some((decal_box(4.0, 0.0, -3.0, 3.0, 1.0), green_decal())),
            );
            assert!(
                plain.rgba8 == over.rgba8,
                "the Downlevel tier painted a decal on the ground"
            );
        }
    }
}

/// A decal's normal map leans the ground along the axes the terrain's own layers' normal maps
/// do (`normal_maps_tilt_the_ground_toward_their_red_and_green_axes`): red towards +X and
/// green towards −Z, on ground facing up.
#[test]
fn a_decal_normal_map_leans_the_ground_along_the_layers_axes() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.info().tier != Tier::Full {
        eprintln!("skipping: decals are the Full tier's");
        return;
    }
    let ground = DecalGround::new(&mut renderer);
    let solid_image = |texel: [u8; 4]| ImageData {
        width: 8,
        height: 8,
        rgba8: texel.repeat(64),
    };
    let white = solid_image([255; 4]);
    let toward_x = renderer
        .decal_image(&white, Some(&solid_image([230, 128, 255, 255])))
        .expect("a decal image");
    let toward_neg_z = renderer
        .decal_image(&white, Some(&solid_image([128, 230, 255, 255])))
        .expect("a decal image");
    // A grey decal over the middle of the frame, so the light is all that differs.
    let centre = Vec3::new(0.0, 0.0, -4.0);
    let mut brightness = |image: u32, sun: Vec3| {
        let decal = Decal {
            desc: DecalDesc {
                base_color: [0.5, 0.5, 0.5, 1.0],
                image: Some(image),
                ..Default::default()
            },
        };
        let frame = ground.render(
            &mut renderer,
            sun,
            Some((decal_box(centre.x, 0.0, centre.z, 3.0, 1.0), decal)),
        );
        luminance(frame.pixel(WIDTH / 2, HEIGHT / 2))
    };
    // Suns shining down and along −X (from +X), +X, +Z (from −Z) and −Z.
    let from_pos_x = Vec3::new(-1.0, -1.0, 0.0);
    let from_neg_x = Vec3::new(1.0, -1.0, 0.0);
    let from_neg_z = Vec3::new(0.0, -1.0, 1.0);
    let from_pos_z = Vec3::new(0.0, -1.0, -1.0);
    let lit = brightness(toward_x, from_pos_x);
    let away = brightness(toward_x, from_neg_x);
    assert!(lit > away + 30, "red: {away} < {lit}");
    let lit = brightness(toward_neg_z, from_neg_z);
    let away = brightness(toward_neg_z, from_pos_z);
    assert!(lit > away + 30, "green: {away} < {lit}");
}

/// A data overlay (ABI 1.62) colours the cells that have a value, in the colours it was given
/// whatever the exposure, and nothing else.
#[test]
fn an_overlay_tints_the_ground_by_its_cells() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let asset = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("ground")], |_, _| 0);
    let camera = Transform::from_xyz(0.0, 40.0, 0.1).looking_at(Vec3::ZERO, Vec3::Y);
    let mut world = world_with(camera);
    place(&mut renderer, &mut world, &asset, 128.0, 20.0, Vec3::ZERO);
    let mut settings = renderer.post_settings();
    settings.bloom_intensity = 0.0;
    renderer.set_post_settings(settings);
    let mut shot = |overlay: Option<ackee_render::WorldOverlay>, name: &str| {
        renderer.set_world_overlay(overlay);
        renderer.render_world(&world).unwrap();
        let image = renderer.read_pixels().unwrap();
        save(&image, name);
        image
    };
    let bare = shot(None, "terrain_overlay_none.png");
    // Left of the middle low, right of it high, and the far half with no value.
    let overlay = ackee_render::WorldOverlay {
        columns: 2,
        rows: 2,
        origin: [-20.0, -20.0],
        cell: 20.0,
        smooth: false,
        heights: None,
        opacity: 1.0,
        values: std::sync::Arc::new(vec![-1.0, -1.0, 0.0, 1.0]),
        colors: vec![[1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]],
    };
    let tinted = shot(Some(overlay.clone()), "terrain_overlay.png");
    let pixel = |image: &ImageData, x: u32, y: u32| {
        let i = ((y * WIDTH + x) * 4) as usize;
        [0, 1, 2].map(|c| image.rgba8[i + c])
    };
    let (w, h) = (WIDTH / 2, HEIGHT / 2);
    let (near, far) = (h + HEIGHT / 6, h - HEIGHT / 6);
    let [r, _, b] = pixel(&tinted, w - 20, near);
    assert!(r > 200 && b < 60, "low is red: {r} {b}");
    let [r, _, b] = pixel(&tinted, w + 20, near);
    assert!(b > 200 && r < 60, "high is blue: {r} {b}");
    for (x, y) in [(w - 20, far), (w + 20, far), (4, near)] {
        assert_eq!(pixel(&tinted, x, y), pixel(&bare, x, y), "at {x}, {y}");
    }
    let above = shot(
        Some(ackee_render::WorldOverlay {
            heights: Some((5.0, 10.0)),
            ..overlay
        }),
        "terrain_overlay_heights.png",
    );
    assert_eq!(pixel(&above, w - 20, near), pixel(&bare, w - 20, near));
}
