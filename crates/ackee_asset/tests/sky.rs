//! Sky assets (Phase 50a and 50b): the backdrop is the image, rotation turns it, exposure in lux
//! calibrates any image to the same light, and a sun is found in an image, clamped out of the
//! lighting and given back as a light carrying the same energy.

use std::f32::consts::PI;

use ackee_asset::environment::HdrImage;
use ackee_asset::sky::{
    SkyAsset, SkyExposure, SkySource, SunMode, cook, equirectangular, illuminance,
};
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

#[test]
fn a_large_skys_backdrop_matches_the_image() {
    // A 4K-wide image cooked to a 512 backdrop: the backdrop is the image, to within what
    // resampling a smooth sky can differ by.
    let image = equirectangular(4096, 2048, gradient);
    let mut sky = asset(512);
    sky.rotation = 0.001; // not the plain path: the asset's own cook
    let cooked = cook(&sky, &SkySource::Equirectangular(image.clone()));
    let worst = directions()
        .into_iter()
        .map(|d| {
            (cooked.environment.skybox.sample(d) - gradient(d))
                .abs()
                .max_element()
        })
        .fold(0.0f32, f32::max);
    assert!(worst < 0.01, "the backdrop is {worst} from the image");
    // A plain sky (an image and nothing else) cooks as `skybox: "x.hdr"` always did.
    let plain = cook(&asset(512), &SkySource::Equirectangular(image.clone()));
    assert_eq!(plain.scale, 1.0);
    let direct = ackee_asset::environment::Environment::from_equirectangular(
        &image,
        ackee_asset::environment::EnvironmentSettings {
            skybox_size: 512,
            specular_size: 16,
            specular_mips: 3,
            samples: 16,
        },
    );
    assert!(plain.environment == direct, "the plain path changed");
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
    let worst = directions()
        .into_iter()
        .map(|d| {
            (rotated.environment.skybox.sample(d) - drawn.environment.skybox.sample(d))
                .abs()
                .max_element()
        })
        .fold(0.0f32, f32::max);
    assert!(worst < 0.02, "{worst}");
    // And it really turned: towards +X now shows what -Z did.
    let east = rotated.environment.skybox.sample(Vec3::X);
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
    let kilolux = up.dot(Vec3::new(0.2126, 0.7152, 0.0722));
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
    // image measured texel by texel, the clamped sky on its backdrop.
    let luma = Vec3::new(0.2126, 0.7152, 0.0722);
    let mut alone = 0.0;
    SkySource::Equirectangular(image).texels(|d, c, w| alone += c.dot(luma) * d.y.max(0.0) * w);
    let together = illuminance(&cooked.environment.skybox, Vec3::Y).dot(luma)
        + found.illuminance * found.direction.y;
    assert!(
        (together / alone - 1.0).abs() < 0.05,
        "{together} against {alone}"
    );
    // Without a sun in it, a sky has none to give.
    let plain = cook(
        &sky,
        &SkySource::Equirectangular(equirectangular(256, 128, gradient)),
    );
    assert!(plain.sun.is_none());
}
