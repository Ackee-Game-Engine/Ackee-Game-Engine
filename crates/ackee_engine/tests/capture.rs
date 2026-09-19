//! Cinematic capture: `ackee render`'s loop, checked against the frame the player would have
//! shown and against itself.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_engine::render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, PostSettings, RenderError, Renderer,
};
use ackee_engine::scene::Transform;
use ackee_engine::{App, EngineError};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;

/// A scene with one hard, slanted edge in it: a plane turned forty-five degrees across the
/// view, which is the thing anti-aliasing is for and the thing a single sample gets wrong.
fn slanted_edge() -> App {
    let mut app = App::new();
    app.add_startup_system(|world| {
        let renderer = world
            .resource_mut::<Renderer>()
            .expect("the headless runner inserts one");
        renderer.set_post_settings(PostSettings {
            bloom_intensity: 0.0,
            ..Default::default()
        });
        let quad = renderer.upload_mesh(&MeshData::plane(4.0, 1.0));
        let white = renderer.create_material(MaterialDesc {
            base_color: [1.0; 4],
            roughness: 1.0,
            ..Default::default()
        });
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
            Camera {
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::new(0.0, -0.3, -1.0), Vec3::Y),
            DirectionalLight {
                intensity: 2.0,
                ambient: [0.0; 3],
                shadows: false,
                ..Default::default()
            },
        ));
        // Stood up and turned, so its edge crosses the pixel grid at an angle.
        world.spawn_bundle((
            Transform {
                rotation: ackee_core::math::Quat::from_rotation_z(0.6)
                    * ackee_core::math::Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
                ..Default::default()
            },
            MeshRenderer {
                mesh: quad,
                material: white,
            },
        ));
    });
    app
}

/// Captures `frames` frames at `samples` each and gives back the last one.
fn capture(app: App, frames: u64, samples: u32) -> Option<ImageData> {
    let mut last = None;
    let result = app.run_capture(WIDTH, HEIGHT, frames, samples, |_, image| {
        last = Some(image.clone());
        Ok(())
    });
    match result {
        Ok(()) => last,
        Err(EngineError::Render(RenderError::NoAdapter(error)))
            if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
        {
            eprintln!("skipping GPU capture: {error}");
            None
        }
        Err(error) => panic!("{error}"),
    }
}

/// How many pixels of the frame are neither black nor white: the edge, and the width of it.
fn partial_pixels(image: &ImageData) -> usize {
    image
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 12 && p[0] < 243)
        .count()
}

#[test]
fn one_sample_a_frame_is_the_frame_the_player_would_have_shown() {
    let Some(captured) = capture(slanted_edge(), 4, 1) else {
        return;
    };
    // The same scene, the same number of frames, through the plain headless path the player's
    // `--screenshot` uses. At one sample the capture places no jitter and takes the frame's
    // own step, so the two are the same frame and not merely a similar one.
    let shown = match slanted_edge().run_headless(WIDTH, HEIGHT, 4) {
        Ok(image) => image,
        Err(EngineError::Render(RenderError::NoAdapter(_))) => return,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(
        captured.rgba8, shown.rgba8,
        "a capture of one sample is a screenshot"
    );
}

#[test]
fn more_samples_leave_less_of_the_staircase() {
    let Some(one) = capture(slanted_edge(), 2, 1) else {
        return;
    };
    let Some(sixteen) = capture(slanted_edge(), 2, 16) else {
        return;
    };
    let hard = partial_pixels(&one);
    let soft = partial_pixels(&sixteen);
    assert!(
        soft > hard * 2,
        "sixteen samples put grey along the edge a single sample leaves as a staircase: \
         {hard} -> {soft}"
    );
    // And the two are still the same picture: the edge moved into the grey, it did not move
    // across the frame.
    let lit = |image: &ImageData| {
        image
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 128)
            .count()
    };
    let difference = lit(&one).abs_diff(lit(&sixteen));
    assert!(
        difference < lit(&one) / 10,
        "and it is the same edge in the same place: {} against {}",
        lit(&one),
        lit(&sixteen)
    );
}

#[test]
fn two_captures_of_the_same_frames_are_the_same_files() {
    let Some(first) = capture(slanted_edge(), 3, 4) else {
        return;
    };
    let Some(second) = capture(slanted_edge(), 3, 4) else {
        return;
    };
    assert_eq!(
        first.rgba8, second.rgba8,
        "nothing in a capture reads a clock, so it repeats"
    );
}
