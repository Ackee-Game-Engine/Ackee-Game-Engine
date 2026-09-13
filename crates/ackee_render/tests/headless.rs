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

    // Corners show the (tonemapped) clear color: identical to each other and dark.
    let corner = image.pixel(0, 0);
    for (x, y) in [(319, 0), (0, 239), (319, 239)] {
        let p = image.pixel(x, y);
        for c in 0..3 {
            assert!(
                (i32::from(p[c]) - i32::from(corner[c])).abs() <= 2,
                "corner ({x},{y}) = {p:?} vs {corner:?}"
            );
        }
    }
    let corner_brightness: u32 = corner[..3].iter().map(|&c| u32::from(c)).sum();
    assert!(
        corner_brightness < 150,
        "background should be dark, got {corner:?}"
    );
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
        image.rgba8.as_chunks::<4>().0.iter().all(|p| *p == first),
        "frame is uniformly cleared"
    );
}

#[test]
fn shadows_darken_the_floor_under_an_occluder() {
    use ackee_asset::{ImageData, MeshData};
    let Some(mut renderer) = headless_renderer(256, 256) else {
        return;
    };
    let plane = renderer.upload_mesh(&MeshData::plane(20.0, 1.0));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let white = renderer.create_material(MaterialDesc {
        roughness: 1.0,
        ..Default::default()
    });

    let render = |renderer: &mut Renderer, shadows: bool| {
        let mut world = World::new();
        // Camera straight above the origin looking down (-Z at the top of the image).
        world.spawn_bundle((
            Transform::from_xyz(0.0, 12.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
            Camera {
                fov_y_radians: 50f32.to_radians(),
                ..Default::default()
            },
        ));
        // Light travelling towards +X and down at 45 degrees: a cube floating 2 m up at
        // x = 0 casts its shadow around x = 2.5 on the floor.
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::new(1.0, -1.0, 0.0), Vec3::Y),
            DirectionalLight {
                shadows,
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: plane,
                material: white,
            },
        ));
        world.spawn_bundle((
            Transform::from_xyz(0.0, 2.5, 0.0),
            MeshRenderer {
                mesh: cube,
                material: white,
            },
        ));
        renderer.render_world(&world).unwrap();
        renderer.read_pixels().unwrap()
    };
    let brightness = |image: &ImageData, x: u32, y: u32| {
        image.pixel(x, y)[..3]
            .iter()
            .map(|&c| u32::from(c))
            .sum::<u32>()
    };

    let lit = render(&mut renderer, false);
    let shadowed = render(&mut renderer, true);
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        shadowed
            .save_png(PathBuf::from(dir).join("headless_shadow.png"))
            .unwrap();
    }

    // World x = 2.5 on the floor projects to about 128 + 2.5 / (12 * tan 25deg) * 128 = 184.
    let (shadow_x, open_x, y) = (184, 50, 128);
    let open_difference = brightness(&shadowed, open_x, y).abs_diff(brightness(&lit, open_x, y));
    assert!(
        open_difference <= 3,
        "open floor is unaffected by shadows ({open_difference})"
    );
    let in_shadow = brightness(&shadowed, shadow_x, y);
    let unshadowed = brightness(&lit, shadow_x, y);
    assert!(
        in_shadow + 60 < unshadowed,
        "floor under the cube's shadow is darker: {in_shadow} vs {unshadowed}"
    );
}

#[test]
fn replacing_a_texture_updates_materials_that_use_it() {
    use ackee_asset::{ImageData, MeshData};
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    let red = ImageData {
        width: 1,
        height: 1,
        rgba8: vec![255, 0, 0, 255],
    };
    let blue = ImageData {
        width: 1,
        height: 1,
        rgba8: vec![0, 0, 255, 255],
    };
    let texture = renderer.upload_texture(&red);
    let mesh = renderer.upload_mesh(&MeshData::plane(4.0, 1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color_texture: Some(texture),
        emissive: [0.0; 3],
        roughness: 1.0,
        ..Default::default()
    });

    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 3.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));

    renderer.render_world(&world).unwrap();
    let before = renderer.read_pixels().unwrap().pixel(32, 32);
    assert!(before[0] > before[2] + 40, "red before: {before:?}");

    assert!(renderer.replace_texture(texture, &blue));
    renderer.render_world(&world).unwrap();
    let after = renderer.read_pixels().unwrap().pixel(32, 32);
    assert!(after[2] > after[0] + 40, "blue after hot reload: {after:?}");

    assert!(renderer.replace_mesh(mesh, &MeshData::plane(0.1, 1.0)));
    renderer.render_world(&world).unwrap();
    let shrunk = renderer.read_pixels().unwrap();
    assert_ne!(
        shrunk.pixel(4, 4),
        after,
        "the replaced mesh no longer covers the corner"
    );
}
