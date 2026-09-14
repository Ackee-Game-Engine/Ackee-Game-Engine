//! Scene materials with texture maps: image files named by the scene reach the renderer.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::Path;

use ackee_engine::game::spawn_scene;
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

/// A 4 m floor seen from above, lit by a sun travelling towards +X, with `maps` added to
/// its material.
fn scene(maps: &str) -> String {
    format!(
        r#"(entities: [
    (
        transform: (translation: (0.0, 3.0, 0.001), look_at: Some((0.0, 0.0, 0.0))),
        camera: Some(()),
    ),
    (
        transform: (rotation: (-45.0, -90.0, 0.0)),
        directional_light: Some((shadows: false)),
    ),
    (
        transform: (scale: (4.0, 1.0, 4.0)),
        mesh: Some(Plane(uv_repeat: 1.0)),
        material: Some((base_color: (0.2, 0.2, 0.2, 1.0), roughness: 1.0{maps})),
    ),
])"#
    )
}

fn render_scene(dir: &Path, maps: &str) -> Option<[u8; 4]> {
    let renderer = headless_renderer()?;
    let file = SceneFile::parse(&scene(maps), &dir.join("floor.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(renderer);
    spawn_scene(&mut world, &file, dir).unwrap();
    assert_eq!(world.query_ref::<&MeshRenderer>().count(), 1);
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(&world).unwrap();
    Some(renderer.read_pixels().unwrap().pixel(32, 32))
}

fn write_png(path: &Path, rgba: [u8; 4]) {
    ImageData {
        width: 4,
        height: 4,
        rgba8: rgba.repeat(16),
    }
    .save_png(path)
    .unwrap();
}

#[test]
fn scene_materials_load_normal_occlusion_and_emissive_maps() {
    let dir = std::env::temp_dir().join(format!("ackee-materials-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    write_png(&dir.join("textures/tilt.png"), [51, 128, 230, 255]);
    write_png(&dir.join("textures/black.png"), [0, 0, 0, 255]);
    write_png(&dir.join("textures/white.png"), [255, 255, 255, 255]);

    let brightness = |p: [u8; 4]| p[..3].iter().map(|&c| u32::from(c)).sum::<u32>();
    let Some(plain) = render_scene(&dir, "") else {
        return;
    };
    let tilted = render_scene(&dir, r#", normal_map: Some("textures/tilt.png")"#).unwrap();
    assert!(
        brightness(tilted) > brightness(plain) + 40,
        "a normal map tilted towards the light: {tilted:?} vs {plain:?}"
    );

    let glowing = r#", emissive: (3.0, 0.0, 0.0), emissive_map: Some("textures/white.png")"#;
    let masked = r#", emissive: (3.0, 0.0, 0.0), emissive_map: Some("textures/black.png")"#;
    let glowing = render_scene(&dir, glowing).unwrap();
    let masked = render_scene(&dir, masked).unwrap();
    assert!(
        u32::from(glowing[0]) > u32::from(plain[0]) + 40,
        "{glowing:?} vs {plain:?}"
    );
    assert!(masked[0].abs_diff(plain[0]) <= 3, "{masked:?} vs {plain:?}");

    let roughness = r#", metallic_roughness_map: Some("textures/white.png")"#;
    assert_eq!(
        render_scene(&dir, roughness).unwrap(),
        plain,
        "a white metallic-roughness map keeps the factors"
    );
    let occluded = render_scene(&dir, r#", occlusion_map: Some("textures/black.png")"#).unwrap();
    assert!(
        brightness(occluded) < brightness(plain),
        "{occluded:?} vs {plain:?}"
    );

    std::fs::remove_dir_all(&dir).unwrap();
}
