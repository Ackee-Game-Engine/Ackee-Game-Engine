//! Renders a scene offscreen and inspects the pixels.
//!
//! Skips (passes with a message) when no GPU adapter, not even a software one, is
//! available, unless `ACKEE_REQUIRE_GPU=1` is set, as it is in CI.

use std::path::PathBuf;

use ackee_asset::load_gltf;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{Camera, DirectionalLight, MaterialDesc, MeshRenderer, RenderError, Renderer};
use ackee_scene::Transform;

fn headless_renderer(width: u32, height: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(width, height)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

#[test]
fn renders_textured_cube_from_gltf() {
    let Some(mut renderer) = headless_renderer(320, 240) else {
        return;
    };

    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/assets/cube.gltf");
    let model = load_gltf(path).unwrap();
    let primitive = &model.primitives[0];
    let material_data = &model.materials[primitive.material.unwrap()];
    let texture = renderer.upload_texture(&model.images[material_data.base_color_texture.unwrap()]);
    let mesh = renderer.upload_mesh(&primitive.mesh);
    let material = renderer.create_material(MaterialDesc {
        base_color_texture: Some(texture),
        base_color: material_data.base_color_factor,
        ..Default::default()
    });

    let mut world = World::new();
    let clear = Camera::default().clear_color;
    world.spawn_bundle((
        Transform::from_xyz(1.6, 1.3, 2.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.5, -1.0, -0.8), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));

    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    assert_eq!((image.width, image.height), (320, 240));

    // Corners show the clear color (sRGB-encoded by the target), the center shows the cube.
    let srgb = |linear: f64| {
        let c = if linear <= 0.0031308 {
            linear * 12.92
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        (c * 255.0).round() as i32
    };
    let expected_clear = [srgb(clear[0]), srgb(clear[1]), srgb(clear[2])];
    for (x, y) in [(0, 0), (319, 0), (0, 239), (319, 239)] {
        let p = image.pixel(x, y);
        for c in 0..3 {
            assert!(
                (i32::from(p[c]) - expected_clear[c]).abs() <= 2,
                "corner ({x},{y}) = {p:?}, expected {expected_clear:?}"
            );
        }
    }
    let center = image.pixel(160, 120);
    let brightness: u32 = center[..3].iter().map(|&c| u32::from(c)).sum();
    assert!(
        brightness > 150,
        "center pixel should show the lit cube, got {center:?}"
    );

    // Different faces receive different lighting.
    let mut distinct = std::collections::HashSet::new();
    for y in (60..180).step_by(10) {
        for x in (100..220).step_by(10) {
            distinct.insert(image.pixel(x, y));
        }
    }
    assert!(
        distinct.len() > 8,
        "expected shading and texture variation, got {} colors",
        distinct.len()
    );

    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image
            .save_png(PathBuf::from(dir).join("headless_cube.png"))
            .unwrap();
    }
}

#[test]
fn renders_clear_color_without_camera() {
    let Some(mut renderer) = headless_renderer(16, 16) else {
        return;
    };
    renderer.render_world(&World::new()).unwrap();
    let image = renderer.read_pixels().unwrap();
    let first = image.pixel(0, 0);
    assert!(
        image.rgba8.chunks_exact(4).all(|p| p == first),
        "frame is uniformly cleared"
    );
}
