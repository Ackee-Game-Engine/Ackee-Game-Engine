//! A scene's sky: the HDR image it names becomes the skybox and lights the scene, and loading
//! a scene without one removes it.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::Path;

use ackee_engine::game::{LoadedSky, clear_scene, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::scene::format::SceneFile;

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

/// A camera looking up and nothing else, under `environment`.
fn scene(environment: &str) -> String {
    format!(
        r#"(
    environment: ({environment}),
    entities: [
        (
            transform: (look_at: Some((0.0, 1.0, 0.001))),
            camera: Some((clear_color: (0.0, 0.0, 0.0, 1.0))),
        ),
    ],
)"#
    )
}

fn render(world: &mut World, dir: &Path, environment: &str) -> [u8; 4] {
    clear_scene(world);
    let file = SceneFile::parse(&scene(environment), &dir.join("sky.ron")).unwrap();
    spawn_scene(world, &file, dir).unwrap();
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(world).unwrap();
    let pixel = renderer.read_pixels().unwrap().pixel(32, 32);
    world.insert_resource(renderer);
    pixel
}

#[test]
fn scenes_show_and_light_with_their_sky() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("ackee-sky-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("skies")).unwrap();
    let (width, height) = (32usize, 16usize);
    let pixels: Vec<image::Rgb<f32>> = (0..width * height)
        .map(|i| {
            if i / width < height / 2 {
                image::Rgb([1.0, 0.5, 0.1])
            } else {
                image::Rgb([0.0, 0.0, 0.0])
            }
        })
        .collect();
    let file = std::io::BufWriter::new(std::fs::File::create(dir.join("skies/dusk.hdr")).unwrap());
    image::codecs::hdr::HdrEncoder::new(file)
        .encode(&pixels, width, height)
        .unwrap();

    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    let none = render(&mut world, &dir, "");
    assert_eq!(none, [0, 0, 0, 255], "no sky: the clear color");

    let sky = render(&mut world, &dir, r#"skybox: Some("skies/dusk.hdr")"#);
    assert!(
        sky[0] > 150 && sky[0] > sky[1] && sky[1] > sky[2],
        "the dusk sky: {sky:?}"
    );
    assert_eq!(
        world.resource::<LoadedSky>(),
        Some(&LoadedSky(Some("skies/dusk.hdr".into())))
    );
    assert!(world.resource::<Renderer>().unwrap().has_environment());

    let dim = render(
        &mut world,
        &dir,
        r#"skybox: Some("skies/dusk.hdr"), sky_intensity: 0.25"#,
    );
    assert!(
        dim[0] + 40 < sky[0],
        "sky intensity dims it: {dim:?} vs {sky:?}"
    );

    assert_eq!(
        render(&mut world, &dir, ""),
        none,
        "the next scene has no sky"
    );
    assert!(!world.resource::<Renderer>().unwrap().has_environment());

    // A missing sky is logged, and the scene renders without one.
    assert_eq!(
        render(&mut world, &dir, r#"skybox: Some("skies/missing.hdr")"#),
        none
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scene_environments_turn_on_screen_space_effects() {
    use ackee_engine::render::{AmbientOcclusion, AntiAliasing};

    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("ackee-screen-space-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    render(
        &mut world,
        &dir,
        "anti_aliasing: Taa, ambient_occlusion: Some((radius: 1.5))",
    );
    let settings = world.resource::<Renderer>().unwrap().post_settings();
    assert_eq!(settings.anti_aliasing, AntiAliasing::Taa);
    assert_eq!(
        settings.ambient_occlusion,
        Some(AmbientOcclusion {
            radius: 1.5,
            intensity: 1.0
        })
    );
    render(&mut world, &dir, "anti_aliasing: Fxaa");
    let settings = world.resource::<Renderer>().unwrap().post_settings();
    assert_eq!(settings.anti_aliasing, AntiAliasing::Fxaa);
    assert_eq!(settings.ambient_occlusion, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// ABI 1.49's sky calls in the engine: the image's weight goes into the scene's environment
/// and the render volumes push it again; the night's Milky Way and lit moon go into the scene's
/// atmosphere, which the night is drawn from every frame; a scene without a computed sky keeps
/// none.
#[test]
fn gameplay_sets_the_sky_images_weight_and_the_night() {
    use ackee_engine::game::SceneEnvironment;
    use ackee_engine::sky::{SceneAtmosphere, sky_image_weight, sky_night};
    let mut world = ackee_engine::prelude::World::new();
    world.insert_resource(SceneEnvironment::default());
    world.insert_resource(ackee_engine::render_volumes::ActiveRenderSettings::default());
    sky_image_weight(&mut world, 0.25);
    assert_eq!(
        world
            .resource::<SceneEnvironment>()
            .unwrap()
            .0
            .image_sky_weight,
        0.25
    );
    assert!(
        world
            .resource::<ackee_engine::render_volumes::ActiveRenderSettings>()
            .is_none(),
        "the volumes push the settings again"
    );
    sky_night(&mut world, 2.0, true);
    assert!(world.resource::<SceneAtmosphere>().is_none());
    world.insert_resource(SceneAtmosphere(Default::default()));
    sky_night(&mut world, 2.0, true);
    let atmosphere = world.resource::<SceneAtmosphere>().unwrap().0;
    assert_eq!((atmosphere.milky_way, atmosphere.moon_phase), (2.0, true));
}
