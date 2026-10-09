//! Phase 50b and 50g: an HDRI becomes a sky asset in one step, and using it turns the scene's
//! sun light to the image's sun -- one undo step for the scene and the light together.

use std::path::{Path, PathBuf};

use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::asset::sky::{SkyAsset, SkyExposure, SunMode, equirectangular};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::World;

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A sky with a warm sun 30 degrees up towards +X and -Z, as a Radiance file.
fn write_hdri(path: &Path, sun: Vec3) {
    let radius = 1.0f32.to_radians();
    let image = equirectangular(1024, 512, |d| {
        let sky = Vec3::new(0.5, 0.7, 1.0) * (0.3 + 0.7 * d.y.max(0.0));
        if d.dot(sun) >= radius.cos() {
            sky + Vec3::new(4000.0, 3800.0, 3400.0)
        } else {
            sky
        }
    });
    let pixels: Vec<image::Rgb<f32>> = image.rgb.iter().map(|&p| image::Rgb(p)).collect();
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    image::codecs::hdr::HdrEncoder::new(file)
        .encode(&pixels, image.width as usize, image.height as usize)
        .unwrap();
}

#[test]
fn an_hdri_becomes_the_sky_and_the_sun_follows_it() {
    let dir = root().join("target/ackee-test-scratch/editor/sky_tools");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("skies")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(name: Some("Camera"), camera: Some(()))])"#,
    )
    .unwrap();
    let sun = Vec3::new(0.6, 0.5, -0.62).normalize();
    write_hdri(&dir.join("skies/meadow.hdr"), sun);

    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));

    // One step: a sky asset beside the image, calibrated, with its sun extracted.
    let sky = editor
        .make_sky(&dir.join("skies/meadow.hdr"), 20_000.0)
        .unwrap();
    assert_eq!(sky, dir.join("skies/meadow.sky.ron"));
    let asset = SkyAsset::parse(&std::fs::read_to_string(&sky).unwrap()).unwrap();
    assert_eq!(asset.exposure, SkyExposure::Lux(20_000.0));
    assert_eq!(asset.sun, SunMode::Extract);

    // Using it: the scene's sky, and a sun light made to match the image's sun.
    let found = editor.use_sky(&sky).unwrap().expect("the image has a sun");
    assert!(
        found.direction.dot(sun) > 0.999,
        "{} against {sun}",
        found.direction
    );
    let doc = editor.document();
    assert_eq!(
        doc.environment.skybox.as_deref(),
        Some("skies/meadow.sky.ron")
    );
    let light = doc
        .entities
        .iter()
        .find(|e| e.directional_light.as_ref().is_some_and(|l| l.sun))
        .expect("a sun light");
    let forward = light.transform.to_transform().rotation * Vec3::NEG_Z;
    assert!(
        forward.dot(-sun) > 0.999,
        "the light shines along {forward}"
    );
    // The 20 klx are what the whole sky puts on an upward surface; a light's intensity is on a
    // surface facing it. The sun's share of the 20 is its intensity times the sine of its
    // elevation, which is part of the whole -- the intensity itself can be more than 20 (this
    // sun, 30 degrees up, gives about 20.5).
    let intensity = light.directional_light.as_ref().unwrap().intensity;
    let on_the_ground = intensity * sun.y;
    assert!(
        on_the_ground > 0.0 && on_the_ground < 20.0,
        "{on_the_ground} klx of a 20 klx sky ({intensity} klx facing the sun)"
    );

    // Undo takes the sky and the light back together.
    editor.undo().unwrap();
    let doc = editor.document();
    assert!(doc.environment.skybox.is_none());
    assert!(doc.entities.iter().all(|e| e.directional_light.is_none()));
}
