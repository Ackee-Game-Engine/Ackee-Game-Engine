//! Sky assets on the GPU (Phase 50): a 4K backdrop against the sky it was cooked from, the
//! Downlevel tier's smaller one, the run-time turn and tint, blends mixed on the GPU, the
//! projected ground and its shadows, an image under the computed sky, and the night's
//! catalogue stars and moon phase.
//!
//! Every sky here is cooked from a function, so a check knows exactly what each direction
//! should show. Frames are drawn with no tonemapping and an exposure of one, so a pixel is the
//! radiance there in sRGB. Skips (passes with a message) when no GPU adapter is available,
//! unless `ACKEE_REQUIRE_GPU=1` is set.

use std::sync::Arc;

use ackee_asset::sky::{CookedSky, GroundShape, SkyAsset, SkyGround, SkySource, cook_with};
use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Mat3, Quat, Vec3};
use ackee_ecs::World;
use ackee_render::atmosphere::{AtmosphereSettings, NightSkyFrame};
use ackee_render::{
    Camera, DirectionalLight, Exposure, MaterialDesc, MeshRenderer, PostSettings, RenderError,
    Renderer, Tier,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless(tier: Tier, width: u32, height: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(width, height)) {
        Ok(mut renderer) => {
            if let Err(message) = renderer.set_tier(tier) {
                eprintln!("skipping: {message}");
                return None;
            }
            // No tonemapping and no bloom, so a pixel is the linear radiance there.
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
    renderer.render_world(world).expect("the frame renders");
    renderer.read_pixels().expect("the frame reads back")
}

/// A pixel's linear value, channel by channel.
fn linear(image: &ImageData, x: u32, y: u32) -> Vec3 {
    let p = image.pixel(x, y);
    let decode = |c: u8| {
        let c = f32::from(c) / 255.0;
        match c <= 0.04045 {
            true => c / 12.92,
            false => ((c + 0.055) / 1.055).powf(2.4),
        }
    };
    Vec3::new(decode(p[0]), decode(p[1]), decode(p[2]))
}

/// A camera at `eye` looking along `forward`, and the direction through each pixel's centre.
struct View {
    eye: Vec3,
    rotation: Quat,
    fov_y: f32,
    size: (u32, u32),
}

impl View {
    fn new(eye: Vec3, forward: Vec3, up: Vec3, fov_degrees: f32, size: (u32, u32)) -> Self {
        Self {
            eye,
            rotation: Transform::from_translation(eye)
                .looking_to(forward, up)
                .rotation,
            fov_y: fov_degrees.to_radians(),
            size,
        }
    }

    fn world(&self) -> World {
        let mut world = World::new();
        world.spawn_bundle((
            Transform {
                translation: self.eye,
                rotation: self.rotation,
                ..Default::default()
            },
            Camera {
                fov_y_radians: self.fov_y,
                near: 0.05,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world
    }

    /// The world direction through the centre of pixel (x, y).
    fn direction(&self, x: u32, y: u32) -> Vec3 {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let half = (self.fov_y * 0.5).tan();
        let ndc_x = (x as f32 + 0.5) / w * 2.0 - 1.0;
        let ndc_y = 1.0 - (y as f32 + 0.5) / h * 2.0;
        let camera = Vec3::new(ndc_x * half * w / h, ndc_y * half, -1.0).normalize();
        (self.rotation * camera).normalize()
    }
}

/// A sky asset of the sizes a test wants, cooked from `f`.
fn cooked(
    f: impl Fn(Vec3) -> Vec3 + Send + Sync + 'static,
    backdrop: u32,
    compress: bool,
    adjust: impl FnOnce(&mut SkyAsset),
) -> CookedSky {
    let mut asset = SkyAsset {
        image: ackee_asset::sky::SkyImage::Equirectangular("function".into()),
        backdrop_size: backdrop,
        specular_size: 16,
        specular_mips: 4,
        samples: 16,
        ..Default::default()
    };
    adjust(&mut asset);
    cook_with(&asset, &SkySource::Function(Arc::new(f)), compress)
}

/// Bright stripes a few texels of a 4096 face apart, across the view towards -Z, over a
/// gentle gradient: detail a 1024 face cannot hold.
fn stripes(d: Vec3) -> Vec3 {
    // A period of eight texels of a 4096 face at its centre, where a texel is 2/4096 radians:
    // fine enough that a 1024 face cannot hold it, coarse enough that bilinear filtering of
    // the 4096 one keeps nineteen twentieths of its contrast.
    let k = std::f32::consts::TAU / (8.0 * 2.0 / 4096.0);
    let longitude = d.x.atan2(-d.z);
    let wave = 0.5 + 0.5 * (longitude * k).sin();
    Vec3::new(
        0.15 + 0.7 * wave,
        0.2 + 0.6 * wave,
        0.25 + 0.5 * (d.y * 0.5 + 0.5),
    )
}

/// The mean and worst difference between a frame and `f` along each pixel's direction.
fn against(image: &ImageData, view: &View, f: impl Fn(Vec3) -> Vec3) -> (f32, f32) {
    let mut total = 0.0;
    let mut worst = 0.0f32;
    for y in 0..view.size.1 {
        for x in 0..view.size.0 {
            let error = (linear(image, x, y) - f(view.direction(x, y)))
                .abs()
                .max_element();
            total += error;
            worst = worst.max(error);
        }
    }
    (total / (view.size.0 * view.size.1) as f32, worst)
}

#[test]
fn a_4k_backdrop_matches_the_sky_it_was_cooked_from() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 192, 192) else {
        return;
    };
    // A pixel narrower than a texel of the 4096 face, so the frame resolves every stripe.
    let view = View::new(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y, 4.5, (192, 192));
    let world = view.world();
    let sky = cooked(stripes, 4096, true, |_| {});
    let backdrop = sky.backdrop.as_ref().unwrap();
    assert_eq!(backdrop.encoding(), ackee_asset::TextureEncoding::Bc6h);
    renderer.set_sky(Some(&sky));
    assert_eq!(renderer.sky_backdrop_size(), Some(4096));
    let frame = render(&mut renderer, &world);
    let (mean, worst) = against(&frame, &view, stripes);
    assert!(
        mean < 0.02 && worst < 0.08,
        "the 4K backdrop is {mean} from the sky on average, {worst} at worst"
    );
    // The same sky at 1024 cannot draw the stripes: what the test measures is the resolution.
    let small = cooked(stripes, 1024, true, |_| {});
    renderer.set_sky(Some(&small));
    let (mean_1k, _) = against(&render(&mut renderer, &world), &view, stripes);
    assert!(
        mean_1k > mean * 2.5 && mean_1k > 0.035,
        "a 1024 backdrop should miss the stripes: {mean_1k} against {mean}"
    );
}

#[test]
fn the_downlevel_tier_draws_a_large_sky_from_a_smaller_mip() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Downlevel, 64, 64) else {
        return;
    };
    let sky = cooked(stripes, 2048, true, |_| {});
    renderer.set_sky(Some(&sky));
    assert_eq!(
        renderer.sky_backdrop_size(),
        Some(ackee_render::DOWNLEVEL_MAX_BACKDROP_SIZE),
        "the Downlevel tier takes the cooked mip it allows"
    );
    // It draws: looking up, the gradient's top, the stripes averaged away.
    let view = View::new(Vec3::ZERO, Vec3::Y, Vec3::Z, 30.0, (64, 64));
    let frame = render(&mut renderer, &view.world());
    let up = linear(&frame, 32, 32);
    assert!((up.z - 0.75).abs() < 0.05, "{up}");
}

#[test]
fn a_sky_turned_at_run_time_is_the_sky_cooked_turned() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 96, 64) else {
        return;
    };
    let gradient = |d: Vec3| {
        Vec3::new(
            0.3 + 0.5 * d.x.max(0.0),
            0.3 + 0.3 * (d.y * 0.5 + 0.5),
            0.3 + 0.5 * (-d.z).max(0.0),
        )
    };
    let view = View::new(
        Vec3::ZERO,
        Vec3::new(1.0, 0.1, -0.4),
        Vec3::Y,
        70.0,
        (96, 64),
    );
    let world = view.world();
    let cooked_turned = cooked(gradient, 256, false, |a| a.rotation = 90.0);
    renderer.set_sky(Some(&cooked_turned));
    let baked = render(&mut renderer, &world);
    let plain = cooked(gradient, 256, false, |a| a.rotation = 0.001);
    renderer.set_sky(Some(&plain));
    renderer.set_environment_rotation(90.0);
    let turned = render(&mut renderer, &world);
    let mut worst = 0.0f32;
    for y in 0..64 {
        for x in 0..96 {
            worst = worst.max(
                (linear(&baked, x, y) - linear(&turned, x, y))
                    .abs()
                    .max_element(),
            );
        }
    }
    assert!(
        worst < 0.03,
        "the run-time turn is {worst} from the cooked one"
    );
    // And it did turn: unturned, the frame is another.
    renderer.set_environment_rotation(0.0);
    let unturned = render(&mut renderer, &world);
    assert!((linear(&unturned, 48, 32) - linear(&turned, 48, 32)).length() > 0.05);
}

/// A white floor under the sky, seen from above, and the sky behind it.
fn floor_world(renderer: &mut Renderer, view: &View) -> World {
    let mut world = view.world();
    let floor = renderer.upload_mesh(&MeshData::plane(400.0, 1.0));
    let white = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.8, 0.8, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: white,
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
    world
}

#[test]
fn the_tint_is_the_renderers_on_the_sky_and_the_light() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 64, 64) else {
        return;
    };
    let tint = Vec3::new(1.0, 0.6, 0.3);
    let sky = |d: Vec3| Vec3::splat(0.4 + 0.4 * d.y.max(0.0));
    // The floor fills the bottom half, the sky the top.
    let view = View::new(
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::new(0.0, -0.05, -1.0),
        Vec3::Y,
        60.0,
        (64, 64),
    );
    let world = floor_world(&mut renderer, &view);
    let drawn = cooked(sky, 64, false, |a| {
        a.rotation = 0.001;
        a.tint = tint.to_array();
    });
    assert_eq!(drawn.tint, tint.to_array());
    renderer.set_sky(Some(&drawn));
    let tinted = render(&mut renderer, &world);
    let baked = cooked(move |d| sky(d) * tint, 64, false, |a| a.rotation = 0.001);
    renderer.set_sky(Some(&baked));
    let reference = render(&mut renderer, &world);
    for (x, y) in [(32, 10), (32, 54), (10, 50)] {
        let (a, b) = (linear(&tinted, x, y), linear(&reference, x, y));
        assert!(
            (a - b).abs().max_element() < 0.02,
            "({x}, {y}): tinted by the renderer {a}, baked {b}"
        );
    }
    // The floor really is tinted: warmer than it is blue.
    let floor = linear(&tinted, 32, 54);
    assert!(floor.x > floor.z * 2.0, "{floor}");
}

#[test]
fn a_blend_mixes_two_skies_on_the_gpu_and_repeats_to_the_byte() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 64, 64) else {
        return;
    };
    let red = cooked(
        |_| Vec3::new(0.8, 0.1, 0.1),
        32,
        false,
        |a| a.rotation = 0.001,
    );
    let blue = cooked(
        |_| Vec3::new(0.1, 0.1, 0.8),
        32,
        false,
        |a| a.rotation = 0.001,
    );
    let view = View::new(
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::new(0.0, -0.05, -1.0),
        Vec3::Y,
        60.0,
        (64, 64),
    );
    let world = floor_world(&mut renderer, &view);
    renderer.set_sky(Some(&red));
    let from = render(&mut renderer, &world);
    renderer.set_sky(Some(&blue));
    let to = render(&mut renderer, &world);

    renderer.set_sky(Some(&red));
    renderer.blend_sky_to(Some(&blue));
    assert!(renderer.sky_blending());
    let at = |renderer: &mut Renderer, t: f32| {
        renderer.set_sky_blend(t);
        render(renderer, &world)
    };
    let start = at(&mut renderer, 0.0);
    let middle = at(&mut renderer, 0.5);
    let end = at(&mut renderer, 1.0);
    for (x, y, what) in [(32, 10, "sky"), (32, 54, "floor")] {
        let (a, b) = (linear(&from, x, y), linear(&to, x, y));
        assert!(
            (linear(&start, x, y) - a).abs().max_element() < 0.01,
            "{what} at 0"
        );
        assert!(
            (linear(&end, x, y) - b).abs().max_element() < 0.01,
            "{what} at 1"
        );
        let half = linear(&middle, x, y);
        assert!(
            (half - (a + b) * 0.5).abs().max_element() < 0.02,
            "{what} half way: {half} between {a} and {b}"
        );
    }
    // The same weights draw the same bytes, every time.
    assert_eq!(at(&mut renderer, 0.5).rgba8, middle.rgba8);
    assert_eq!(at(&mut renderer, 0.25).rgba8, at(&mut renderer, 0.25).rgba8);
    // Ended, it is the sky it went to, with nothing uploaded again.
    renderer.end_sky_blend(true);
    assert!(!renderer.sky_blending());
    let ended = render(&mut renderer, &world);
    assert_eq!(
        ended.rgba8, to.rgba8,
        "the blend's end is the sky it went to"
    );
    // A blend turned back keeps the sky it came from.
    renderer.blend_sky_to(Some(&red));
    renderer.set_sky_blend(0.3);
    let _ = render(&mut renderer, &world);
    renderer.end_sky_blend(false);
    assert_eq!(render(&mut renderer, &world).rgba8, to.rgba8);
}

/// A sky whose structure is all in elevation: rings round the horizon, which a projection that
/// bends directions would move.
fn rings(d: Vec3) -> Vec3 {
    let elevation = d.y.clamp(-1.0, 1.0).asin().to_degrees();
    let band = 0.5 + 0.5 * (elevation * 0.8).sin();
    match d.y >= 0.0 {
        true => Vec3::new(0.3 + 0.5 * band, 0.4 + 0.4 * band, 0.7),
        false => Vec3::new(0.25 + 0.3 * band, 0.2 + 0.2 * band, 0.1),
    }
}

fn grounded(ground: SkyGround) -> CookedSky {
    cooked(rings, 512, false, |a| {
        a.rotation = 0.001;
        a.ground = Some(ground);
    })
}

#[test]
fn a_camera_at_the_capture_point_sees_the_image_undistorted() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 96, 96) else {
        return;
    };
    let ground = SkyGround {
        capture_height: 1.7,
        radius: 120.0,
        ..Default::default()
    };
    let at_infinity = cooked(rings, 512, false, |a| a.rotation = 0.001);
    let compare = |renderer: &mut Renderer, view: &View, rows: std::ops::Range<u32>| {
        let world = view.world();
        renderer.set_sky(Some(&at_infinity));
        let plain = render(renderer, &world);
        renderer.set_sky(Some(&grounded(ground)));
        let projected = render(renderer, &world);
        let mut worst = 0.0f32;
        for y in rows {
            for x in 0..96 {
                worst = worst.max(
                    (linear(&plain, x, y) - linear(&projected, x, y))
                        .abs()
                        .max_element(),
                );
            }
        }
        worst
    };
    // From the capture point itself, every direction is the image's own.
    let level = View::new(
        Vec3::new(0.0, 1.7, 0.0),
        Vec3::new(0.3, -0.2, -1.0),
        Vec3::Y,
        80.0,
        (96, 96),
    );
    let worst = compare(&mut renderer, &level, 0..96);
    assert!(
        worst < 0.02,
        "from the capture point the image moved by {worst}"
    );
    // Anywhere at the capture height, the horizon stays where the photograph had it...
    let aside = View::new(
        Vec3::new(25.0, 1.7, 10.0),
        Vec3::NEG_Z,
        Vec3::Y,
        40.0,
        (96, 96),
    );
    let horizon = compare(&mut renderer, &aside, 46..50);
    assert!(horizon < 0.03, "the horizon moved by {horizon}");
    // ...while the ground under a camera that has walked away comes towards it.
    let below = compare(&mut renderer, &aside, 80..96);
    assert!(
        below > 0.05,
        "the projected ground should differ off the capture point: {below}"
    );
}

/// A sphere standing on the projected ground in a low sun, seen from straight above its
/// shadow: the frame, and the pixel at the shadow's centre against one beside it.
fn shadow_frame(renderer: &mut Renderer, shadows: f32) -> (Vec3, Vec3) {
    let to_sun = Vec3::new(1.0, 0.7, 0.0).normalize();
    // Where the sphere's shadow falls: its centre, a metre up, along the sun to the ground.
    let centre = Vec3::new(0.0, 1.0, 0.0) - to_sun * (1.0 / to_sun.y);
    let view = View::new(
        centre + Vec3::Y * 6.0,
        Vec3::NEG_Y,
        Vec3::NEG_Z,
        60.0,
        (128, 128),
    );
    let mut world = view.world();
    let sphere = renderer.upload_mesh(&MeshData::sphere(1.0, 32, 16));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0),
        MeshRenderer {
            mesh: sphere,
            material: grey,
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(-to_sun, Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 5.0,
            ambient: [0.0; 3],
            shadows: true,
            sun: true,
            ..Default::default()
        },
    ));
    // A dim sky over a lighter ground, both even, so every lit pixel of the ground is alike.
    let sky = cooked(
        |d: Vec3| match d.y >= 0.0 {
            true => Vec3::splat(0.2),
            false => Vec3::splat(0.3),
        },
        256,
        false,
        |a| {
            a.rotation = 0.001;
            a.ground = Some(SkyGround {
                shape: GroundShape::Dome,
                radius: 100.0,
                capture_height: 1.7,
                shadows,
                ..Default::default()
            });
        },
    );
    renderer.set_sky(Some(&sky));
    let frame = render(renderer, &world);
    // Two metres across the shadow is open ground: the sun is along +X, the shadow lies along
    // it, and screen y runs along +Z.
    let beside = (2.0 / (6.0 * 30f32.to_radians().tan()) * 64.0) as u32;
    (linear(&frame, 64, 64), linear(&frame, 64, 64 + beside))
}

#[test]
fn a_sphere_on_the_ground_shadows_the_backdrop() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 128, 128) else {
        return;
    };
    let (shadowed, open) = shadow_frame(&mut renderer, 1.0);
    assert!(
        shadowed.x < open.x * 0.5,
        "the sphere's shadow on the projected ground: {shadowed} against {open}"
    );
    assert!(open.x > 0.2, "the open ground is the image's: {open}");
    // Without shadows asked for, the ground is the image there too.
    let (unshadowed, open) = shadow_frame(&mut renderer, 0.0);
    assert!(
        (unshadowed - open).abs().max_element() < 0.01,
        "{unshadowed} {open}"
    );

    // The Downlevel tier projects the ground and draws no shadow on it.
    let Some(mut downlevel) = headless(Tier::Downlevel, 128, 128) else {
        return;
    };
    let (shadowed, open) = shadow_frame(&mut downlevel, 1.0);
    assert!(
        (shadowed - open).abs().max_element() < 0.01,
        "no shadows on the Downlevel tier: {shadowed} {open}"
    );
}

#[test]
fn an_image_shows_under_the_computed_sky_by_its_weight() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 64, 64) else {
        return;
    };
    let view = View::new(
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::new(0.0, -0.05, -1.0),
        Vec3::Y,
        60.0,
        (64, 64),
    );
    let world = floor_world(&mut renderer, &view);
    let image = cooked(
        |_| Vec3::new(0.7, 0.3, 0.1),
        32,
        false,
        |a| a.rotation = 0.001,
    );

    // The computed sky alone, with an image beside it at weight 0, is the computed sky alone.
    renderer.set_atmosphere(Some(AtmosphereSettings::default()));
    renderer.set_sky(None);
    let air = render(&mut renderer, &world);
    renderer.set_sky(Some(&image));
    renderer.set_image_sky_weight(0.0);
    assert_eq!(
        render(&mut renderer, &world).rgba8,
        air.rgba8,
        "weight 0 changes nothing"
    );

    // The image alone.
    renderer.set_atmosphere(None);
    let alone = render(&mut renderer, &world);
    // Under a clear computed sky at weight 1, the image is what shows.
    renderer.set_atmosphere(Some(AtmosphereSettings::default()));
    renderer.set_image_sky_weight(1.0);
    let over = render(&mut renderer, &world);
    let (sky_over, sky_alone) = (linear(&over, 32, 10), linear(&alone, 32, 10));
    assert!(
        (sky_over - sky_alone).abs().max_element() < 0.01,
        "{sky_over} against {sky_alone}"
    );
    // And half way, the sky and the floor's light are half of each.
    renderer.set_image_sky_weight(0.5);
    let half = render(&mut renderer, &world);
    for (x, y, what) in [(32, 10, "sky"), (32, 54, "floor")] {
        let mixed = (linear(&air, x, y) + linear(&over, x, y)) * 0.5;
        let got = linear(&half, x, y);
        assert!(
            (got - mixed).abs().max_element() < 0.03,
            "{what}: {got} against {mixed}"
        );
    }
}

/// A night under the computed sky: the sun far below, and the night's frame as given.
fn night_world(view: &View, moon: Option<(Vec3, f32)>) -> World {
    let mut world = view.world();
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::Y, Vec3::Z),
        DirectionalLight {
            intensity: 1.0,
            ambient: [0.0; 3],
            shadows: false,
            sun: true,
            ..Default::default()
        },
    ));
    if let Some((direction, intensity)) = moon {
        world.spawn_bundle((
            Transform::default().looking_to(-direction, Vec3::Y),
            DirectionalLight {
                color: [1.0; 3],
                intensity,
                ambient: [0.0; 3],
                shadows: false,
                moon: true,
                ..Default::default()
            },
        ));
    }
    world
}

/// Polaris, J2000, brightened so one star stands out in an 8-bit frame.
fn polaris() -> ackee_scene::night::Star {
    ackee_scene::night::Star {
        right_ascension: ((2.0 + 31.0 / 60.0 + 49.09 / 3600.0) * 15f32).to_radians(),
        declination: (89.0 + 15.0 / 60.0 + 50.8 / 3600.0f32).to_radians(),
        magnitude: -3.0,
        colour_index: 0.6,
    }
}

/// The pixel the brightest light lands on.
fn brightest(image: &ImageData) -> (u32, u32) {
    let mut best = (0, 0, 0u32);
    for y in 0..image.height {
        for x in 0..image.width {
            let p = image.pixel(x, y);
            let sum = u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
            if sum > best.2 {
                best = (x, y, sum);
            }
        }
    }
    (best.0, best.1)
}

#[test]
fn a_catalogue_star_is_drawn_where_the_clock_puts_it() {
    use ackee_scene::night::{StarCatalogue, equatorial_to_world, night_sky_map, star_direction};
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 64, 64) else {
        return;
    };
    renderer.set_atmosphere(Some(AtmosphereSettings::default()));
    let star = polaris();
    let catalogue = StarCatalogue { stars: vec![star] };
    renderer.set_night_sky(Some(&night_sky_map(Some(&catalogue), false, 512)));
    let latitude = 50.0;
    for (date, time) in [(100, 21.0), (100, 23.5), (101, 3.0)] {
        let expected = star_direction(star.right_ascension, star.declination, latitude, date, time);
        renderer.set_night_sky_frame(NightSkyFrame {
            catalogue: true,
            to_equatorial: equatorial_to_world(latitude, date, time).inverse(),
            ..Default::default()
        });
        // A narrow lens on where the star should be, but not centred, so a frame that drew it
        // in the middle of the view regardless would fail.
        let aside = (expected + Vec3::new(0.0, 0.0, 0.01)).normalize();
        let view = View::new(Vec3::ZERO, aside, Vec3::Y, 4.0, (64, 64));
        let frame = render(&mut renderer, &night_world(&view, None));
        let (x, y) = brightest(&frame);
        let found = view.direction(x, y);
        let off = found.dot(expected).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            off < 0.2,
            "day {date} at {time}: the star is {off} degrees from the clock's"
        );
    }
    // The hashed field is gone where the catalogue is drawn: a frame away from the one star is
    // black.
    let away = View::new(
        Vec3::ZERO,
        Vec3::new(1.0, 0.3, 0.0),
        Vec3::Y,
        30.0,
        (64, 64),
    );
    let frame = render(&mut renderer, &night_world(&away, None));
    assert!(
        frame
            .rgba8
            .chunks(4)
            .all(|p| p[0] < 8 && p[1] < 8 && p[2] < 8)
    );
}

#[test]
fn the_milky_way_glows_along_the_galactic_plane() {
    use ackee_scene::night::{equatorial_to_world, equatorial_vector, night_sky_map};
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Downlevel, 32, 32) else {
        return;
    };
    renderer.set_atmosphere(Some(AtmosphereSettings::default()));
    renderer.set_night_sky(Some(&night_sky_map(None, true, 128)));
    let to_world = equatorial_to_world(30.0, 172, 0.0);
    renderer.set_night_sky_frame(NightSkyFrame {
        milky_way: 40.0,
        to_equatorial: to_world.inverse(),
        ..Default::default()
    });
    let centre = to_world * equatorial_vector(266.405f32.to_radians(), (-28.936f32).to_radians());
    let pole = to_world * equatorial_vector(192.859f32.to_radians(), 27.128f32.to_radians());
    let glow = |renderer: &mut Renderer, d: Vec3| {
        let view = View::new(Vec3::ZERO, d, Vec3::Y, 5.0, (32, 32));
        linear(&render(renderer, &night_world(&view, None)), 16, 16)
    };
    // Both have to be above the horizon to be seen; at midsummer midnight at 30 degrees north
    // the centre of the Galaxy is low in the south and its pole is up.
    assert!(centre.y > 0.05 && pole.y > 0.05, "{centre} {pole}");
    let (at_centre, at_pole) = (glow(&mut renderer, centre), glow(&mut renderer, pole));
    assert!(
        at_centre.y > at_pole.y * 3.0 + 0.01,
        "the band's middle {at_centre} against its pole {at_pole}"
    );
}

#[test]
fn the_moons_lit_fraction_is_the_dates() {
    use ackee_scene::night::{moon_lit_fraction, moon_lit_from};
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 96, 96) else {
        return;
    };
    // A large moon, so its disc is thousands of pixels.
    renderer.set_atmosphere(Some(AtmosphereSettings {
        moon_angular_diameter: 6.0,
        ..Default::default()
    }));
    let moon = Vec3::new(0.2, 0.6, -0.77).normalize();
    let sun = Vec3::new(-0.6, -0.4, -0.69).normalize();
    let view = View::new(Vec3::ZERO, moon, Vec3::Y, 8.0, (96, 96));
    for date in [3, 9, 12, 17, 22, 27] {
        let fraction = moon_lit_fraction(date, 0.0);
        renderer.set_night_sky_frame(NightSkyFrame {
            moon_phase: Some((moon_lit_from(sun, moon, date, 0.0), fraction)),
            ..Default::default()
        });
        let frame = render(&mut renderer, &night_world(&view, Some((moon, 0.05))));
        // The disc is every pixel within its radius; lit, those well above the night sky
        // round it, which the moon's own light scatters into a glow.
        let radius = 3f32.to_radians();
        let angle = |x, y| view.direction(x, y).dot(moon).clamp(-1.0, 1.0).acos();
        let mut glow = 0.0f32;
        for y in 0..96 {
            for x in 0..96 {
                if (radius * 1.1..radius * 1.3).contains(&angle(x, y)) {
                    glow = glow.max(linear(&frame, x, y).max_element());
                }
            }
        }
        let (mut disc, mut lit) = (0u32, 0u32);
        for y in 0..96 {
            for x in 0..96 {
                if angle(x, y) < radius * 0.97 {
                    disc += 1;
                    if linear(&frame, x, y).max_element() > (glow * 2.0).max(0.005) {
                        lit += 1;
                    }
                }
            }
        }
        let measured = lit as f32 / disc as f32;
        assert!(
            (measured - fraction).abs() < 0.06,
            "day {date}: {measured} of the disc lit, the date says {fraction}"
        );
    }
}

/// The night frame's turn really is a rotation of the equatorial frame.
#[test]
fn the_night_turn_is_a_rotation() {
    let m: Mat3 = ackee_scene::night::equatorial_to_world(50.0, 100, 22.0);
    let product = m * m.transpose();
    for (i, column) in [product.x_axis, product.y_axis, product.z_axis]
        .iter()
        .enumerate()
    {
        let identity = Mat3::IDENTITY.col(i);
        assert!(column.distance(identity) < 1e-4, "{product}");
    }
}

/// An unlit box room two metres across round the origin: each wall its own colour, and the
/// +X wall red on its -Z half and orange on its +Z half, so a mirrored capture is caught.
fn coloured_room(renderer: &mut Renderer, world: &mut World) {
    let plane = renderer.upload_mesh(&MeshData::plane(2.0, 1.0));
    let half = renderer.upload_mesh(&MeshData::plane(1.0, 1.0));
    let mut wall =
        |renderer: &mut Renderer, mesh, colour: [f32; 3], at: Vec3, facing: Vec3, scale: Vec3| {
            let material = renderer.create_material(MaterialDesc {
                template: ackee_render::MaterialTemplate::Unlit,
                base_color: [colour[0], colour[1], colour[2], 1.0],
                double_sided: true,
                ..Default::default()
            });
            // A plane faces +Y; turn it to face `facing`.
            let rotation = Quat::from_rotation_arc(Vec3::Y, facing);
            world.spawn_bundle((
                Transform {
                    translation: at,
                    rotation,
                    scale,
                },
                MeshRenderer { mesh, material },
            ));
        };
    let one = Vec3::ONE;
    wall(
        renderer,
        plane,
        [0.1, 0.9, 0.1],
        Vec3::new(-1.0, 0.0, 0.0),
        Vec3::X,
        one,
    );
    wall(
        renderer,
        plane,
        [0.1, 0.1, 0.9],
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::NEG_Y,
        one,
    );
    wall(
        renderer,
        plane,
        [0.9, 0.9, 0.1],
        Vec3::new(0.0, -1.0, 0.0),
        Vec3::Y,
        one,
    );
    wall(
        renderer,
        plane,
        [0.9, 0.1, 0.9],
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::NEG_Z,
        one,
    );
    wall(
        renderer,
        plane,
        [0.1, 0.9, 0.9],
        Vec3::new(0.0, 0.0, -1.0),
        Vec3::Z,
        one,
    );
    // The +X wall in two halves, each a metre wide and two high.
    // A plane is in XZ and turns to face -X with its x up: two high, a metre wide.
    let tall = Vec3::new(2.0, 1.0, 1.0);
    wall(
        renderer,
        half,
        [0.9, 0.1, 0.1],
        Vec3::new(1.0, 0.0, -0.5),
        Vec3::NEG_X,
        tall,
    );
    wall(
        renderer,
        half,
        [0.9, 0.5, 0.1],
        Vec3::new(1.0, 0.0, 0.5),
        Vec3::NEG_X,
        tall,
    );
}

#[test]
fn a_captured_cube_is_the_room_round_its_centre() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 64, 48) else {
        return;
    };
    let mut world = World::new();
    coloured_room(&mut renderer, &mut world);
    let cube = renderer
        .capture_cube(&world, Vec3::ZERO, 32)
        .expect("the probe captures");
    assert_eq!(cube.size, 32);
    // Every way out of the centre is the wall that way, in the light it was drawn in.
    for (direction, colour) in [
        (Vec3::NEG_X, [0.1, 0.9, 0.1]),
        (Vec3::Y, [0.1, 0.1, 0.9]),
        (Vec3::NEG_Y, [0.9, 0.9, 0.1]),
        (Vec3::Z, [0.9, 0.1, 0.9]),
        (Vec3::NEG_Z, [0.1, 0.9, 0.9]),
        (Vec3::new(1.0, 0.1, -0.5).normalize(), [0.9, 0.1, 0.1]),
        (Vec3::new(1.0, -0.1, 0.5).normalize(), [0.9, 0.5, 0.1]),
    ] {
        let got = cube.sample(direction);
        assert!(
            (got - Vec3::from(colour)).abs().max_element() < 0.02,
            "towards {direction}: {got}, the wall is {colour:?}"
        );
    }
    // And the +X face is what a camera at the centre looking along +X draws, mirrored as a
    // cube face is.
    renderer.resize(32, 32);
    let reference = Transform::from_translation(Vec3::ZERO).looking_to(Vec3::X, Vec3::Y);
    renderer
        .render_world_with_camera(
            &world,
            Some((
                reference,
                Camera {
                    fov_y_radians: std::f32::consts::FRAC_PI_2,
                    near: 0.05,
                    ..Default::default()
                },
            )),
        )
        .unwrap();
    let (width, _, pixels) = renderer.read_hdr_pixels().unwrap();
    for (x, y) in [(3, 16), (28, 16), (16, 4), (16, 28)] {
        let rendered = Vec3::from_slice(&pixels[(y * width + (width - 1 - x)) as usize][..3]);
        let captured = Vec3::from(cube.texels[(y * 32 + x) as usize]);
        assert!(
            (rendered - captured).abs().max_element() < 0.02,
            "({x}, {y}): rendered {rendered}, captured {captured}"
        );
    }
    // The frame size it had is put back.
    renderer.resize(64, 48);
    assert_eq!(render(&mut renderer, &world).width, 64);
}

/// A mirror floor under a blue sky, a probe's box over half of it, and a camera at `eye`
/// looking down at the floor.
fn mirror_world(renderer: &mut Renderer, eye: Vec3, probe: bool) -> World {
    let view = View::new(eye, Vec3::new(0.0, -1.0, -0.2), Vec3::NEG_Z, 40.0, (48, 48));
    let mut world = view.world();
    let floor = renderer.upload_mesh(&MeshData::plane(200.0, 1.0));
    let mirror = renderer.create_material(MaterialDesc {
        base_color: [1.0; 4],
        metallic: 1.0,
        roughness: 0.05,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: mirror,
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
    if probe {
        world.spawn_bundle((
            Transform::from_xyz(0.0, 2.0, 0.0),
            ackee_render::ReflectionProbe {
                half_extents: Vec3::new(5.0, 3.0, 5.0),
                blend: 0.5,
            },
        ));
    }
    world
}

#[test]
fn the_downlevel_tier_lights_a_room_from_its_captured_probe() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Downlevel, 48, 48) else {
        return;
    };
    let sky = cooked(
        |_| Vec3::new(0.1, 0.2, 0.9),
        16,
        false,
        |a| a.rotation = 0.001,
    );
    renderer.set_sky(Some(&sky));
    let inside = Vec3::new(0.0, 2.0, 1.0);
    // Without a captured cube, a probe on the Downlevel tier changes nothing.
    let bare_world = mirror_world(&mut renderer, inside, false);
    let bare = render(&mut renderer, &bare_world);
    let probed_world = mirror_world(&mut renderer, inside, true);
    let uncaptured = render(&mut renderer, &probed_world);
    assert_eq!(
        bare.rgba8, uncaptured.rgba8,
        "a probe with no captured cube is no change"
    );
    let sky_reflected = linear(&bare, 24, 24);
    assert!(
        sky_reflected.z > sky_reflected.x * 3.0,
        "the mirror shows the sky: {sky_reflected}"
    );

    // Given a red room's cube, a camera inside the box sees the room in the mirror...
    let world = mirror_world(&mut renderer, inside, true);
    let probe = world
        .query_ref::<(ackee_ecs::Entity, &ackee_render::ReflectionProbe)>()
        .next()
        .unwrap()
        .0;
    let room = ackee_asset::environment::Environment::from_fn(
        |_| Vec3::new(0.8, 0.15, 0.1),
        ackee_asset::environment::EnvironmentSettings {
            skybox_size: 4,
            specular_size: 16,
            specular_mips: 4,
            samples: 8,
        },
    );
    renderer.set_captured_probe(probe, Some(&room));
    let red = linear(&render(&mut renderer, &world), 24, 24);
    assert!(
        red.x > red.z * 3.0,
        "the captured room in the mirror: {red}"
    );
    // ...and one outside it sees the sky again.
    let outside = mirror_world(&mut renderer, Vec3::new(0.0, 2.0, 30.0), true);
    let entity = outside
        .query_ref::<(ackee_ecs::Entity, &ackee_render::ReflectionProbe)>()
        .next()
        .unwrap()
        .0;
    renderer.set_captured_probe(entity, Some(&room));
    let blue = linear(&render(&mut renderer, &outside), 24, 24);
    assert!(blue.z > blue.x * 3.0, "outside the box, the sky: {blue}");
}
