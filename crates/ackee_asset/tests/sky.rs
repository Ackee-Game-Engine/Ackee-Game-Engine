//! Sky assets (Phase 50a and 50b): the backdrop is the image, rotation turns it, exposure in lux
//! calibrates any image to the same light, and a sun is found in an image, clamped out of the
//! lighting (and only the lighting) and given back as a light carrying the same energy.

use std::f32::consts::PI;
use std::path::PathBuf;

use ackee_asset::environment::{CubeMap, HdrImage};
use ackee_asset::sky::{
    SkyAsset, SkyExposure, SkyLight, SkySource, SunMode, cook, cook_with, equirectangular,
};
use ackee_asset::{TextureEncoding, cooked};
use glam::{Quat, Vec3};

/// A sky with something to see in every direction: brighter up, bluer towards +Z, a warm band
/// towards +X.
fn gradient(d: Vec3) -> Vec3 {
    let up = d.y * 0.5 + 0.5;
    Vec3::new(
        0.4 + 0.6 * up + 0.5 * d.x.max(0.0),
        0.5 + 0.5 * up,
        0.6 + 0.3 * up + 0.4 * d.z.max(0.0),
    )
}

const LUMA: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

/// Small lighting, so the tests cook in moments.
fn asset(backdrop: u32) -> SkyAsset {
    SkyAsset {
        image: ackee_asset::sky::SkyImage::Equirectangular("test.hdr".into()),
        backdrop_size: backdrop,
        specular_size: 16,
        specular_mips: 3,
        samples: 16,
        ..Default::default()
    }
}

fn directions() -> Vec<Vec3> {
    (0..200)
        .map(|i| {
            // A Fibonacci sphere.
            let y = 1.0 - 2.0 * (i as f32 + 0.5) / 200.0;
            let r = (1.0 - y * y).sqrt();
            let a = i as f32 * PI * (3.0 - 5f32.sqrt());
            Vec3::new(r * a.cos(), y, r * a.sin())
        })
        .collect()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee_sky_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The worst difference between a cube and `f` over the test directions.
fn worst(cube: &CubeMap, f: impl Fn(Vec3) -> Vec3) -> f32 {
    directions()
        .into_iter()
        .map(|d| (cube.sample(d) - f(d)).abs().max_element())
        .fold(0.0f32, f32::max)
}

#[test]
fn a_skys_backdrop_is_the_image() {
    // A 4K-wide image cooked to a 512 backdrop: the backdrop is the image, to within what
    // resampling and half floats can differ by. (The GPU's 4096 backdrop against the analytic
    // sky is `ackee_render`'s `a_4k_backdrop_matches_the_sky_it_was_cooked_from`.)
    let image = equirectangular(4096, 2048, gradient);
    let mut sky = asset(512);
    sky.rotation = 0.001; // not the plain path: the asset's own cook
    let cooked = cook(&sky, &SkySource::Equirectangular(image.clone()));
    let backdrop = cooked
        .backdrop
        .as_ref()
        .expect("a sky asset has a backdrop");
    assert_eq!(backdrop.size(), 512);
    assert_eq!(
        backdrop.encoding(),
        TextureEncoding::Rgba16f,
        "a loose cook"
    );
    assert_eq!(backdrop.levels(), 10, "every mip down to 1x1");
    let error = worst(&backdrop.cube(0), gradient);
    assert!(error < 0.01, "the backdrop is {error} from the image");
    // A plain sky (an image and nothing else) cooks as `skybox: "x.hdr"` always did, with no
    // backdrop of its own.
    let small = equirectangular(256, 128, gradient);
    let plain = cook(
        &SkyAsset::image("test.hdr"),
        &SkySource::Equirectangular(small.clone()),
    );
    assert_eq!(plain.scale, 1.0);
    assert!(plain.backdrop.is_none());
    let direct =
        ackee_asset::environment::Environment::from_equirectangular(&small, Default::default());
    assert!(plain.environment == direct, "the plain path changed");
}

#[test]
fn a_compressed_backdrop_is_bc6h_and_stays_close() {
    let image = equirectangular(512, 256, gradient);
    let mut sky = asset(64);
    sky.rotation = 0.001;
    let source = SkySource::Equirectangular(image);
    let compressed = cook_with(&sky, &source, true);
    let backdrop = compressed.backdrop.as_ref().unwrap();
    assert_eq!(backdrop.encoding(), TextureEncoding::Bc6h);
    // An eighth of the bytes of half floats, and the same sky to BC6H's precision.
    let halves = cook(&sky, &source);
    let reference = halves.backdrop.as_ref().unwrap().cube(0);
    let error = worst(&backdrop.cube(0), |d| reference.sample(d));
    assert!(error < 0.03, "BC6H is {error} from half floats");
    // The lighting is the same either way: only the backdrop is compressed.
    assert_eq!(compressed.environment, halves.environment);
    // Deterministic, and it round-trips through the pack's format.
    assert_eq!(cook_with(&sky, &source, true), compressed);
    let bytes = cooked::encode_sky(&compressed);
    assert!(cooked::is_cooked_sky(&bytes));
    assert_eq!(cooked::decode_sky(&bytes).unwrap(), compressed);
    for cut in [8, 40, bytes.len() / 2, bytes.len() - 1] {
        assert!(cooked::decode_sky(&bytes[..cut]).is_err(), "cut at {cut}");
    }
}

#[test]
fn rotating_by_ninety_degrees_is_the_image_turned() {
    let image = equirectangular(256, 128, gradient);
    let mut turned = asset(64);
    turned.rotation = 90.0;
    let rotated = cook(&turned, &SkySource::Equirectangular(image));
    // The same sky drawn already turned: what was towards -Z is now towards +X.
    let turn = Quat::from_rotation_y(90f32.to_radians());
    let reference = equirectangular(256, 128, |d| gradient(turn * d));
    let mut plain = asset(64);
    plain.rotation = 0.0001;
    let drawn = cook(&plain, &SkySource::Equirectangular(reference));
    let rotated_cube = rotated.backdrop.as_ref().unwrap().cube(0);
    let drawn_cube = drawn.backdrop.as_ref().unwrap().cube(0);
    let error = worst(&rotated_cube, |d| drawn_cube.sample(d));
    assert!(error < 0.02, "{error}");
    // And it really turned: towards +X now shows what -Z did.
    let east = rotated_cube.sample(Vec3::X);
    assert!(
        (east - gradient(Vec3::NEG_Z)).abs().max_element() < 0.02,
        "{east}"
    );
}

#[test]
fn exposure_in_lux_lights_alike_whatever_the_images_scale() {
    let dim = equirectangular(256, 128, gradient);
    let bright = equirectangular(256, 128, |d| gradient(d) * 25_000.0);
    let mut sky = asset(32);
    sky.exposure = SkyExposure::Lux(20_000.0);
    let a = cook(&sky, &SkySource::Equirectangular(dim));
    let b = cook(&sky, &SkySource::Equirectangular(bright));
    // A grey sphere: its irradiance in every direction.
    for d in directions() {
        let (ia, ib) = (a.environment.irradiance(d), b.environment.irradiance(d));
        assert!(
            (ia - ib).abs().max_element() <= ia.max_element() * 1e-3,
            "{ia} against {ib}"
        );
    }
    // And the illuminance is what was asked, in the renderer's kilolux: irradiance / pi times
    // pi, facing up.
    let up = a.environment.irradiance(Vec3::Y) * PI;
    let kilolux = up.dot(LUMA);
    assert!((kilolux / 20.0 - 1.0).abs() < 0.03, "{kilolux} klx");
    // EV is a plain scale.
    sky.exposure = SkyExposure::Ev(2.0);
    assert_eq!(
        cook(
            &sky,
            &SkySource::Equirectangular(equirectangular(64, 32, gradient))
        )
        .scale,
        4.0
    );
}

#[test]
fn the_tint_is_the_renderers_and_is_calibrated_with() {
    let image = || SkySource::Equirectangular(equirectangular(128, 64, gradient));
    let mut plain = asset(32);
    plain.rotation = 0.001;
    let mut tinted = plain.clone();
    tinted.tint = [1.0, 0.5, 0.25];
    // Not baked: the same lighting and backdrop, the tint carried for the renderer.
    let (a, b) = (cook(&plain, &image()), cook(&tinted, &image()));
    assert_eq!(a.environment, b.environment);
    assert_eq!(a.backdrop, b.backdrop);
    assert_eq!(b.tint, [1.0, 0.5, 0.25]);
    // Calibrated with it: the tinted sky as drawn gives the lux asked for.
    tinted.exposure = SkyExposure::Lux(10_000.0);
    let calibrated = cook(&tinted, &image());
    let up = calibrated.environment.irradiance(Vec3::Y) * PI * Vec3::from(calibrated.tint);
    assert!((up.dot(LUMA) / 10.0 - 1.0).abs() < 0.03, "{up}");
}

/// A sky with a sun: a disk of 0.5 degrees radius towards `sun`, carrying `lux` on a surface
/// facing it.
fn sunny(sun: Vec3, lux: f32) -> HdrImage {
    let radius = 0.5f32.to_radians();
    let solid_angle = 2.0 * PI * (1.0 - radius.cos());
    let radiance = lux / solid_angle;
    // Fine enough that the disk is a dozen texels across.
    equirectangular(4096, 2048, move |d| {
        let base = gradient(d) * 2_000.0;
        if d.dot(sun) >= radius.cos() {
            base + Vec3::new(1.0, 0.95, 0.85) * radiance / 0.9568
        } else {
            base
        }
    })
}

#[test]
fn the_sun_is_found_where_the_image_has_it_and_counted_once() {
    let sun = Vec3::new(0.5, 0.57, -0.65).normalize();
    let lux = 90_000.0;
    let image = sunny(sun, lux);
    let mut sky = asset(32);
    sky.sun = SunMode::Extract;
    let cooked = cook(&sky, &SkySource::Equirectangular(image.clone()));
    let found = cooked.sun.expect("a sun");
    assert_eq!(cooked.light, SkyLight::Sun(found));
    let angle = found
        .direction
        .dot(sun)
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees();
    assert!(angle < 0.5, "the sun is {angle} degrees off");
    assert!(
        (found.illuminance / lux - 1.0).abs() < 0.05,
        "{} lux",
        found.illuminance
    );
    assert!(found.color.x > found.color.z, "a warm sun: {}", found.color);

    // The clamped lighting plus the sun light give what the whole image gave, facing up: the
    // image measured texel by texel, the clamped sky through its irradiance.
    let mut alone = 0.0;
    SkySource::Equirectangular(image).texels(|d, c, w| alone += c.dot(LUMA) * d.y.max(0.0) * w);
    let together = (cooked.environment.irradiance(Vec3::Y) * PI).dot(LUMA)
        + found.illuminance * found.direction.y;
    assert!(
        (together / alone - 1.0).abs() < 0.05,
        "{together} against {alone}"
    );
    // Without a sun in it, a sky asked for one has none to give, and puts the light out.
    let plain = cook(
        &sky,
        &SkySource::Equirectangular(equirectangular(256, 128, gradient)),
    );
    assert!(plain.sun.is_none());
    assert_eq!(plain.light, SkyLight::Dark);
    sky.sun = SunMode::None;
    assert_eq!(
        cook(
            &sky,
            &SkySource::Equirectangular(equirectangular(64, 32, gradient))
        )
        .light,
        SkyLight::Untouched
    );
}

#[test]
fn the_backdrop_keeps_the_sun_the_lighting_clamps() {
    // The audit's bug: the backdrop was drawn from the clamped radiance, so a sky whose sun
    // was extracted showed no sun at all.
    let sun = Vec3::new(-0.3, 0.6, -0.74).normalize();
    let mut sky = asset(1024);
    sky.sun = SunMode::Extract;
    sky.exposure = SkyExposure::Lux(50_000.0);
    let cooked = cook(&sky, &SkySource::Equirectangular(sunny(sun, 90_000.0)));
    let found = cooked.sun.expect("a sun");
    let backdrop = cooked.backdrop.as_ref().unwrap().cube(0);
    // In the picture, the sun is far brighter than the sky beside it...
    let beside = (sun + Vec3::new(0.0, 0.05, 0.0)).normalize();
    let disc = backdrop.sample(found.direction).dot(LUMA);
    let sky_beside = backdrop.sample(beside).dot(LUMA);
    assert!(disc > sky_beside * 100.0, "disc {disc}, sky {sky_beside}");
    // ...and in the lighting it is clamped to the sky around it.
    let mirror = cooked.environment.specular[0]
        .sample(found.direction)
        .dot(LUMA);
    assert!(mirror < sky_beside * 25.0, "the lighting's sun {mirror}");
}

#[test]
fn a_manual_sun_is_in_kilolux_whatever_the_exposure() {
    // The audit's bug: a given sun's lux were treated as the image's units, so with an EV
    // exposure the light came out a thousand times too bright.
    let direction = Vec3::new(0.0, 0.5, -0.866);
    let mut sky = asset(16);
    sky.sun = SunMode::Manual {
        direction: direction.to_array(),
        color: [1.0, 0.9, 0.8],
        illuminance: 100_000.0,
    };
    sky.exposure = SkyExposure::Ev(3.0);
    let image = || SkySource::Equirectangular(equirectangular(64, 32, gradient));
    let sun = cook(&sky, &image()).sun.unwrap();
    assert!(
        (sun.illuminance - 100.0).abs() < 1e-3,
        "{} klx",
        sun.illuminance
    );
    // With the exposure in lux, the image makes up what the given sun does not: 30 klx in
    // all, 50 from a sun 30 degrees up is 25 on the ground, so the sky gives 5.
    sky.sun = SunMode::Manual {
        direction: direction.to_array(),
        color: [1.0; 3],
        illuminance: 50_000.0,
    };
    sky.exposure = SkyExposure::Lux(30_000.0);
    let cooked = cook(&sky, &image());
    assert!((cooked.sun.unwrap().illuminance - 50.0).abs() < 1e-3);
    let from_sky = (cooked.environment.irradiance(Vec3::Y) * PI).dot(LUMA);
    assert!(
        (from_sky / 5.0 - 1.0).abs() < 0.05,
        "{from_sky} klx from the sky"
    );
}

#[test]
fn a_cube_map_in_ktx2_or_dds_cooks_as_the_same_sky() {
    use ackee_asset::sky_image::{encode_dds_rgba16f, encode_ktx2_rgba16f};
    let dir = scratch("cubes");
    let size = 64;
    let cube = CubeMap::from_fn(size, gradient);
    let face_texels = (size * size) as usize;
    let faces: [Vec<[f32; 3]>; 6] =
        std::array::from_fn(|f| cube.texels[f * face_texels..(f + 1) * face_texels].to_vec());
    std::fs::write(
        dir.join("sky.ktx2"),
        encode_ktx2_rgba16f(size, size, &faces),
    )
    .unwrap();
    std::fs::write(dir.join("sky.dds"), encode_dds_rgba16f(size, &faces)).unwrap();
    for name in ["sky.ktx2", "sky.dds"] {
        let mut sky = asset(32);
        sky.image = ackee_asset::sky::SkyImage::Equirectangular(name.into());
        let source = ackee_asset::sky::load_source(&sky, &dir.join("x.sky.ron")).unwrap();
        assert!(matches!(source, SkySource::Cube(_)), "{name} is a cube map");
        let cooked = cook(&sky, &source);
        let error = worst(&cooked.backdrop.as_ref().unwrap().cube(0), gradient);
        assert!(error < 0.02, "{name}: {error}");
    }
    // And a sky asset naming one loads through the engine's entry point.
    std::fs::write(
        dir.join("cube.sky.ron"),
        r#"(image: "sky.ktx2", backdrop_size: 32, specular_size: 8, samples: 8)"#,
    )
    .unwrap();
    let loaded = ackee_asset::load_sky(dir.join("cube.sky.ron")).unwrap();
    assert_eq!(loaded.backdrop_size(), 32);
    let _ = std::fs::remove_dir_all(&dir);
}
