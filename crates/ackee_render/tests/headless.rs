//! Renders a scene offscreen and inspects the pixels.
//!
//! Skips (passes with a message) when no GPU adapter, not even a software one, is
//! available, unless `ACKEE_REQUIRE_GPU=1` is set, as it is in CI.

use std::path::PathBuf;

use ackee_asset::load_gltf;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::Camera;
use ackee_render::{DirectionalLight, MaterialDesc, MeshRenderer, RenderError, Renderer};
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

/// Renders a lit cube placed by `place` (which spawns it and returns nothing).
fn render_cube(renderer: &mut Renderer, place: impl FnOnce(&mut World, MeshRenderer)) -> Vec<u8> {
    let mesh = renderer.upload_mesh(&ackee_asset::MeshData::cube(1.0));
    let material = renderer.create_material(MaterialDesc::default());
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(3.0, 3.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.5, -1.0, -0.8), Vec3::Y),
        DirectionalLight::default(),
    ));
    place(&mut world, MeshRenderer { mesh, material });
    renderer.render_world(&world).unwrap();
    renderer.read_pixels().unwrap().rgba8
}

#[test]
fn children_and_interpolated_entities_render_at_their_world_transforms() {
    use ackee_scene::Interpolated;
    use ackee_scene::hierarchy::{propagate_transforms, set_parent};
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };

    let reference = render_cube(&mut renderer, |world, cube| {
        world.spawn_bundle((Transform::from_xyz(1.0, 0.0, 0.0), cube));
    });
    let parented = render_cube(&mut renderer, |world, cube| {
        let parent = world.spawn_bundle(Transform::from_xyz(-1.0, 0.0, 0.0));
        let child = world.spawn_bundle((Transform::from_xyz(2.0, 0.0, 0.0), cube));
        set_parent(world, child, Some(parent), false).unwrap();
        propagate_transforms(world);
    });
    assert!(
        reference == parented,
        "a child renders at its world transform"
    );

    // Interpolated with alpha 0.5 between x = 0 and x = 2 renders at x = 1.
    let interpolated = render_cube(&mut renderer, |world, cube| {
        let mut fixed = ackee_core::FixedTime::new(std::time::Duration::from_millis(10));
        fixed.advance(std::time::Duration::from_millis(5));
        world.insert_resource(fixed);
        world.spawn_bundle((
            Transform::from_xyz(2.0, 0.0, 0.0),
            Interpolated {
                previous: Some(Transform::from_xyz(0.0, 0.0, 0.0)),
            },
            cube,
        ));
    });
    assert!(
        reference == interpolated,
        "interpolated entities blend by alpha"
    );

    let moved = render_cube(&mut renderer, |world, cube| {
        world.spawn_bundle((Transform::from_xyz(-1.0, 0.0, 0.0), cube));
    });
    assert!(
        reference != moved,
        "the comparison is sensitive to position"
    );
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
    let texture = renderer
        .upload_texture(&model.images[material_data.base_color_texture.unwrap().image].image());
    let mesh = renderer.upload_mesh(&primitive.mesh);
    let material = renderer.create_material(MaterialDesc {
        base_color_texture: Some(texture.into()),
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

/// The draw reads the asset pools from its packet's snapshots (Phase 23), and on one thread it
/// has let go of them before anything is uploaded again: uploads, replacements and removals
/// between frames copy no pool, and what was uploaded is drawn the next frame.
#[test]
fn uploads_between_frames_copy_no_pool_on_one_thread() {
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    render_cube(&mut renderer, |world, cube| {
        world.spawn_bundle((Transform::default(), cube));
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(3.0, 3.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.5, -1.0, -0.8), Vec3::Y),
        DirectionalLight::default(),
    ));
    for frame in 0..4 {
        // What a level streaming in does between frames.
        let mesh = renderer.upload_mesh(&ackee_asset::MeshData::cube(1.0));
        let texture = renderer.upload_texture(&ackee_asset::ImageData {
            width: 1,
            height: 1,
            rgba8: vec![255, 0, 0, 255],
        });
        let material = renderer.create_material(MaterialDesc {
            base_color_texture: Some(texture.into()),
            ..Default::default()
        });
        assert!(renderer.replace_mesh(mesh, &ackee_asset::MeshData::cube(1.0)));
        if frame == 3 {
            world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));
        }
        renderer.render_world(&world).unwrap();
    }
    assert_eq!(
        renderer.pool_snapshot_copies(),
        0,
        "the draw let go of its snapshots before the next upload"
    );
    // The red cube uploaded just before the last frame is in the middle of it.
    let last = renderer.read_pixels().unwrap();
    let [r, g, b, _] = last.pixel(32, 32);
    assert!(
        r > g.saturating_add(40) && r > b.saturating_add(40),
        "the frame drew the mesh uploaded before it: {:?}",
        [r, g, b]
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
        base_color_texture: Some(texture.into()),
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

#[test]
fn camera_2d_draws_sprites_in_layer_order_with_exact_colors() {
    use ackee_render::{Camera2d, PostSettings, Sprite};
    let Some(mut renderer) = headless_renderer(200, 100) else {
        return;
    };
    renderer.set_post_settings(PostSettings {
        tonemapping: false,
        bloom_intensity: 0.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 10.0),
        Camera2d {
            height: 10.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            active: true,
        },
    ));
    // Red below, green above (higher layer) overlapping on the right half.
    world.spawn_bundle((
        Transform::from_xyz(2.5, 0.0, 0.0),
        Sprite {
            color: [1.0, 0.0, 0.0, 1.0],
            size: [5.0, 5.0],
            layer: 0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(5.0, 0.0, 0.0),
        Sprite {
            color: [0.0, 1.0, 0.0, 1.0],
            size: [5.0, 5.0],
            layer: 1,
            ..Default::default()
        },
    ));
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    // 10 units tall over 100 px: 10 px per unit; the view is 20 units wide, x = 0 at px 100.
    assert_eq!(image.pixel(10, 50)[..3], [0, 0, 0], "background");
    assert_eq!(image.pixel(115, 50)[..3], [255, 0, 0], "red only");
    assert_eq!(
        image.pixel(140, 50)[..3],
        [0, 255, 0],
        "green on top of red"
    );
    assert_eq!(image.pixel(115, 20)[..3], [0, 0, 0], "above the sprites");
}

#[test]
fn particles_glow_where_they_are() {
    use ackee_render::ParticleEmitter;
    use ackee_scene::format::ParticlesDesc;
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    let emitter_at = Transform::from_xyz(-1.5, 0.0, 0.0);
    let mut emitter = ParticleEmitter::new(
        ParticlesDesc {
            rate: 0.0,
            burst: 40,
            speed: [0.0, 0.1],
            size: [1.0, 1.0],
            color_start: [2.0, 1.0, 0.3, 1.0],
            color_end: [2.0, 1.0, 0.3, 1.0],
            ..Default::default()
        },
        None,
        7,
    );
    emitter.update(0.0, &emitter_at);
    world.spawn_bundle((emitter_at, emitter));
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    let brightness = |x, y| {
        image.pixel(x, y)[..3]
            .iter()
            .map(|&c| u32::from(c))
            .sum::<u32>()
    };
    let left = brightness(80 - 30, 60);
    let right = brightness(80 + 30, 60);
    assert!(left > 300, "additive particles light up their spot: {left}");
    assert!(right < 60, "nothing on the other side: {right}");
}

#[test]
fn ui_text_and_rectangles_draw_over_the_scene() {
    use ackee_scene::ui::{TextAlign, UiCanvas};
    let Some(mut renderer) = headless_renderer(640, 360) else {
        return;
    };
    let mut world = World::new();
    let mut canvas = UiCanvas::default();
    // 360 px tall for 720 UI units: half a pixel per unit.
    canvas.rect([40.0, 40.0, 200.0, 100.0], [0.0, 0.0, 1.0, 1.0]);
    canvas.text(
        [640.0, 300.0],
        96.0,
        [1.0, 1.0, 1.0, 1.0],
        TextAlign::Center,
        "SCORE 42",
    );
    world.insert_resource(canvas);
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image
            .save_png(PathBuf::from(dir).join("headless_ui.png"))
            .unwrap();
    }
    assert_eq!(image.pixel(70, 45)[..3], [0, 0, 255], "the rectangle");
    // Text: white glyph pixels within its line, centered horizontally.
    let white_columns: Vec<u32> = (0..640)
        .filter(|&x| (150..200).any(|y| image.pixel(x, y)[0] > 200 && image.pixel(x, y)[2] > 200))
        .collect();
    assert!(
        white_columns.len() > 60,
        "glyphs drawn ({} columns)",
        white_columns.len()
    );
    let (first, last) = (white_columns[0], *white_columns.last().unwrap());
    let center = (first + last) as f32 / 2.0;
    assert!(
        (center - 320.0).abs() < 12.0,
        "centered text: {first}..{last}"
    );
    let width = (last - first) as f32;
    let expected = ackee_scene::ui::text_width("SCORE 42", 96.0) * 0.5;
    assert!(
        (width - expected).abs() < 20.0,
        "text width {width} vs estimate {expected}"
    );
}

#[test]
fn skinned_meshes_follow_their_joints() {
    use ackee_render::SkinnedMeshRenderer;
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/demo_assets/models/robot.gltf");
    let model = load_gltf(path).unwrap();
    let skeleton = model.skeleton.clone().unwrap();
    let primitive = &model.primitives[0];
    let mesh = renderer.upload_mesh(&primitive.mesh);
    let texture = renderer.upload_texture(&model.images[0].image());
    let material = renderer.create_material(MaterialDesc {
        base_color_texture: Some(texture.into()),
        ..Default::default()
    });

    let render = |renderer: &mut Renderer, joints: Vec<ackee_core::math::Mat4>| {
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.3, 3.0).looking_at(Vec3::new(0.0, 0.3, 0.0), Vec3::Y),
            Camera {
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.5), Vec3::Y),
            DirectionalLight::default(),
        ));
        world.spawn_bundle((
            Transform::default(),
            SkinnedMeshRenderer {
                mesh,
                material,
                joints,
            },
        ));
        renderer.render_world(&world).unwrap();
        renderer.read_pixels().unwrap()
    };
    let rest = render(&mut renderer, skeleton.palette(&skeleton.rest_pose()));
    let mut pose = skeleton.rest_pose();
    model
        .animations
        .iter()
        .find(|c| c.name == "Wave")
        .unwrap()
        .sample(0.9, &mut pose);
    let waving = render(&mut renderer, skeleton.palette(&pose));
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        waving
            .save_png(PathBuf::from(dir).join("headless_skinned.png"))
            .unwrap();
    }
    let lit = |image: &ackee_asset::ImageData, x0: u32, x1: u32, y0: u32, y1: u32| {
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| image.pixel(x, y)[..3].iter().any(|&c| c > 20))
            .count()
    };
    assert!(lit(&rest, 60, 100, 20, 100) > 400, "the robot is visible");
    // Raised above the head, the waving hand is the highest point of the robot.
    let top_row = |image: &ackee_asset::ImageData| {
        (0..image.height)
            .find(|&y| (0..image.width).any(|x| image.pixel(x, y)[..3].iter().any(|&c| c > 20)))
            .unwrap_or(image.height)
    };
    assert!(
        top_row(&waving) + 2 < top_row(&rest),
        "the waving arm reaches above the head: row {} vs {}",
        top_row(&waving),
        top_row(&rest)
    );
}

/// Renders `material` on `mesh` (a plane at the origin) seen from straight above, lit by a
/// light travelling along `light`, without shadows.
fn render_plane(
    renderer: &mut Renderer,
    mesh: &ackee_asset::MeshData,
    material: MaterialDesc,
    light: Vec3,
) -> ackee_asset::ImageData {
    let mesh = renderer.upload_mesh(mesh);
    let material = renderer.create_material(material);
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 3.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(light, Vec3::Z),
        DirectionalLight {
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));
    renderer.render_world(&world).unwrap();
    renderer.read_pixels().unwrap()
}

fn solid(rgba: [u8; 4]) -> ackee_asset::ImageData {
    ackee_asset::ImageData {
        width: 1,
        height: 1,
        rgba8: rgba.to_vec(),
    }
}

fn brightness(pixel: [u8; 4]) -> u32 {
    pixel[..3].iter().map(|&c| u32::from(c)).sum()
}

#[test]
fn normal_maps_tilt_the_shading_normal() {
    use ackee_asset::MeshData;
    use ackee_render::TextureOptions;
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    let plane = MeshData::plane(4.0, 1.0);
    // The light travels towards +X and down, so it shines on surfaces facing -X.
    let light = Vec3::new(1.0, -1.0, 0.0);
    // Dark enough that tonemapping doesn't flatten the differences.
    let base = MaterialDesc {
        base_color: [0.2, 0.2, 0.2, 1.0],
        roughness: 1.0,
        ..Default::default()
    };
    let with_normal = |renderer: &mut Renderer, rgba: [u8; 4], scale: f32| {
        let texture = renderer.upload_texture_with(&solid(rgba), TextureOptions::DATA);
        let material = MaterialDesc {
            normal_texture: Some(texture.into()),
            normal_scale: scale,
            ..base
        };
        brightness(render_plane(renderer, &plane, material, light).pixel(32, 32))
    };
    let unmapped = brightness(render_plane(&mut renderer, &plane, base, light).pixel(32, 32));
    let flat = with_normal(&mut renderer, [128, 128, 255, 255], 1.0);
    // The plane's tangent is +X, so a normal tilted towards -X faces the light.
    let towards = with_normal(&mut renderer, [51, 128, 230, 255], 1.0);
    let away = with_normal(&mut renderer, [204, 128, 230, 255], 1.0);
    let unscaled = with_normal(&mut renderer, [51, 128, 230, 255], 0.0);
    assert!(
        flat.abs_diff(unmapped) <= 6,
        "flat map {flat} vs none {unmapped}"
    );
    assert!(
        towards > unmapped + 40,
        "tilted towards the light: {towards} vs {unmapped}"
    );
    assert!(away + 40 < unmapped, "tilted away: {away} vs {unmapped}");
    assert!(
        unscaled.abs_diff(unmapped) <= 6,
        "scale 0 flattens the map: {unscaled}"
    );
}

#[test]
fn occlusion_darkens_ambient_light_and_emissive_maps_mask_emission() {
    use ackee_asset::MeshData;
    use ackee_render::TextureOptions;
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    let plane = MeshData::plane(4.0, 1.0);
    let black_data = renderer.upload_texture_with(&solid([0, 0, 0, 255]), TextureOptions::DATA);
    let black = renderer.upload_texture_with(&solid([0, 0, 0, 255]), TextureOptions::COLOR);
    let base = MaterialDesc {
        roughness: 1.0,
        ..Default::default()
    };
    let center = |renderer: &mut Renderer, material: MaterialDesc, light: Vec3| {
        render_plane(renderer, &plane, material, light).pixel(32, 32)
    };

    // Lit from below, the plane only receives ambient light, which occlusion removes.
    let below = Vec3::Y;
    let ambient = brightness(center(&mut renderer, base, below));
    assert!(ambient > 20, "ambient light reaches the plane: {ambient}");
    let occluded = MaterialDesc {
        occlusion_texture: Some(black_data.into()),
        ..base
    };
    let fully_occluded = brightness(center(&mut renderer, occluded, below));
    assert!(
        fully_occluded <= 2,
        "full occlusion removes ambient light: {fully_occluded}"
    );
    let half = MaterialDesc {
        occlusion_strength: 0.5,
        ..occluded
    };
    let half = brightness(center(&mut renderer, half, below));
    assert!(
        half > 5 && half + 5 < ambient,
        "half strength: {half} vs {ambient}"
    );

    // Occlusion leaves direct light alone.
    let above = Vec3::NEG_Y;
    let lit = brightness(center(&mut renderer, base, above));
    let lit_occluded = brightness(center(&mut renderer, occluded, above));
    assert!(
        lit_occluded + 60 > lit && lit_occluded > ambient + 60,
        "{lit_occluded} vs {lit}"
    );

    // The emissive map multiplies the emissive color.
    let glowing = MaterialDesc {
        emissive: [2.0, 0.0, 0.0],
        ..base
    };
    let red = center(&mut renderer, glowing, below);
    let masked = MaterialDesc {
        emissive_texture: Some(black.into()),
        ..glowing
    };
    let masked = center(&mut renderer, masked, below);
    let unlit = center(&mut renderer, base, below);
    assert!(red[0] > unlit[0] + 100, "emissive: {red:?} vs {unlit:?}");
    assert!(
        masked[0].abs_diff(unlit[0]) <= 3,
        "masked by a black emissive map: {masked:?} vs {unlit:?}"
    );
}

#[test]
fn maps_can_use_the_second_uv_set() {
    use ackee_asset::{ImageData, MeshData};
    use ackee_render::MaterialTexture;
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    // Left texel red, right texel blue; UV set 0 points at the red one, set 1 at the blue.
    let texture = renderer.upload_texture(&ImageData {
        width: 2,
        height: 1,
        rgba8: vec![255, 0, 0, 255, 0, 0, 255, 255],
    });
    let mut plane = MeshData::plane(4.0, 1.0);
    plane.uvs = vec![[0.25, 0.5]; 4];
    plane.uvs1 = vec![[0.75, 0.5]; 4];
    let color = |renderer: &mut Renderer, uv_set: u32| {
        let material = MaterialDesc {
            base_color_texture: Some(MaterialTexture { texture, uv_set }),
            roughness: 1.0,
            ..Default::default()
        };
        render_plane(renderer, &plane, material, Vec3::NEG_Y).pixel(32, 32)
    };
    let first = color(&mut renderer, 0);
    let second = color(&mut renderer, 1);
    assert!(first[0] > first[2] + 100, "UV set 0 samples red: {first:?}");
    assert!(
        second[2] > second[0] + 100,
        "UV set 1 samples blue: {second:?}"
    );
}

#[test]
fn mipmaps_filter_minified_textures() {
    use ackee_asset::{ImageData, MeshData};
    use ackee_render::TextureOptions;
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    // A one-texel checkerboard, repeated so that each pixel covers dozens of texels.
    let checker = ImageData {
        width: 16,
        height: 16,
        rgba8: (0..256)
            .flat_map(|i| {
                let v = if (i % 16 + i / 16) % 2 == 0 { 255 } else { 0 };
                [v, v, v, 255]
            })
            .collect(),
    };
    let plane = MeshData::plane(4.0, 64.0);
    let spread = |renderer: &mut Renderer, options: TextureOptions| {
        let texture = renderer.upload_texture_with(&checker, options);
        let material = MaterialDesc {
            base_color_texture: Some(texture.into()),
            roughness: 1.0,
            ..Default::default()
        };
        let image = render_plane(renderer, &plane, material, Vec3::NEG_Y);
        let values: Vec<u32> = (24..40)
            .flat_map(|y| (24..40).map(move |x| (x, y)))
            .map(|(x, y)| brightness(image.pixel(x, y)))
            .collect();
        values.iter().max().unwrap() - values.iter().min().unwrap()
    };
    let aliased = spread(&mut renderer, TextureOptions::SPRITE);
    let filtered = spread(&mut renderer, TextureOptions::COLOR);
    assert!(
        aliased > 150,
        "without mipmaps the checkerboard aliases: {aliased}"
    );
    assert!(
        filtered < 30,
        "with mipmaps it averages to grey: {filtered}"
    );
}

#[test]
fn cooked_textures_render_like_their_images_with_or_without_bc_support() {
    use ackee_asset::{CookedTexture, ImageData, MeshData, TextureUsage};
    use ackee_render::{ColorSpace, TextureOptions};
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    // Soft color bands, so block compression can represent them closely.
    let image = ImageData {
        width: 32,
        height: 32,
        rgba8: (0..32 * 32)
            .flat_map(|i| [(i % 32 * 8) as u8, (i / 32 * 8) as u8, 96, 255])
            .collect(),
    };
    let color = TextureUsage {
        color: true,
        ..Default::default()
    };
    let bc7 = CookedTexture::cook(&image, color, true);
    let plane = MeshData::plane(4.0, 1.0);
    let render = |renderer: &mut Renderer, texture| {
        let material = MaterialDesc {
            base_color_texture: Some(texture),
            roughness: 1.0,
            ..Default::default()
        };
        render_plane(renderer, &plane, material, Vec3::NEG_Y)
    };
    let difference = |a: &ackee_asset::ImageData, b: &ackee_asset::ImageData| {
        a.rgba8
            .iter()
            .zip(&b.rgba8)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap()
    };

    let source = renderer.upload_texture_with(&image, TextureOptions::COLOR);
    let reference = render(&mut renderer, source.into());
    let compressed = renderer.caps().compressed_textures;
    let uploaded = renderer.upload_cooked_texture(&bc7, ColorSpace::Srgb);
    let from_bc7 = render(&mut renderer, uploaded.into());
    assert!(
        difference(&reference, &from_bc7) <= 16,
        "BC7 (compressed: {compressed})"
    );

    renderer.set_compressed_textures(false).unwrap();
    let decoded = renderer.upload_cooked_texture(&bc7, ColorSpace::Srgb);
    let from_decoded = render(&mut renderer, decoded.into());
    if compressed {
        assert!(renderer.set_compressed_textures(true).is_ok());
        // Hardware and CPU decoding of the same blocks agree closely.
        assert!(difference(&from_bc7, &from_decoded) <= 2);
    } else {
        assert!(renderer.set_compressed_textures(true).is_err());
    }

    // An uncompressed cooked texture is exactly the image with its mip chain.
    let exact = CookedTexture::cook(&image, color, false);
    let exact = renderer.upload_cooked_texture(&exact, ColorSpace::Srgb);
    assert!(render(&mut renderer, exact.into()).rgba8 == reference.rgba8);
}

#[test]
fn bc5_normal_maps_shade_like_rgb_normal_maps() {
    use ackee_asset::{CookedTexture, MeshData, TextureUsage};
    use ackee_render::{ColorSpace, TextureOptions};
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    let tilted = ackee_asset::ImageData {
        width: 4,
        height: 4,
        rgba8: [51, 128, 230, 255].repeat(16),
    };
    let normal = TextureUsage {
        normal: true,
        ..Default::default()
    };
    let bc5 = CookedTexture::cook(&tilted, normal, true);
    let plane = MeshData::plane(4.0, 1.0);
    let light = Vec3::new(1.0, -1.0, 0.0);
    let shade = |renderer: &mut Renderer, texture: ackee_core::Handle<ackee_render::GpuTexture>| {
        let material = MaterialDesc {
            base_color: [0.2, 0.2, 0.2, 1.0],
            roughness: 1.0,
            normal_texture: Some(texture.into()),
            ..Default::default()
        };
        brightness(render_plane(renderer, &plane, material, light).pixel(32, 32))
    };
    let rgb = renderer.upload_texture_with(&tilted, TextureOptions::DATA);
    let rgb = shade(&mut renderer, rgb);
    let bc5 = renderer.upload_cooked_texture(&bc5, ColorSpace::Linear);
    let bc5 = shade(&mut renderer, bc5);
    assert!(rgb.abs_diff(bc5) <= 6, "RGB {rgb} vs BC5 {bc5}");
}

/// Renders `objects` (mesh, material, transform) seen from (0, 0, 5) looking at the origin,
/// lit from the camera's side without shadows unless `shadows`.
fn render_objects(
    renderer: &mut Renderer,
    objects: &[(
        ackee_core::Handle<ackee_render::GpuMesh>,
        MaterialDesc,
        Transform,
    )],
    light: Vec3,
    shadows: bool,
) -> ackee_asset::ImageData {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(light, Vec3::Y),
        DirectionalLight {
            shadows,
            ..Default::default()
        },
    ));
    let mut materials = Vec::new();
    for (mesh, material, transform) in objects {
        let material = renderer.create_material(*material);
        materials.push(material);
        world.spawn_bundle((
            *transform,
            MeshRenderer {
                mesh: *mesh,
                material,
            },
        ));
    }
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    for material in materials {
        renderer.remove_material(material);
    }
    image
}

/// A unit quad in the XY plane facing +Z.
fn quad() -> ackee_asset::MeshData {
    let mut mesh = ackee_asset::MeshData::plane(1.0, 1.0);
    for p in &mut mesh.positions {
        *p = [p[0], -p[2], 0.0];
    }
    mesh.normals = vec![[0.0, 0.0, 1.0]; 4];
    mesh.generate_tangents();
    mesh
}

#[test]
fn unlit_materials_ignore_lighting() {
    use ackee_render::MaterialTemplate;
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    let quad = renderer.upload_mesh(&quad());
    let unlit = MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [0.2, 0.4, 0.1, 1.0],
        ..Default::default()
    };
    let lit = MaterialDesc {
        template: MaterialTemplate::Lit,
        ..unlit
    };
    let scale = Transform::default().with_scale(Vec3::splat(3.0));
    let center = |renderer: &mut Renderer, material, light| {
        render_objects(renderer, &[(quad, material, scale)], light, false).pixel(32, 32)
    };
    let (front, back) = (Vec3::NEG_Z, Vec3::Z);
    assert_eq!(
        center(&mut renderer, unlit, front),
        center(&mut renderer, unlit, back),
        "unlit color doesn't depend on the light"
    );
    assert_ne!(
        center(&mut renderer, lit, front),
        center(&mut renderer, lit, back)
    );
}

#[test]
fn masked_materials_cut_out_texels_and_their_shadows() {
    use ackee_asset::{ImageData, MeshData};
    use ackee_render::{MaterialTemplate, TextureOptions};
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    // Left half opaque, right half transparent.
    let half = renderer.upload_texture_with(
        &ImageData {
            width: 2,
            height: 1,
            rgba8: vec![255, 255, 255, 255, 255, 255, 255, 0],
        },
        TextureOptions::SPRITE,
    );
    let quad = renderer.upload_mesh(&quad());
    let masked = MaterialDesc {
        template: MaterialTemplate::Masked,
        base_color_texture: Some(half.into()),
        roughness: 1.0,
        ..Default::default()
    };
    let scale = Transform::default().with_scale(Vec3::splat(3.0));
    let image = render_objects(&mut renderer, &[(quad, masked, scale)], Vec3::NEG_Z, false);
    assert!(brightness(image.pixel(22, 32)) > 60, "opaque half is drawn");
    // Only a little bloom from the opaque half reaches the cut-out half.
    let cut = brightness(image.pixel(42, 32));
    assert!(cut < 30, "transparent half is cut out: {cut}");

    // A masked occluder only shadows the floor under its opaque half.
    let floor = renderer.upload_mesh(&MeshData::plane(20.0, 1.0));
    let white = MaterialDesc {
        roughness: 1.0,
        ..Default::default()
    };
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 12.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            fov_y_radians: 40f32.to_radians(),
            ..Default::default()
        },
    ));
    // The light travels towards +X and down at 45 degrees.
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(1.0, -1.0, 0.0), Vec3::Y),
        DirectionalLight::default(),
    ));
    let floor_material = renderer.create_material(white);
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: floor_material,
        },
    ));
    // The quad lies flat 2 m above the floor over x in [-2, 2], opaque where x < 0. Its
    // opaque half shadows the floor at x in [0, 2], seen through its cut-out half; the
    // cut-out half casts nothing onto x in [2, 4].
    let masked_material = renderer.create_material(masked);
    world.spawn_bundle((
        Transform {
            rotation: ackee_core::math::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            ..Transform::from_xyz(0.0, 2.0, 0.0).with_scale(Vec3::splat(4.0))
        },
        MeshRenderer {
            mesh: quad,
            material: masked_material,
        },
    ));
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    // Floor x projects to 32 + x / (12 tan 20deg) * 32.
    let floor_at = |x: f32| {
        brightness(image.pixel(
            (32.0 + x / (12.0 * 20f32.to_radians().tan()) * 32.0) as u32,
            32,
        ))
    };
    let (open, under_opaque, under_cutout) = (floor_at(-3.0), floor_at(1.0), floor_at(3.0));
    assert!(
        under_opaque + 60 < open,
        "the opaque half casts a shadow: {under_opaque} vs {open}"
    );
    assert!(
        under_cutout.abs_diff(open) <= 10,
        "the cut-out half doesn't: {under_cutout} vs {open}"
    );
}

#[test]
fn transparent_materials_blend_back_to_front() {
    use ackee_render::MaterialTemplate;
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    let quad = renderer.upload_mesh(&quad());
    let glass = |color: [f32; 3]| MaterialDesc {
        template: MaterialTemplate::Transparent,
        base_color: [0.0, 0.0, 0.0, 0.5],
        emissive: color,
        metallic: 0.0,
        roughness: 1.0,
        ..Default::default()
    };
    let (red, blue) = (glass([0.6, 0.0, 0.0]), glass([0.0, 0.0, 0.6]));
    let near = Transform::from_xyz(0.0, 0.0, 1.0).with_scale(Vec3::splat(2.0));
    let far = Transform::default().with_scale(Vec3::splat(2.0));
    let light = Vec3::NEG_Z;
    // Listed in either order, the nearer quad (red) blends over the farther one.
    let a = render_objects(
        &mut renderer,
        &[(quad, red, near), (quad, blue, far)],
        light,
        false,
    );
    let b = render_objects(
        &mut renderer,
        &[(quad, blue, far), (quad, red, near)],
        light,
        false,
    );
    assert_eq!(
        a.pixel(32, 32),
        b.pixel(32, 32),
        "sorted, not in world order"
    );
    let p = a.pixel(32, 32);
    assert!(
        p[0] > p[2] && p[2] > 10,
        "red over half-covered blue: {p:?}"
    );

    // A transparent surface doesn't hide what's behind it.
    let opaque = MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [0.0, 1.0, 0.0, 1.0],
        ..Default::default()
    };
    let over = render_objects(
        &mut renderer,
        &[(quad, red, near), (quad, opaque, far)],
        light,
        false,
    )
    .pixel(32, 32);
    assert!(
        over[1] > 100 && over[0] > 40,
        "green shows through red: {over:?}"
    );
}

#[test]
fn double_sided_materials_draw_back_faces() {
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    let quad = renderer.upload_mesh(&quad());
    let one_sided = MaterialDesc {
        base_color: [0.8, 0.8, 0.8, 1.0],
        roughness: 1.0,
        ..Default::default()
    };
    let two_sided = MaterialDesc {
        double_sided: true,
        ..one_sided
    };
    // Turned away from the camera.
    let away = Transform {
        rotation: ackee_core::math::Quat::from_rotation_y(std::f32::consts::PI),
        ..Transform::default().with_scale(Vec3::splat(3.0))
    };
    let light = Vec3::NEG_Z;
    let hidden = render_objects(&mut renderer, &[(quad, one_sided, away)], light, false);
    let shown = render_objects(&mut renderer, &[(quad, two_sided, away)], light, false);
    assert_eq!(
        brightness(hidden.pixel(32, 32)),
        brightness(hidden.pixel(0, 0))
    );
    // The back face is lit as if it faced the camera: the light travels towards -Z, onto it.
    assert!(
        brightness(shown.pixel(32, 32)) > 150,
        "{:?}",
        shown.pixel(32, 32)
    );
}
