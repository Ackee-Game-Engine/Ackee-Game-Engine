//! Baked light probes in a game: a scene's volume loads once it has been baked, reloads after
//! baking again, lights the scene with bounced light, and goes away with its entity.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_engine::cook::{CookKind, CookOptions, cook_to_file};
use ackee_engine::game::{LoadedLightProbes, clear_scene, load_scene_file, reload_light_probes};
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(96, 96)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A sunlit white yard with a red wall on its east side, seen from above, with no ambient
/// light: without baked light, the shadowed ground beside the wall is black.
const LEVEL: &str = r#"(
    environment: (bloom_intensity: 0.0),
    entities: [
        (
            transform: (translation: (0.0, 9.0, 0.001), look_at: Some((0.0, 0.0, 0.0))),
            camera: Some(()),
        ),
        (
            transform: (rotation: (-60.0, 90.0, 0.0)),
            directional_light: Some((intensity: 3.0, ambient: (0.0, 0.0, 0.0), shadows: true)),
        ),
        (
            transform: (scale: (30.0, 1.0, 30.0)),
            mesh: Some(Plane(uv_repeat: 1.0)),
            material: Some((base_color: (0.8, 0.8, 0.8, 1.0), roughness: 1.0)),
        ),
        (
            transform: (translation: (1.5, 2.0, 0.0), scale: (0.5, 4.0, 8.0)),
            mesh: Some(Cube),
            material: Some((base_color: (0.9, 0.1, 0.05, 1.0), roughness: 1.0)),
        ),
        (
            name: Some("Yard probes"),
            transform: (translation: (0.0, 1.2, 0.0)),
            light_probes: Some((size: (8.0, 3.0, 8.0), spacing: 1.0, samples: 128, file: "yard.probes")),
        ),
    ],
)"#;

fn frame(world: &mut World) -> ImageData {
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(world).unwrap();
    let image = renderer.read_pixels().unwrap();
    world.insert_resource(renderer);
    image
}

#[test]
fn baked_probes_light_the_scene() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("ackee-probes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let level = dir.join("level.ron");
    std::fs::write(&level, LEVEL).unwrap();

    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    load_scene_file(&mut world, &level).unwrap();
    assert!(
        !world.resource::<Renderer>().unwrap().has_light_probes(),
        "not baked yet"
    );
    let unbaked = frame(&mut world);
    // The ground just west of the wall, in the wall's shadow (the sun shines from the east).
    let shadowed = |image: &ImageData| image.pixel(56, 48);
    assert_eq!(
        shadowed(&unbaked)[..3],
        [0, 0, 0],
        "{:?}",
        shadowed(&unbaked)
    );

    let baked = ackee_bake::bake_scene_file(&level).unwrap();
    assert_eq!(baked.len(), 1);
    reload_light_probes(&mut world);
    assert!(world.resource::<Renderer>().unwrap().has_light_probes());
    let lit = frame(&mut world);
    // The lowest probes are under the floor: marked invalid, so the floor uses the ones above.
    let volume = &baked[0].data;
    assert_eq!(volume.probes[volume.index([4, 0, 4])].validity, 0.0);
    assert_eq!(volume.probes[volume.index([4, 1, 4])].validity, 1.0);
    if let Some(out) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        lit.save_png(std::path::PathBuf::from(out).join("light_probes.png"))
            .unwrap();
    }
    let [r, g, b, _] = shadowed(&lit);
    assert!(
        r > 20 && r > g && g >= b,
        "bounced light, reddened by the wall: {r} {g} {b}"
    );

    // Loading the same, unchanged file again is skipped; the cache knows the file.
    assert_eq!(
        world
            .resource::<LoadedLightProbes>()
            .map(|l| l.path.clone()),
        Some(dir.join("yard.probes"))
    );

    // The pack keeps the baked file, and a scene naming an unbaked file doesn't cook.
    let report = cook_to_file(
        &CookOptions {
            root: dir.clone(),
            scene: Some(level.clone()),
            input: None,
            compress_textures: false,
            cache: None,
            ..Default::default()
        },
        &dir.join("game.ackpak"),
    )
    .unwrap();
    assert_eq!(report.count(CookKind::LightProbes), 1);
    std::fs::remove_file(dir.join("yard.probes")).unwrap();
    let error = cook_to_file(
        &CookOptions {
            root: dir.clone(),
            scene: Some(level.clone()),
            input: None,
            compress_textures: false,
            cache: None,
            ..Default::default()
        },
        &dir.join("game.ackpak"),
    )
    .unwrap_err();
    assert!(
        error.contains("`yard.probes`, which does not exist"),
        "{error}"
    );

    clear_scene(&mut world);
    assert!(!world.resource::<Renderer>().unwrap().has_light_probes());
    let _ = std::fs::remove_dir_all(&dir);
}
