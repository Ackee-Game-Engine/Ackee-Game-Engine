//! Phase 48b's editor half: the Path Traced view's camera is the editor's, it is exposed as the
//! viewport is (the scene's multiplier, the physical camera's settings, or a meter), and it
//! starts over when the camera or the scene changes but not when only the exposure does.
//!
//! The GPU part is skipped without a GPU unless `ACKEE_REQUIRE_GPU=1`.

use std::path::PathBuf;

use ackee_editor_core::reference_view::metered_exposure;
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::World;
use ackee_engine::render::exposure::LUMINANCE_PER_UNIT;
use ackee_engine::render::{AutoExposure, Exposure, MIDDLE_GREY, PhysicalCamera};
use ackee_engine::scene::format::{AutoExposureDesc, ExposureModeDesc};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A floor and a box under a sun, with no camera of its own.
fn editor(name: &str) -> Editor {
    let dir = root()
        .join("target/ackee-test-scratch/editor/reference_view")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(
    environment: (exposure: 1.0),
    entities: [
        (name: Some("Sun"), transform: (rotation: (-50.0, 35.0, 0.0)),
         directional_light: Some((color: (1.0, 0.95, 0.85), intensity: 1.1))),
        (name: Some("Floor"), mesh: Some(Plane(uv_repeat: 1.0)),
         transform: (scale: (20.0, 1.0, 20.0))),
        (name: Some("Box"), mesh: Some(Cube), transform: (translation: (0.0, 0.5, 0.0))),
    ],
)"#,
    )
    .unwrap();
    Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-4 * a.abs().max(b.abs()).max(1.0)
}

#[test]
fn the_view_traces_from_the_editors_camera() {
    let mut editor = editor("camera");
    editor.camera.focus = Vec3::new(1.0, 0.5, -2.0);
    editor.camera.yaw = 0.7;
    editor.camera.pitch = -0.4;
    editor.camera.distance = 9.0;
    editor.camera.fov_y_degrees = 50.0;
    let camera = editor.reference_camera(1280, 720);
    let transform = editor.camera.transform();
    assert_eq!(camera.position, transform.translation);
    // Looking at the focus, upright, with the editor's field of view.
    let towards = (editor.camera.focus - camera.position).normalize();
    assert!(camera.forward.dot(towards) > 0.9999, "{:?}", camera.forward);
    assert!(camera.up.dot(camera.forward).abs() < 1e-5);
    assert!(camera.up.y > 0.0);
    assert!(close(camera.fov_y_radians, 50f32.to_radians()));
    // A quarter of the viewport in each direction, and never smaller than 8 pixels.
    assert_eq!((camera.width, camera.height), (320, 180));
    let tiny = editor.reference_camera(10, 10);
    assert_eq!((tiny.width, tiny.height), (8, 8));
}

#[test]
fn the_view_is_exposed_as_the_viewport_is() {
    let mut editor = editor("exposure");
    assert_eq!(editor.reference_exposure(), Exposure::Manual(1.0));

    // The scene's multiplier.
    let mut environment = editor.document().environment.clone();
    environment.exposure = 2.5;
    editor.set_environment(environment.clone(), None).unwrap();
    assert_eq!(editor.reference_exposure(), Exposure::Manual(2.5));

    // A physical camera: the editor's camera has no lens, so the renderer's defaults, in the
    // renderer's HDR units. A daylight scene at "sunny 16"-ish settings is exposed far below
    // one, which is what kept a sunlit view from going white.
    environment.exposure_mode = Some(ExposureModeDesc::Physical);
    editor.set_environment(environment.clone(), None).unwrap();
    let physical = editor.reference_exposure();
    assert_eq!(physical, Exposure::Physical);
    let expected = PhysicalCamera::default().exposure() * LUMINANCE_PER_UNIT;
    assert!(close(physical.multiplier(None), expected));
    assert!(expected < 0.1, "{expected}");

    // A meter.
    let auto = AutoExposureDesc {
        min_ev: 2.0,
        max_ev: 14.0,
        compensation: 0.5,
        ..AutoExposureDesc::default()
    };
    environment.exposure_mode = Some(ExposureModeDesc::Auto(auto));
    editor.set_environment(environment, None).unwrap();
    let Exposure::Auto(metered) = editor.reference_exposure() else {
        panic!("expected a meter");
    };
    assert_eq!(
        (metered.min_ev, metered.max_ev, metered.compensation),
        (2.0, 14.0, 0.5)
    );
}

#[test]
fn the_meter_puts_the_image_at_middle_grey_within_its_bounds() {
    let auto = AutoExposure {
        min_ev: -4.0,
        max_ev: 17.0,
        compensation: 0.0,
        ..AutoExposure::default()
    };
    // A grey image of 0.5 units comes out at middle grey.
    let grey = vec![Vec3::splat(0.5); 64];
    let exposure = metered_exposure(&grey, &auto);
    assert!(close(0.5 * exposure, MIDDLE_GREY), "{exposure}");
    // The geometric mean: half the pixels at 0.125 and half at 2.0 meter as 0.5 does, and
    // black pixels are left out as the shader's histogram leaves them.
    let mut mixed = vec![Vec3::splat(0.125); 32];
    mixed.extend(vec![Vec3::splat(2.0); 32]);
    mixed.extend(vec![Vec3::ZERO; 16]);
    assert!(close(metered_exposure(&mixed, &auto), exposure));
    // A stop of compensation is twice as bright.
    let brighter = AutoExposure {
        compensation: 1.0,
        ..auto
    };
    assert!(close(metered_exposure(&grey, &brighter), 2.0 * exposure));
    // Bright daylight (100 units, 100 kilolux on white) is held at the meter's top bound.
    let bounded = AutoExposure {
        max_ev: 10.0,
        ..auto
    };
    let day = vec![Vec3::splat(100.0); 16];
    let held = metered_exposure(&day, &bounded);
    let at_bound = MIDDLE_GREY / (10f32.exp2() / 8.0 / LUMINANCE_PER_UNIT);
    assert!(close(held, at_bound), "{held} against {at_bound}");
    assert!(
        100.0 * held > MIDDLE_GREY,
        "held back, it stays brighter than grey"
    );
}

#[test]
fn the_view_starts_over_when_the_camera_or_the_scene_changes() {
    let mut editor = editor("restart");
    let first = match editor.reference_view(256, 192) {
        Ok(image) => image,
        Err(reason) => {
            if std::env::var("ACKEE_REQUIRE_GPU").is_ok_and(|v| v == "1") {
                panic!("ACKEE_REQUIRE_GPU=1, but the view has no GPU: {reason}");
            }
            eprintln!("skipped: {reason}");
            return;
        }
    };
    assert_eq!(first.samples, 1);
    assert_eq!((first.width, first.height), (64, 48));
    assert_eq!(editor.reference_view(256, 192).unwrap().samples, 2);
    let settled = editor.reference_view(256, 192).unwrap();
    assert_eq!(settled.samples, 3);
    assert!(close(settled.exposure, 1.0));

    // A change of exposure alone re-exposes the samples taken: no restart, a brighter image.
    let mut environment = editor.document().environment.clone();
    environment.exposure = 3.0;
    editor.set_environment(environment, None).unwrap();
    let exposed = editor.reference_view(256, 192).unwrap();
    assert_eq!(exposed.samples, 4);
    assert!(close(exposed.exposure, 3.0));
    let total = |image: &ackee_editor_core::reference_view::ReferenceImage| {
        image.rgba8.iter().map(|&b| u64::from(b)).sum::<u64>()
    };
    assert!(total(&exposed) > total(&settled));

    // Moving the camera starts over.
    editor.camera.yaw += 0.2;
    assert_eq!(editor.reference_view(256, 192).unwrap().samples, 1);
    assert_eq!(editor.reference_view(256, 192).unwrap().samples, 2);

    // So does editing the scene, and so does undoing the edit.
    let cube = editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == "Box")
        .map(|row| row.entity)
        .unwrap();
    let mut moved = editor.transform(cube).unwrap();
    moved.translation.x += 1.0;
    editor.set_transform(cube, moved, None).unwrap();
    assert_eq!(editor.reference_view(256, 192).unwrap().samples, 1);
    editor.undo().unwrap();
    assert_eq!(editor.reference_view(256, 192).unwrap().samples, 1);

    // A different viewport size is a different image.
    assert_eq!(editor.reference_view(320, 192).unwrap().samples, 1);
    editor.close_reference_view();
    assert_eq!(editor.reference_view(320, 192).unwrap().samples, 1);
}
