//! Volumetric clouds: the deck overhead, the shadow it throws, and what both are worth when
//! there is no cloud at all.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::ImageData;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::atmosphere::AtmosphereSettings;
use ackee_render::clouds::{CloudSettings, CloudsFrame};
use ackee_render::{
    CLOUD_SHADOW_SIZE, Camera, DebugView, DirectionalLight, Exposure, PostSettings, RenderError,
    Renderer, Tier,
};
use ackee_scene::Transform;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 96;

/// Tests in this file share one adapter, and two renderers on one adapter is two devices the
/// driver time-slices; the lock keeps their timings and their pipeline compilations apart.
fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(mut renderer) => {
            // No bloom and no tonemapping: a pixel is the linear radiance the sky put there,
            // which is what the sun-disc and flash checks below measure.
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

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

fn tiers(renderer: &Renderer) -> &'static [Tier] {
    match renderer.info().tier == Tier::Full {
        true => &[Tier::Full, Tier::Downlevel],
        false => &[Tier::Downlevel],
    }
}

/// The direction towards a sun `elevation` degrees up, in the -Z half of the sky.
fn sun_at(elevation_degrees: f32) -> Vec3 {
    let radians = elevation_degrees.to_radians();
    Vec3::new(0.0, radians.sin(), -radians.cos())
}

/// A camera looking `look` degrees up into a sky with a sun `elevation` degrees up in it, and
/// nothing else in the world, so that every pixel is sky and whatever is hanging in it.
///
/// The two angles are separate because a sun below the horizon is still a sky to look at: a
/// camera that followed the sun down would be pointing at the ground.
fn sky_world_looking(look: f32, elevation: f32) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 0.0).looking_to(sun_at(look), Vec3::Y),
        Camera {
            fov_y_radians: 50f32.to_radians(),
            far: 2000.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(-sun_at(elevation), Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 1.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world
}

/// The camera pointing straight at the sun, which is what the disc checks want.
fn sky_world(elevation: f32) -> World {
    sky_world_looking(elevation, elevation)
}

/// An overcast sky at `coverage`, with the wind still so that the deck is a function of the
/// tick alone.
fn overcast(coverage: f32) -> CloudsFrame {
    CloudsFrame {
        settings: CloudSettings::default(),
        coverage,
        precipitation: 0.0,
        wind: Vec3::ZERO,
        seconds: 0.0,
        flash: None,
        seed: 0xacee_c10d,
        tick: 600,
    }
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// The mean of a linear channel over the frame, undoing the sRGB the read-back is in.
fn mean_luminance(image: &ImageData) -> f64 {
    let mut total = 0.0;
    for pixel in image.rgba8.as_chunks::<4>().0 {
        for c in &pixel[..3] {
            let v = f64::from(*c) / 255.0;
            total += match v <= 0.04045 {
                true => v / 12.92,
                false => ((v + 0.055) / 1.055).powf(2.4),
            };
        }
    }
    total / (image.rgba8.len() / 4) as f64 / 3.0
}

/// A scene with no clouds renders the frame it always rendered.
///
/// The contract every weatherless scene rests on, and the one the whole feature is built to
/// keep: `None` touches nothing, a coverage of zero touches nothing, and a scene with no
/// procedural sky has no deck to hang whatever the weather says. Three ways of saying "off",
/// all of them byte for byte the same frame, on both tiers.
#[test]
fn switched_off_is_byte_for_byte_the_frame_before_it() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = sky_world(35.0);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        renderer.set_atmosphere(Some(AtmosphereSettings::default()));
        renderer.set_clouds(None);
        let plain = render(&mut renderer, &world);
        save(&plain, &format!("clouds_off_{tier:?}.png"));

        // Clouds, so that the comparison below is not comparing nothing with nothing.
        renderer.set_clouds(Some(overcast(0.7)));
        let cloudy = render(&mut renderer, &world);
        save(&cloudy, &format!("clouds_on_{tier:?}.png"));
        assert_ne!(
            plain.rgba8, cloudy.rgba8,
            "clouds should change the sky on {tier:?}",
        );

        renderer.set_clouds(None);
        assert_eq!(
            plain.rgba8,
            render(&mut renderer, &world).rgba8,
            "taking the clouds away should give the frame back exactly, on {tier:?}",
        );
        renderer.set_clouds(Some(overcast(0.0)));
        assert_eq!(
            plain.rgba8,
            render(&mut renderer, &world).rgba8,
            "a coverage of zero should be the feature off, on {tier:?}",
        );

        // And a scene with no procedural sky: a deck hangs in an atmosphere and reads its
        // table for the light on it, so without one there is nothing to hang.
        renderer.set_atmosphere(None);
        renderer.set_clouds(None);
        let skyless = render(&mut renderer, &world);
        renderer.set_clouds(Some(overcast(0.9)));
        assert_eq!(
            skyless.rgba8,
            render(&mut renderer, &world).rgba8,
            "clouds without an atmosphere should draw nothing, on {tier:?}",
        );
    }
}

/// One tick drawn twice is one frame twice.
///
/// Everything the deck is made of is a function of the tick: the noise volumes are a function
/// of their texels, the scroll is `seconds * wind` and the march's jitter is hashed from the
/// tick itself. The one thing that is not is the reprojection's history, and the answer to
/// that is in `clouds.rs`: a frame whose tick and camera have not moved is not marched again,
/// because the target already holds its answer.
#[test]
fn the_same_tick_draws_the_same_sky_twice() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = sky_world(40.0);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        renderer.set_atmosphere(Some(AtmosphereSettings::default()));
        // Run up to the tick rather than jumping to it, so the reprojection has a history to
        // have settled into and the two frames compared are in the same state.
        for tick in 600..=612 {
            renderer.set_clouds(Some(CloudsFrame {
                tick,
                seconds: tick as f32 / 60.0,
                wind: Vec3::new(6.0, 0.0, 0.0),
                ..overcast(0.6)
            }));
            renderer.render_world(&world).unwrap();
        }
        let first = renderer.read_pixels().unwrap();
        renderer.render_world(&world).unwrap();
        let second = renderer.read_pixels().unwrap();
        save(&first, &format!("clouds_repeat_{tier:?}.png"));
        assert_eq!(
            first.rgba8, second.rgba8,
            "one tick drawn twice should be one frame twice, on {tier:?}",
        );
    }
}

/// A covered sky hides the sun's disc.
///
/// The disc is added to the sky before the deck is composited over it, so a deck that lets a
/// hundredth of the light through leaves a hundredth of the disc: there is nothing in the
/// renderer that knows about "occluding the sun", and that is the point of compositing in that
/// order. Measured as the sun's own pixel against the sky a few degrees away from it.
#[test]
fn a_covered_sky_hides_the_sun() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // Straight at the sun, high enough that the frame is all sky.
    let world = sky_world(55.0);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        // A sun eight times its own width. The real one is half a degree, which at this lens
        // is one pixel and lands between two of them as often as on one; what is being
        // measured here is whether the deck takes the disc away, not whether a sub-pixel disc
        // resolves, so the disc is made big enough to be a disc.
        renderer.set_atmosphere(Some(AtmosphereSettings {
            sun_angular_diameter: 4.0,
            ..Default::default()
        }));
        let disc_and_sky = |renderer: &mut Renderer, clouds: Option<CloudsFrame>| {
            renderer.set_clouds(clouds);
            // Twice: the reprojection needs a history before the deck is at full strength.
            renderer.render_world(&world).unwrap();
            let image = render(renderer, &world);
            let linear = |image: &ImageData, x: u32, y: u32| {
                let pixel = image.pixel(x, y);
                let mut total = 0.0f64;
                for c in &pixel[..3] {
                    let v = f64::from(*c) / 255.0;
                    total += match v <= 0.04045 {
                        true => v / 12.92,
                        false => ((v + 0.055) / 1.055).powf(2.4),
                    };
                }
                total / 3.0
            };
            let disc = linear(&image, WIDTH / 2, HEIGHT / 2);
            // Six degrees off the disc at this lens: outside it, and near enough that the
            // deck's own forward scattering is much the same there.
            let around = linear(&image, WIDTH / 2 + 12, HEIGHT / 2);
            (disc, around, image)
        };
        let (clear_disc, clear_sky, clear_image) = disc_and_sky(&mut renderer, None);
        save(&clear_image, &format!("clouds_sun_clear_{tier:?}.png"));
        assert!(
            clear_disc > clear_sky * 1.5,
            "with no cloud the sun's pixel should be brighter than the sky around it, on \
             {tier:?}: {clear_disc} against {clear_sky}",
        );
        let (covered_disc, covered_sky, covered_image) =
            disc_and_sky(&mut renderer, Some(overcast(1.0)));
        save(&covered_image, &format!("clouds_sun_covered_{tier:?}.png"));
        assert!(
            covered_disc <= covered_sky * 1.05,
            "under full coverage the sun's pixel should not stand out from the deck around \
             it, on {tier:?}: {covered_disc} against {covered_sky}",
        );
    }
}

/// Full coverage shades nearly all of the ground.
///
/// The shadow map is the weather map's coverage integrated up the sun ray, and at a coverage
/// of one the threshold the noise has to clear is below almost all of it. "Covered" here is a
/// texel that has lost half the sun, which is a shadow a player would name as one.
#[test]
fn a_covered_sky_shades_the_ground() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = sky_world(50.0);
    renderer.set_atmosphere(Some(AtmosphereSettings::default()));
    renderer.set_clouds(Some(overcast(1.0)));
    renderer.render_world(&world).unwrap();
    let map = renderer.read_cloud_shadow();
    assert_eq!(map.len(), (CLOUD_SHADOW_SIZE * CLOUD_SHADOW_SIZE) as usize);
    let shaded = map.iter().filter(|&&t| t < 128).count();
    let fraction = shaded as f64 / map.len() as f64;
    assert!(
        fraction >= 0.9,
        "a fully covered sky should shade at least nine tenths of the map: {fraction:.3}",
    );

    // And a clear sky shades none of it.
    renderer.set_clouds(Some(overcast(0.0)));
    renderer.render_world(&world).unwrap();
    assert!(
        renderer.read_cloud_shadow().is_empty(),
        "a coverage of zero draws no map at all",
    );
}

/// Both tiers' shadow maps are the same map.
///
/// Not "close enough": the map is rendered by the same shader from the same field on both
/// tiers, so what is being checked is that nothing in the tier split has quietly changed the
/// field -- the coverage, the slab or the sun's way down through it. Five percent is the room
/// left for the two devices' own floating point, and the answer should be far inside it.
#[test]
fn both_tiers_agree_about_the_shadow_on_the_ground() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.info().tier != Tier::Full {
        eprintln!("skipping: one tier here, so there is nothing to compare");
        return;
    }
    let world = sky_world(38.0);
    let map_at = |renderer: &mut Renderer, tier: Tier| {
        renderer.set_tier(tier).unwrap();
        renderer.set_atmosphere(Some(AtmosphereSettings::default()));
        renderer.set_clouds(Some(overcast(0.55)));
        renderer.render_world(&world).unwrap();
        renderer.read_cloud_shadow()
    };
    let full = map_at(&mut renderer, Tier::Full);
    let downlevel = map_at(&mut renderer, Tier::Downlevel);
    assert_eq!(full.len(), downlevel.len());
    let difference: f64 = full
        .iter()
        .zip(&downlevel)
        .map(|(a, b)| f64::from(a.abs_diff(*b)))
        .sum::<f64>()
        / full.len() as f64
        / 255.0;
    assert!(
        difference < 0.05,
        "the two tiers' shadow maps should be the same map: mean difference {difference:.4}",
    );
}

/// A lightning flash lights the deck from inside.
///
/// The one light in the scene that is *in* the cloud rather than outside it, which is why it
/// is a point in the march rather than another directional term. Checked at night, where
/// nothing else is lighting the sky and the flash is the whole difference.
#[test]
fn a_flash_brightens_the_deck() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // The sun below the horizon and the camera up in the sky all the same: the deck is lit
    // by the last of the twilight and by nothing else.
    let world = sky_world_looking(35.0, -8.0);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        renderer.set_atmosphere(Some(AtmosphereSettings::default()));
        let under = |renderer: &mut Renderer, flash: Option<(Vec3, f32)>| {
            renderer.set_clouds(Some(CloudsFrame {
                flash,
                ..overcast(0.85)
            }));
            renderer.render_world(&world).unwrap();
            let image = render(renderer, &world);
            (mean_luminance(&image), image)
        };
        let (dark, dark_image) = under(&mut renderer, None);
        save(&dark_image, &format!("clouds_night_{tier:?}.png"));
        let (lit, lit_image) = under(
            &mut renderer,
            // In the middle of the deck, a little way in front of the camera.
            Some((Vec3::new(0.0, 2200.0, -600.0), 1.0)),
        );
        save(&lit_image, &format!("clouds_flash_{tier:?}.png"));
        assert!(
            lit > dark * 1.2,
            "a flash should light the deck from inside, on {tier:?}: {dark} -> {lit}",
        );
    }
}

/// The `CloudShadow` debug view draws the map, and says so when there is none.
#[test]
fn the_debug_view_shows_the_cloud_shadow() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = sky_world(45.0);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        renderer.set_atmosphere(Some(AtmosphereSettings::default()));
        renderer.set_debug_view(DebugView::CloudShadow);
        renderer.set_clouds(Some(overcast(0.6)));
        let shown = render(&mut renderer, &world);
        save(&shown, &format!("clouds_shadow_view_{tier:?}.png"));
        // The middle of the map is inside the square the view fits to the shorter side, and a
        // broken sky puts both sun and shadow in it.
        let grey = |image: &ImageData, x: u32, y: u32| image.pixel(x, y)[0];
        let mut lit = 0;
        let mut shaded = 0;
        for y in 0..HEIGHT {
            for x in (WIDTH / 4)..(3 * WIDTH / 4) {
                match grey(&shown, x, y) > 200 {
                    true => lit += 1,
                    false => shaded += 1,
                }
            }
        }
        assert!(
            lit > 0 && shaded > 0,
            "a broken sky should show both sun and shadow on {tier:?}: {lit} lit, {shaded} not",
        );

        renderer.set_clouds(None);
        let empty = render(&mut renderer, &world);
        save(&empty, &format!("clouds_shadow_view_none_{tier:?}.png"));
        let middle = empty.pixel(WIDTH / 2, HEIGHT / 2);
        assert!(
            middle[2] > middle[0] && middle[2] > middle[1],
            "with no deck the view should say so in deep blue, on {tier:?}: {middle:?}",
        );
        renderer.set_debug_view(DebugView::None);
    }
}

/// What the deck costs at 1080p, reported rather than asserted, with a frame of it to look at.
///
/// Run with `cargo test -p ackee_render --test clouds -- --ignored --nocapture clouds_cost`.
/// Ignored by default because a timing is about the machine it ran on and CI's is not the one
/// the budget in `docs/perf.md` is quoted for. `ACKEE_TEST_OUTPUT` saves the frames.
#[test]
#[ignore = "a measurement, not a check"]
fn clouds_cost_what_the_budget_says() {
    let _guard = gpu_lock();
    let Some(mut renderer) = pollster::block_on(Renderer::headless(1920, 1080)).ok() else {
        eprintln!("skipping: no adapter");
        return;
    };
    if renderer.info().tier != Tier::Full || !renderer.gpu_timing_supported() {
        eprintln!("skipping: the Full tier with timestamp queries is what is being measured");
        return;
    }
    renderer.set_atmosphere(Some(AtmosphereSettings::default()));
    // Three skies: a scattered one (where the march's strides through clear air pay), an
    // overcast one (where every ray hits cloud on its first step and the early-out pays), and
    // a clear one, which is the feature off and is here as the floor to measure against.
    for (name, coverage) in [("scattered", 0.45), ("overcast", 1.0), ("clear", 0.0)] {
        let world = sky_world_looking(30.0, 42.0);
        ackee_core::profile::set_enabled(true);
        ackee_core::profile::clear();
        for tick in 600..640u64 {
            ackee_core::profile::begin_frame(tick);
            renderer.set_clouds(Some(CloudsFrame {
                tick,
                seconds: tick as f32 / 60.0,
                wind: Vec3::new(8.0, 0.0, 2.0),
                ..overcast(coverage)
            }));
            renderer.render_world(&world).unwrap();
            ackee_core::profile::end_frame();
        }
        let frames = ackee_core::profile::frames();
        ackee_core::profile::set_enabled(false);
        save(
            &renderer.read_pixels().unwrap(),
            &format!("clouds_1080p_{name}.png"),
        );
        println!("{name} (coverage {coverage}):");
        let mut total = 0.0;
        for pass in ["GPU cloud shadow", "GPU clouds", "GPU atmosphere"] {
            let times: Vec<f64> = frames
                .iter()
                .flat_map(|f| f.scopes.iter())
                .filter(|s| s.thread == ackee_core::profile::GPU_THREAD && s.name == pass)
                .map(|s| s.duration.as_secs_f64() * 1000.0)
                .collect();
            let mean = times.iter().sum::<f64>() / times.len().max(1) as f64;
            let worst = times.iter().copied().fold(0.0, f64::max);
            if pass != "GPU atmosphere" {
                total += mean;
            }
            println!(
                "  {pass}: {} samples, mean {mean:.3} ms, worst {worst:.3} ms",
                times.len()
            );
        }
        println!("  clouds in all: {total:.3} ms");
    }
}
