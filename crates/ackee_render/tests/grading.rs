//! Tonemapping, colour grading and the film effects, on the GPU.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set.

use ackee_asset::lut::{LUT_SIZE, Lut};
use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, ColorGrading, DirectionalLight, Exposure, FilmEffects, MaterialDesc, MeshRenderer,
    PostSettings, RenderError, Renderer, Tonemapper,
};
use ackee_scene::Transform;

/// The GPU tests take turns.
fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A flat quad filling the frame, lit so its linear value before the curve is `value`.
fn card_world(renderer: &mut Renderer, color: [f32; 3]) -> World {
    let card = renderer.upload_mesh(&MeshData::plane(200.0, 1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [color[0], color[1], color[2], 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 10.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            fov_y_radians: 90f32.to_radians(),
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z),
        DirectionalLight {
            intensity: 1.0,
            color: [1.0; 3],
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: card,
            material,
        },
    ));
    world
}

fn plain_settings() -> PostSettings {
    PostSettings {
        bloom_intensity: 0.0,
        exposure: Exposure::Manual(1.0),
        ..Default::default()
    }
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

#[test]
fn the_default_grade_renders_exactly_as_before() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_post_settings(plain_settings());
    let world = card_world(&mut renderer, [0.5, 0.3, 0.8]);
    let before = render(&mut renderer, &world);

    // Setting the default grade explicitly, and setting an identity lookup table, must both
    // be the same frame as having said nothing at all.
    renderer.set_grading(ColorGrading::default());
    let same = render(&mut renderer, &world);
    assert_eq!(same.rgba8, before.rgba8, "the default grade moved a pixel");

    renderer.set_grading(ColorGrading {
        lut: Some(Lut::identity()),
        ..Default::default()
    });
    let identity = render(&mut renderer, &world);
    assert_eq!(
        identity.rgba8, before.rgba8,
        "an identity table is not a grade"
    );
}

#[test]
fn an_identity_table_round_trips_within_a_step() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_post_settings(plain_settings());
    // A table the sampler actually has to interpolate: the identity, but with the saturation
    // dial holding still so only the lookup can move anything.
    let world = card_world(&mut renderer, [0.42, 0.17, 0.73]);
    let before = render(&mut renderer, &world);

    renderer.set_grading(ColorGrading {
        // Not `Lut::identity()`, which the renderer recognises and skips: a table that is the
        // identity everywhere but one unreachable corner still goes through the sampler.
        lut: Some(nearly_identity()),
        ..Default::default()
    });
    let after = render(&mut renderer, &world);
    for (i, (a, b)) in before.rgba8.iter().zip(&after.rgba8).enumerate() {
        assert!(
            a.abs_diff(*b) <= 1,
            "byte {i} went {a} -> {b}: an identity lookup must round-trip within a step"
        );
    }
}

/// The identity table with one corner nudged, so the renderer does not recognise it and skip
/// the lookup. The corner is pure white at full blue, which the card never reaches.
fn nearly_identity() -> Lut {
    let mut lut = Lut::identity();
    let last = LUT_SIZE - 1;
    let corner = (last * LUT_SIZE + last) * LUT_SIZE + last;
    lut.entries[corner] = [0.99, 1.0, 1.0];
    lut
}

#[test]
fn a_table_grades_the_picture() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_post_settings(plain_settings());
    let world = card_world(&mut renderer, [0.8, 0.2, 0.2]);
    let before = render(&mut renderer, &world);
    assert!(
        before.pixel(32, 32)[0] > before.pixel(32, 32)[2],
        "the card starts red"
    );

    // A cube that swaps red and blue.
    let mut lut = Lut::identity();
    for entry in &mut lut.entries {
        entry.swap(0, 2);
    }
    renderer.set_grading(ColorGrading {
        lut: Some(lut),
        ..Default::default()
    });
    let after = render(&mut renderer, &world);
    let pixel = after.pixel(32, 32);
    assert!(
        pixel[2] > pixel[0],
        "and comes out blue after the swap: {pixel:?}"
    );
}

#[test]
fn every_tonemapper_renders_and_they_differ() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_post_settings(plain_settings());
    // Bright enough that the curves have something to disagree about.
    let world = card_world(&mut renderer, [1.0; 3]);
    let mut seen = Vec::new();
    for tonemapper in Tonemapper::ALL {
        renderer.set_grading(ColorGrading {
            tonemapper,
            ..Default::default()
        });
        let image = render(&mut renderer, &world);
        let value = image.pixel(32, 32)[0];
        assert!(value > 0, "{tonemapper:?} rendered black");
        seen.push((tonemapper, value));
    }
    // ACES and AgX are different curves; they must not come out at the same byte.
    let aces = seen[0].1;
    assert!(
        seen[1..].iter().any(|(_, v)| *v != aces),
        "every curve gave the same picture: {seen:?}"
    );
}

#[test]
fn the_film_effects_darken_the_corners_and_move_the_channels() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_post_settings(plain_settings());
    let world = card_world(&mut renderer, [0.6; 3]);
    let before = render(&mut renderer, &world);
    let (centre_before, corner_before) = (before.pixel(32, 32)[0], before.pixel(2, 2)[0]);
    assert!(
        centre_before.abs_diff(corner_before) <= 2,
        "the card is flat to start with"
    );

    renderer.set_grading(ColorGrading {
        film: FilmEffects {
            vignette: 0.8,
            ..Default::default()
        },
        ..Default::default()
    });
    let after = render(&mut renderer, &world);
    assert_eq!(
        after.pixel(32, 32)[0],
        centre_before,
        "a vignette leaves the middle alone"
    );
    assert!(
        after.pixel(2, 2)[0] < corner_before,
        "and darkens the corner: {} -> {}",
        corner_before,
        after.pixel(2, 2)[0]
    );

    // Grain moves pixels around the value they had, without moving the average far.
    renderer.set_grading(ColorGrading {
        film: FilmEffects {
            grain: 1.0,
            ..Default::default()
        },
        ..Default::default()
    });
    let grainy = render(&mut renderer, &world);
    let spread = |image: &ImageData| {
        let row: Vec<u8> = (0..64).map(|x| image.pixel(x, 32)[0]).collect();
        row.iter().copied().max().unwrap_or(0) - row.iter().copied().min().unwrap_or(0)
    };
    assert_eq!(spread(&before), 0, "the card is flat");
    assert!(
        spread(&grainy) > 8,
        "and the grain spreads it further: {} vs {}",
        spread(&grainy),
        spread(&before)
    );
}

#[test]
fn the_dither_moves_a_pixel_by_a_step_and_only_when_asked() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_post_settings(plain_settings());
    let world = card_world(&mut renderer, [0.37; 3]);
    let plain = render(&mut renderer, &world);
    let flat = |image: &ImageData| (0..64).all(|x| image.pixel(x, 32) == image.pixel(0, 32));
    assert!(flat(&plain), "off by default: a flat card is one value");

    renderer.set_grading(ColorGrading {
        dither: true,
        ..Default::default()
    });
    let dithered = render(&mut renderer, &world);
    assert!(!flat(&dithered), "on: the card is no longer one value");
    for (a, b) in plain.rgba8.iter().zip(&dithered.rgba8) {
        assert!(
            a.abs_diff(*b) <= 1,
            "the dither moved a byte {a} -> {b}, further than the step it spreads"
        );
    }

    // And it does not move between frames, or a flat wall would shimmer and two captures of
    // one frame would be two different files.
    let again = render(&mut renderer, &world);
    assert_eq!(again.rgba8, dithered.rgba8, "the dither holds still");
}
