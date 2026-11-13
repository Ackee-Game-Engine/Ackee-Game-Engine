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

fn editor_with_hdri(name: &str) -> (Editor, PathBuf) {
    let dir = root().join("target/ackee-test-scratch/editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("skies")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(name: Some("Camera"), camera: Some(()))])"#,
    )
    .unwrap();
    write_hdri(
        &dir.join("skies/meadow.hdr"),
        Vec3::new(0.6, 0.5, -0.62).normalize(),
    );
    let editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    (editor, dir)
}

#[test]
fn an_hdri_is_the_sky_in_one_step_and_one_undo() {
    // The Library's "Use as Sky" (Phase 50g): the sky asset, the scene's sky and its sun light,
    // made together and undone together.
    let (mut editor, dir) = editor_with_hdri("sky_one_step");
    let (sky, sun) = editor
        .use_image_as_sky(&dir.join("skies/meadow.hdr"), 20_000.0)
        .unwrap();
    assert_eq!(sky, dir.join("skies/meadow.sky.ron"));
    assert!(sun.is_some(), "the image's sun was found");
    let doc = editor.document();
    assert_eq!(
        doc.environment.skybox.as_deref(),
        Some("skies/meadow.sky.ron")
    );
    assert!(
        doc.entities
            .iter()
            .any(|e| e.directional_light.as_ref().is_some_and(|l| l.sun))
    );
    editor.undo().unwrap();
    assert!(!sky.exists(), "the file went with the undo");
    assert!(editor.document().environment.skybox.is_none());
    assert!(
        editor
            .document()
            .entities
            .iter()
            .all(|e| e.directional_light.is_none())
    );
}

#[test]
fn a_draft_previews_saves_as_one_step_and_edits_follow_the_sun() {
    let (mut editor, dir) = editor_with_hdri("sky_draft");
    editor
        .use_image_as_sky(&dir.join("skies/meadow.hdr"), 20_000.0)
        .unwrap();
    let mut draft = editor.open_sky_draft("skies/meadow.sky.ron").unwrap();
    assert!(!draft.dirty());
    draft.asset.rotation = 90.0;
    draft.asset.tint = [1.0, 0.8, 0.6];
    assert!(draft.dirty());
    // A quick cook for the viewport, small whatever the asset says.
    let preview = editor.preview_sky_draft(&draft).unwrap();
    assert!(preview.backdrop_size() <= ackee_editor_core::sky_tools::PREVIEW_BACKDROP_SIZE);
    assert_eq!(preview.tint, [1.0, 0.8, 0.6]);
    // Saved: the file, one undo step.
    editor.save_sky_draft(&mut draft).unwrap();
    assert!(!draft.dirty());
    let file = dir.join("skies/meadow.sky.ron");
    let saved = SkyAsset::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved.rotation, 90.0);
    editor.undo().unwrap();
    let back = SkyAsset::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(back.rotation, 0.0);

    // Changed through `edit_sky` (MCP's `sky.set`), the scene's sun light turns with the sky.
    let before = editor
        .document()
        .entities
        .iter()
        .find_map(|e| {
            e.directional_light
                .as_ref()
                .filter(|l| l.sun)
                .map(|_| e.transform)
        })
        .unwrap();
    let (asset, sun) = editor
        .edit_sky("skies/meadow.sky.ron", |a| a.rotation = 45.0)
        .unwrap();
    assert_eq!(asset.rotation, 45.0);
    let sun = sun.unwrap();
    let after = editor
        .document()
        .entities
        .iter()
        .find_map(|e| {
            e.directional_light
                .as_ref()
                .filter(|l| l.sun)
                .map(|_| e.transform)
        })
        .unwrap();
    assert_ne!(before.rotation, after.rotation, "the light turned");
    let forward = after.to_transform().rotation * Vec3::NEG_Z;
    assert!(
        forward.dot(-sun.direction) > 0.999,
        "{forward} {}",
        sun.direction
    );
    // Nonsense is refused and changes nothing.
    assert!(
        editor
            .edit_sky("skies/meadow.sky.ron", |a| a.backdrop_size = 9000)
            .is_err()
    );
}

/// The strip of presets in Scene Settings is a moment's work, at the size the editor draws it.
///
/// It was not: each pixel took the sky model's reference integrals, a million steps apiece,
/// and the six thumbnails were ten minutes in a debug build -- on the thread that draws the
/// editor, which stopped answering as soon as the Scene Settings tab was shown. The bound is
/// a hundred times what they take now and a twentieth of what they took then, so it fails for
/// that and not for a busy machine.
#[test]
fn the_preset_thumbnails_take_a_moment_not_minutes() {
    use ackee_engine::scene::sky_presets::{BUILT_IN, built_in};
    let started = std::time::Instant::now();
    for name in BUILT_IN {
        let thumbnail =
            ackee_editor_core::sky_tools::preset_thumbnail(&built_in(name).unwrap(), (96, 54));
        assert_eq!((thumbnail.width, thumbnail.height), (96, 54));
    }
    let took = started.elapsed();
    eprintln!("six preset thumbnails at 96 x 54: {took:?}");
    assert!(
        took < std::time::Duration::from_secs(30),
        "the preset thumbnails took {took:?}: the editor draws them while it is being used"
    );
}

#[test]
fn every_preset_has_a_thumbnail_of_its_own_sky() {
    use ackee_engine::scene::sky_presets::{BUILT_IN, built_in};
    let thumbnails: Vec<_> = BUILT_IN
        .iter()
        .map(|name| {
            ackee_editor_core::sky_tools::preset_thumbnail(&built_in(name).unwrap(), (24, 14))
        })
        .collect();
    for (name, thumbnail) in BUILT_IN.iter().zip(&thumbnails) {
        assert_eq!((thumbnail.width, thumbnail.height), (24, 14));
        assert!(
            thumbnail.rgba8.chunks(4).any(|p| p[0] > 20 || p[2] > 20),
            "{name} is not black"
        );
    }
    // The presets look different: no two thumbnails are the same picture.
    for i in 0..thumbnails.len() {
        for j in i + 1..thumbnails.len() {
            assert_ne!(
                thumbnails[i].rgba8, thumbnails[j].rgba8,
                "{} {}",
                BUILT_IN[i], BUILT_IN[j]
            );
        }
    }
    // The alien sky is redder than the clear one at the zenith.
    let top = |image: &ackee_engine::asset::ImageData| {
        let p = image.pixel(12, 1);
        f32::from(p[0]) / f32::from(p[2]).max(1.0)
    };
    assert!(top(&thumbnails[5]) > top(&thumbnails[0]));
}
