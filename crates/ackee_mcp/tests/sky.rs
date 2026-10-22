//! The `sky.*` tools (Phase 50g): a sky made from an HDRI with its sun found, changed, and
//! looked at, each change one step of the editor's undo history.

mod support;

use std::path::Path;

use ackee_engine::asset::sky::{SkyAsset, SkyExposure, SunMode, equirectangular};
use ackee_engine::core::math::Vec3;
use serde_json::json;
use support::{failed, harness, ok};

/// A sky with a warm sun 30 degrees up towards +X and -Z, as a Radiance file.
fn write_hdri(path: &Path, sun: Vec3) {
    let radius = 1.0f32.to_radians();
    let image = equirectangular(512, 256, |d| {
        let sky = Vec3::new(0.5, 0.7, 1.0) * (0.3 + 0.7 * d.y.max(0.0));
        if d.dot(sun) >= radius.cos() {
            sky + Vec3::new(4000.0, 3800.0, 3400.0)
        } else {
            sky
        }
    });
    let pixels: Vec<image::Rgb<f32>> = image.rgb.iter().map(|&p| image::Rgb(p)).collect();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    image::codecs::hdr::HdrEncoder::new(file)
        .encode(&pixels, image.width as usize, image.height as usize)
        .unwrap();
}

fn sun() -> Vec3 {
    Vec3::new(0.6, 0.5, -0.62).normalize()
}

fn sun_lights(environment_and_entities: &serde_json::Value) -> usize {
    environment_and_entities
        .to_string()
        .matches("\"sun\":true")
        .count()
}

#[test]
fn a_sky_is_made_from_an_hdri_used_and_undone_in_one_step() {
    let (dir, _session, mut harness) = harness("sky_create");
    write_hdri(&dir.join("assets/skies/meadow.hdr"), sun());

    let result = harness.call("sky.create", json!({ "image": "skies/meadow.hdr" }));
    let made = ok(&result);
    assert_eq!(made["path"], "skies/meadow.sky.ron");
    assert_eq!(made["sky"], true);
    let found = &made["sun"]["direction"];
    let direction = Vec3::new(
        found[0].as_f64().unwrap() as f32,
        found[1].as_f64().unwrap() as f32,
        found[2].as_f64().unwrap() as f32,
    );
    assert!(direction.dot(sun()) > 0.999, "the sun found: {direction}");
    let file = dir.join("assets/skies/meadow.sky.ron");
    let asset = SkyAsset::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(asset.exposure, SkyExposure::Lux(20_000.0));
    assert_eq!(asset.sun, SunMode::Extract);

    // The scene's sky, and a sun light made to match.
    let scene = ok(&harness.call("scene.hierarchy", json!({}))).clone();
    assert!(
        scene["scene"]["environment"]
            .to_string()
            .contains("skies/meadow.sky.ron"),
        "{scene}"
    );
    let history = ok(&harness.call("scene.history", json!({}))).clone();
    assert!(history.to_string().contains("Make Sky"), "{history}");

    // One undo takes the file, the sky and the light together.
    ok(&harness.call("scene.undo", json!({})));
    assert!(!file.exists());
    let scene = ok(&harness.call("scene.hierarchy", json!({}))).clone();
    assert!(!scene.to_string().contains("meadow"), "{scene}");
}

#[test]
fn a_skys_settings_change_through_sky_set_and_its_sun_follows() {
    let (dir, _session, mut harness) = harness("sky_set");
    write_hdri(&dir.join("assets/skies/meadow.hdr"), sun());
    ok(&harness.call(
        "sky.create",
        json!({ "image": "skies/meadow.hdr", "lux": 30000.0, "rotation": 15.0 }),
    ));
    let file = dir.join("assets/skies/meadow.sky.ron");
    let before = std::fs::read_to_string(&file).unwrap();

    // Turned and tinted, with a ground: written, and the sun light turned with it.
    let result = harness.call(
        "sky.set",
        json!({
            "rotation": 105.0,
            "tint": [1.0, 0.9, 0.8],
            "ground": "dome",
            "ground_radius": 90.0,
        }),
    );
    let set = ok(&result);
    assert_eq!(set["sky"], "skies/meadow.sky.ron", "the scene's own sky");
    let asset = SkyAsset::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(asset.rotation, 105.0);
    assert_eq!(asset.tint, [1.0, 0.9, 0.8]);
    assert_eq!(asset.ground.unwrap().radius, 90.0);
    assert_eq!(asset.exposure, SkyExposure::Lux(30_000.0), "the rest kept");
    let turned = &set["sun"]["direction"];
    let turned = Vec3::new(
        turned[0].as_f64().unwrap() as f32,
        turned[1].as_f64().unwrap() as f32,
        turned[2].as_f64().unwrap() as f32,
    );
    // The image's sun, seen through a sky turned 105 degrees, is 105 degrees round.
    let expected = ackee_engine::core::math::Quat::from_rotation_y(-105f32.to_radians()) * sun();
    assert!(turned.dot(expected) > 0.999, "{turned} against {expected}");

    // A given sun in lux, whatever the exposure.
    let result = harness.call(
        "sky.set",
        json!({
            "sun": "manual",
            "sun_direction": [0.0, 1.0, 0.0],
            "sun_lux": 50000.0,
            "ev": 1.0,
        }),
    );
    assert_eq!(ok(&result)["sun"]["illuminance"], 50.0);

    // Undo goes back a step at a time.
    ok(&harness.call("scene.undo", json!({})));
    ok(&harness.call("scene.undo", json!({})));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);

    // Nonsense is refused and writes nothing.
    let message = failed(&harness.call("sky.set", json!({ "lux": -5.0 })));
    assert!(message.contains("illuminance"), "{message}");
    let message = failed(&harness.call("sky.set", json!({ "sun_lux": 5.0 })));
    assert!(message.contains("manual"), "{message}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    let _ = sun_lights;
}

#[test]
fn a_sky_is_previewed_as_a_picture() {
    let (dir, _session, mut harness) = harness("sky_preview");
    write_hdri(&dir.join("assets/skies/meadow.hdr"), sun());
    ok(&harness.call(
        "sky.create",
        json!({ "image": "skies/meadow.hdr", "use": false, "backdrop_size": 64 }),
    ));
    let result = harness.call(
        "sky.preview",
        json!({ "sky": "skies/meadow.sky.ron", "width": 128 }),
    );
    let facts = ok(&result);
    assert_eq!(facts["size"], json!([128, 64]));
    assert_eq!(facts["backdrop_size"], 64);
    assert!(facts["sun"].is_object(), "{facts}");
    let image = result["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["type"] == "image")
        .expect("a picture");
    assert_eq!(image["mimeType"], "image/png");
    // A view into it, by yaw and pitch.
    let result = harness.call(
        "sky.preview",
        json!({ "sky": "skies/meadow.sky.ron", "width": 64, "yaw": 45.0, "pitch": 30.0 }),
    );
    assert_eq!(ok(&result)["size"], json!([64, 36]));
    // Without a sky, there is nothing to look at.
    let message = failed(&harness.call("sky.preview", json!({})));
    assert!(message.contains("no sky"), "{message}");
}
