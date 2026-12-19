//! A scope's lens (ADR 0154): the scene again from the camera's eye at a narrower field of
//! view, laid into the frame as a circle.
//!
//! Unlit balls far down a black range: a red one straight ahead, a green one above it and to
//! its right, and a blue one off to the side where the lens does not reach. With a
//! [`ScopeView`] in the world the red ball fills the middle of the lens, the green one is still
//! above it and to its right, and the frame outside the lens is the frame without one. No
//! curve, no bloom and a fixed exposure of 1, so a pixel is the colour it was given. A terrain
//! seen through the lens is in it.
//!
//! The Full tier draws the lens; the Downlevel tier draws the frame it drew. Skips (passes
//! with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Vec2, Vec3};
use ackee_ecs::World;
use ackee_render::{
    AntiAliasing, Camera, DirectionalLight, Exposure, MaterialDesc, MaterialTemplate, MeshRenderer,
    PostSettings, RenderError, Renderer, ScopeView, TerrainDesc, TerrainLayerLook, TerrainRenderer,
    Tier,
};
use ackee_scene::Transform;
use ackee_terrain::{TerrainAsset, TerrainLayer};

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const WIDTH: u32 = 240;
const HEIGHT: u32 = 160;
/// The camera's vertical field of view, and the lens's: a 6x scope.
const FOV: f32 = 60.0;
const LENS: ScopeView = ScopeView {
    fov_degrees: FOV / 6.0,
    center: Vec2::new(0.5, 0.5),
    radius: 0.3,
    feather: 0.0,
};

fn headless_renderer(tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(mut renderer) => {
            if renderer.caps().tier != tier
                && let Err(message) = renderer.set_tier(tier)
            {
                eprintln!("skipping {tier:?}: {message}");
                return None;
            }
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                exposure: Exposure::Manual(1.0),
                anti_aliasing: AntiAliasing::None,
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
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image
            .save_png(std::path::PathBuf::from(dir).join(name))
            .unwrap();
    }
}

fn camera(world: &mut World, transform: Transform, clear: [f64; 4]) {
    world.spawn_bundle((
        transform,
        Camera {
            fov_y_radians: FOV.to_radians(),
            far: 3000.0,
            clear_color: clear,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.4), Vec3::Y),
        DirectionalLight {
            shadows: false,
            ..Default::default()
        },
    ));
}

/// The range: the camera at the origin looking down -Z, and the three balls.
fn range(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    camera(
        &mut world,
        Transform::from_xyz(0.0, 0.0, 0.0).looking_to(Vec3::NEG_Z, Vec3::Y),
        [0.0, 0.0, 0.0, 1.0],
    );
    let ball = renderer.upload_mesh(&MeshData::sphere(0.5, 32, 24));
    for (colour, at) in [
        ([1.0, 0.0, 0.0], Vec3::new(0.0, 0.0, -40.0)),
        // Above the red one and to its right, both by a little over a ball across.
        ([0.0, 1.0, 0.0], Vec3::new(1.4, 1.2, -40.0)),
        // Well to the side: in the camera's view, nowhere near the lens's.
        ([0.0, 0.0, 1.0], Vec3::new(-14.0, 0.0, -30.0)),
    ] {
        let material = renderer.create_material(MaterialDesc {
            template: MaterialTemplate::Unlit,
            base_color: [colour[0], colour[1], colour[2], 1.0],
            ..Default::default()
        });
        world.spawn_bundle((
            Transform::from_translation(at),
            MeshRenderer {
                mesh: ball,
                material,
            },
        ));
    }
    world
}

fn is_red(p: [u8; 4]) -> bool {
    p[0] > 120 && p[1] < 70 && p[2] < 70
}

fn is_green(p: [u8; 4]) -> bool {
    p[1] > 120 && p[0] < 70 && p[2] < 70
}

fn is_blue(p: [u8; 4]) -> bool {
    p[2] > 120 && p[0] < 70 && p[1] < 70
}

/// The pixels `test` keeps: how many, and their middle.
fn blob(image: &ImageData, test: impl Fn([u8; 4]) -> bool) -> (usize, f32, f32) {
    let (mut count, mut x_sum, mut y_sum) = (0usize, 0.0f32, 0.0f32);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            if test(image.pixel(x, y)) {
                count += 1;
                x_sum += x as f32;
                y_sum += y as f32;
            }
        }
    }
    let n = count.max(1) as f32;
    (count, x_sum / n, y_sum / n)
}

/// How far a pixel's middle is from the lens's, in pixels.
fn from_lens(x: u32, y: u32) -> f32 {
    let centre = (LENS.center.x * WIDTH as f32, LENS.center.y * HEIGHT as f32);
    ((x as f32 + 0.5 - centre.0).powi(2) + (y as f32 + 0.5 - centre.1).powi(2)).sqrt()
}

/// The pixels of `a` and `b` that differ, outside a ring `margin` pixels wider than the lens.
fn changed_outside(a: &ImageData, b: &ImageData, margin: f32) -> usize {
    let radius = LENS.radius * HEIGHT as f32;
    let mut changed = 0;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            if from_lens(x, y) > radius + margin && a.pixel(x, y) != b.pixel(x, y) {
                changed += 1;
            }
        }
    }
    changed
}

/// The lens shows the red ball large in its middle, the green one still above it and to its
/// right, and nothing outside it changes; taken away, the frame is the frame without one.
#[test]
fn a_lens_magnifies_the_middle_and_leaves_the_rest_alone() {
    let _gpu = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    assert!(renderer.has_scope_view());
    let mut world = range(&mut renderer);
    let plain = render(&mut renderer, &world);
    save(&plain, "scope_off.png");
    world.insert_resource(LENS);
    let scoped = render(&mut renderer, &world);
    save(&scoped, "scope_on.png");

    let (red_plain, ..) = blob(&plain, is_red);
    let (red, red_x, red_y) = blob(&scoped, is_red);
    let (green, green_x, green_y) = blob(&scoped, is_green);
    eprintln!("red {red_plain} pixels without the lens and {red} with it");
    assert!(red_plain > 0, "the red ball is in the camera's view");
    // The lens's diameter, 0.6 of the frame's height, shows a sixth of the camera's field of
    // view: four times as wide on screen, about sixteen times the pixels. Ask for six.
    assert!(
        red > red_plain * 6,
        "the lens magnifies: {red_plain} red pixels became {red}"
    );
    let (cx, cy) = (WIDTH as f32 * 0.5, HEIGHT as f32 * 0.5);
    assert!(
        (red_x - cx).abs() < 2.0 && (red_y - cy).abs() < 2.0,
        "what the camera looks at is in the lens's middle: ({red_x}, {red_y})"
    );
    assert!(green > 0, "the green ball is in the lens");
    assert!(
        green_x > red_x + 5.0 && green_y < red_y - 5.0,
        "the right way up and the right way round: green at ({green_x}, {green_y}), red at \
         ({red_x}, {red_y})"
    );
    // Where the green ball is drawn: (1.4, 1.2) / 40 of the lens's focal length out from its
    // middle, the lens's radius in pixels over the tangent of half its field of view. That
    // is four times as far as the camera has it (tan 30 / tan 5 times 0.6).
    let focal = LENS.radius * HEIGHT as f32 / (LENS.fov_degrees.to_radians() * 0.5).tan();
    // The pixels' middles, as the centroid counts whole pixels from their corners.
    let expected = (cx - 0.5 + focal * 1.4 / 40.0, cy - 0.5 - focal * 1.2 / 40.0);
    eprintln!("the green ball is at ({green_x}, {green_y}), expected {expected:?}");
    assert!(
        (green_x - expected.0).abs() < 1.5 && (green_y - expected.1).abs() < 1.5,
        "a sixth of the field of view over 0.6 of the height: ({green_x}, {green_y}), not          {expected:?}"
    );
    // Every red pixel is inside the lens: the camera's own small red ball is covered.
    let radius = LENS.radius * HEIGHT as f32;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            if is_red(scoped.pixel(x, y)) {
                assert!(
                    from_lens(x, y) <= radius + 1.0,
                    "red at ({x}, {y}), outside"
                );
            }
        }
    }
    // Outside the lens the frame is the frame, the blue ball with it.
    assert_eq!(changed_outside(&plain, &scoped, 1.5), 0);
    assert_eq!(blob(&plain, is_blue).0, blob(&scoped, is_blue).0);

    // Taken away, nothing of it is left.
    world.remove_resource::<ScopeView>();
    let after = render(&mut renderer, &world);
    assert!(
        plain.rgba8 == after.rgba8,
        "without a lens the frame is the frame it was"
    );
}

/// A soft edge blends the lens into the frame over its feather; the lens can be anywhere.
#[test]
fn a_feathered_lens_off_the_middle() {
    let _gpu = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = range(&mut renderer);
    // Grey everywhere the lens's view has nothing, so the edge has something to blend.
    world.insert_resource(ScopeView {
        center: Vec2::new(0.7, 0.4),
        radius: 0.2,
        feather: 0.5,
        ..LENS
    });
    let scoped = render(&mut renderer, &world);
    save(&scoped, "scope_feathered.png");
    // The red ball is in the lens's middle, wherever the lens is (and the camera's own small
    // one is where it was, in the frame's middle).
    let centre = (0.7 * WIDTH as f32, 0.4 * HEIGHT as f32);
    let (red, ..) = blob(&scoped, is_red);
    let in_lens = |x: u32, y: u32| {
        ((x as f32 + 0.5 - centre.0).powi(2) + (y as f32 + 0.5 - centre.1).powi(2)).sqrt()
            < 0.2 * HEIGHT as f32
    };
    let (mut count, mut x_sum, mut y_sum) = (0, 0.0, 0.0);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            if in_lens(x, y) && is_red(scoped.pixel(x, y)) {
                count += 1;
                x_sum += x as f32;
                y_sum += y as f32;
            }
        }
    }
    assert!(
        red > count && count > 0,
        "a red ball in the lens and one outside it"
    );
    let (red_x, red_y) = (x_sum / count as f32, y_sum / count as f32);
    assert!(
        (red_x - centre.0).abs() < 2.0 && (red_y - centre.1).abs() < 2.0,
        "({red_x}, {red_y}) is the lens's middle {centre:?}"
    );
    // Faded at the rim: the red ball is the inner half of the lens, which is the part the
    // feather leaves whole, so a red pixel there is full red; past the rim there is none.
    let radius = 0.2 * HEIGHT as f32;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let d =
                ((x as f32 + 0.5 - centre.0).powi(2) + (y as f32 + 0.5 - centre.1).powi(2)).sqrt();
            let p = scoped.pixel(x, y);
            if d > radius + 1.0 && d < radius + 10.0 {
                assert!(!is_red(p), "red past the rim at ({x}, {y})");
            }
        }
    }
}

/// Terrain is in the lens: a hill far down the view, under a red sky.
#[test]
fn the_lens_shows_the_terrain() {
    let _gpu = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = World::new();
    // Looking a little down across flat ground at 10 m, 512 m across round the origin, from
    // 2 m above it.
    camera(
        &mut world,
        Transform::from_xyz(0.0, 12.0, 200.0)
            .looking_to(Vec3::new(0.0, -2.0, -100.0).normalize(), Vec3::Y),
        [1.0, 0.0, 0.0, 1.0],
    );
    let asset = TerrainAsset::from_heights((4, 4), vec![TerrainLayer::new("ground")], |_, _| 6553);
    let terrain = renderer.create_terrain(&TerrainDesc {
        tiles: asset.manifest.tiles,
        world_size: 512.0,
        height_scale: 100.0,
        layers: vec![TerrainLayerLook {
            albedo: [0.6, 0.6, 0.6],
            roughness: 0.9,
            ..Default::default()
        }],
        height_blend: 0.2,
        macro_variation: 0.0,
        far_scale: 0.0,
        specular: 1.0,
        detail: 2.0,
        slots: 64,
    });
    for (x, z) in asset.manifest.tile_coords() {
        assert!(renderer.upload_terrain_tile(terrain, x, z, asset.tile(x, z)));
    }
    world.spawn_bundle((Transform::default(), TerrainRenderer { terrain }));
    let plain = render(&mut renderer, &world);
    world.insert_resource(LENS);
    let scoped = render(&mut renderer, &world);
    save(&plain, "scope_terrain_off.png");
    save(&scoped, "scope_terrain_on.png");
    let ground = |p: [u8; 4]| !(p[0] > 120 && p[1] < 40 && p[2] < 40);
    // The camera looks at the ground a hundred metres off: its middle is ground, and so is
    // the lens's, whose view is of the same spot.
    let (cx, cy) = (WIDTH / 2, HEIGHT / 2);
    assert!(ground(plain.pixel(cx, cy)), "{:?}", plain.pixel(cx, cy));
    assert!(ground(scoped.pixel(cx, cy)), "{:?}", scoped.pixel(cx, cy));
    // The lens holds ground below its middle and sky above the horizon, and the horizon is
    // further from the lens's middle than from the frame's: six times as far.
    let horizon = |image: &ImageData, x: u32| {
        (0..HEIGHT)
            .find(|&y| ground(image.pixel(x, y)))
            .unwrap_or(HEIGHT)
    };
    let plain_horizon = horizon(&plain, cx) as f32;
    let lens_horizon = horizon(&scoped, cx) as f32;
    eprintln!("the horizon is at row {plain_horizon} without the lens, {lens_horizon} in it");
    assert!(
        lens_horizon < plain_horizon,
        "the lens magnifies the rise to the horizon"
    );
    let ground_in_lens = (0..HEIGHT)
        .filter(|&y| from_lens(cx, y) < LENS.radius * HEIGHT as f32 - 1.0)
        .filter(|&y| ground(scoped.pixel(cx, y)))
        .count();
    assert!(
        ground_in_lens > 10,
        "the terrain fills the lens below the horizon"
    );
}

/// The Downlevel tier draws no lens: asked for one, it draws the frame it drew.
#[test]
fn downlevel_draws_no_lens() {
    let _gpu = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Downlevel) else {
        return;
    };
    assert!(!renderer.has_scope_view());
    let mut world = range(&mut renderer);
    let plain = render(&mut renderer, &world);
    world.insert_resource(LENS);
    let scoped = render(&mut renderer, &world);
    assert!(plain.rgba8 == scoped.rgba8, "no lens below the Full tier");
}

/// What belongs to the camera's eye and not its picture -- the lamps in its clusters, the fog
/// in its froxels -- lights the lens as it lights the frame: a lamp on a wall in fog, the
/// spot at the lens's middle the colour it is at the frame's.
#[test]
fn a_lamp_and_the_fog_light_the_lens_as_they_light_the_frame() {
    let _gpu = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = World::new();
    camera(
        &mut world,
        Transform::from_xyz(0.0, 0.0, 0.0).looking_to(Vec3::NEG_Z, Vec3::Y),
        [0.0, 0.0, 0.0, 1.0],
    );
    let wall = renderer.upload_mesh(&MeshData::cube(1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, -30.0).with_scale(Vec3::new(80.0, 80.0, 0.5)),
        MeshRenderer {
            mesh: wall,
            material: grey,
        },
    ));
    // A lamp a metre off the wall, a little right of the middle: a pool of light the lens
    // and the frame both see.
    world.spawn_bundle((
        Transform::from_xyz(0.6, 0.0, -28.5),
        ackee_render::PointLight {
            color: [1.0, 0.6, 0.2],
            intensity: 20000.0,
            range: 4.0,
            ..Default::default()
        },
    ));
    renderer.set_fog(ackee_render::fog::FogSettings {
        density: 0.02,
        falloff: 0.0,
        albedo: [0.3, 0.3, 0.3],
        ..Default::default()
    });
    for _ in 0..24 {
        render(&mut renderer, &world);
    }
    let plain = render(&mut renderer, &world);
    world.insert_resource(LENS);
    for _ in 0..4 {
        render(&mut renderer, &world);
    }
    let scoped = render(&mut renderer, &world);
    save(&plain, "scope_lamp_off.png");
    save(&scoped, "scope_lamp_on.png");
    let rgb = |image: &ImageData, x: u32, y: u32| {
        let p = image.pixel(x, y);
        [p[0] as f32, p[1] as f32, p[2] as f32]
    };
    // Points on the wall: the frame's pixel and the lens's for each, the lens's as far again
    // from the middle as the lens magnifies.
    let magnified = (LENS.radius * HEIGHT as f32 / (LENS.fov_degrees.to_radians() * 0.5).tan())
        / (HEIGHT as f32 * 0.5 / (FOV.to_radians() * 0.5).tan());
    let (cx, cy) = (WIDTH as f32 * 0.5, HEIGHT as f32 * 0.5);
    for (dx, dy) in [
        (0.0f32, 0.0f32),
        (2.0, 0.0),
        (5.0, 1.0),
        (-4.0, -3.0),
        (1.0, 6.0),
    ] {
        let frame = rgb(&plain, (cx + dx) as u32, (cy + dy) as u32);
        let (lx, ly) = (cx + dx * magnified, cy + dy * magnified);
        let lens = rgb(&scoped, lx as u32, ly as u32);
        eprintln!("({dx}, {dy}): the frame {frame:?}, the lens {lens:?}");
        for c in 0..3 {
            assert!(
                (frame[c] - lens[c]).abs() <= 6.0 + frame[c] * 0.06,
                "({dx}, {dy}) is {frame:?} in the frame and {lens:?} in the lens"
            );
        }
    }
    // And the lamp is in the lens at all: its pool is warmer than the wall away from it.
    let pool = rgb(&scoped, cx as u32 + 8, cy as u32);
    let away = rgb(&scoped, cx as u32, (cy + 40.0) as u32);
    assert!(
        pool[0] > away[0] + 10.0,
        "the lamp's pool {pool:?}, the wall {away:?}"
    );
}
