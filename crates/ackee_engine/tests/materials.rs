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
    ackee_engine::render::insert_renderer(&mut world, renderer);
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

#[test]
fn entities_share_materials_and_material_files_hot_reload() {
    use ackee_engine::game::{despawn_entity, reload_changed_render_assets};
    use ackee_engine::render::MaterialTemplate;

    let dir = std::env::temp_dir().join(format!("ackee-material-files-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("materials")).unwrap();
    let glass = dir.join("materials/glass.material.ron");
    std::fs::write(
        &glass,
        "(template: Transparent, base_color: (0.5, 0.8, 1.0, 0.4))",
    )
    .unwrap();
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let robot = format!(
        "Gltf(\"{}/../../samples/demo_assets/models/robot.gltf\")",
        env!("CARGO_MANIFEST_DIR").replace('\\', "/")
    );
    let scene = format!(
        r#"(entities: [
    (name: Some("GlassA"), mesh: Some(Cube), material: Some((asset: Some("materials/glass.material.ron")))),
    (name: Some("GlassB"), mesh: Some(Sphere), material: Some((asset: Some("materials/glass.material.ron")))),
    (name: Some("RedA"), mesh: Some(Cube), material: Some((base_color: (1.0, 0.0, 0.0, 1.0)))),
    (name: Some("RedB"), mesh: Some(Cube), material: Some((base_color: (1.0, 0.0, 0.0, 1.0)))),
    (name: Some("Blue"), mesh: Some(Cube), material: Some((base_color: (0.0, 0.0, 1.0, 1.0)))),
    (name: Some("Robot"), mesh: Some({robot})),
])"#
    );
    let file = SceneFile::parse(&scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_scene(&mut world, &file, &dir).unwrap();

    let entity = |world: &World, name: &str| {
        world
            .query_ref::<(Entity, &ackee_engine::scene::Name)>()
            .find(|(_, n)| n.0 == name)
            .map(|(e, _)| e)
            .unwrap()
    };
    let material_of = |world: &World, name: &str| {
        let e = entity(world, name);
        world
            .get::<MeshRenderer>(e)
            .map(|r| r.material)
            .or_else(|| {
                world
                    .get::<ackee_engine::render::SkinnedMeshRenderer>(e)
                    .map(|r| r.material)
            })
            .unwrap()
    };
    assert_eq!(material_of(&world, "GlassA"), material_of(&world, "GlassB"));
    assert_eq!(material_of(&world, "RedA"), material_of(&world, "RedB"));
    assert_ne!(material_of(&world, "RedA"), material_of(&world, "Blue"));
    let renderer = world.resource::<Renderer>().unwrap();
    assert_eq!(
        renderer.material_count(),
        4,
        "glass, red, blue and the robot's"
    );
    let glass_desc = *renderer
        .material_desc(material_of(&world, "GlassA"))
        .unwrap();
    assert_eq!(glass_desc.template, MaterialTemplate::Transparent);
    // Without a scene material, the robot uses its glTF material's factors.
    let robot_desc = renderer
        .material_desc(material_of(&world, "Robot"))
        .unwrap();
    assert_eq!((robot_desc.metallic, robot_desc.roughness), (0.3, 0.5));

    // A material is freed with its last user.
    let red_a = entity(&world, "RedA");
    let red = material_of(&world, "RedA");
    despawn_entity(&mut world, red_a);
    assert_eq!(world.resource::<Renderer>().unwrap().material_count(), 4);
    let red_b = entity(&world, "RedB");
    despawn_entity(&mut world, red_b);
    let renderer = world.resource::<Renderer>().unwrap();
    assert_eq!(renderer.material_count(), 3);
    assert!(renderer.material_desc(red).is_none());

    // Editing the material file updates every entity using it.
    std::fs::write(
        &glass,
        "(template: Masked, base_color: (1.0, 1.0, 0.0, 1.0))",
    )
    .unwrap();
    std::fs::File::options()
        .write(true)
        .open(&glass)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    reload_changed_render_assets(&mut world);
    let renderer = world.resource::<Renderer>().unwrap();
    let reloaded = renderer
        .material_desc(material_of(&world, "GlassB"))
        .unwrap();
    assert_eq!(reloaded.template, MaterialTemplate::Masked);
    assert_eq!(reloaded.base_color, [1.0, 1.0, 0.0, 1.0]);

    std::fs::remove_dir_all(&dir).unwrap();
}

/// `view_model` and `cast_shadows` on a scene material reach the renderer's material, and a
/// material that says neither keeps the renderer's defaults (casts, is part of the world).
#[test]
fn view_model_and_cast_shadows_reach_the_renderer() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("ackee-view-model-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let scene = r#"(entities: [
    (name: Some("Gun"), mesh: Some(Cube), material: Some((view_model: true))),
    (name: Some("Lamp"), mesh: Some(Cube), material: Some((template: Unlit, cast_shadows: Some(false)))),
    (name: Some("Crate"), mesh: Some(Cube), material: Some((roughness: 0.9))),
])"#;
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_scene(&mut world, &file, &dir).unwrap();
    let desc = |name: &str| {
        let entity = world
            .query_ref::<(Entity, &ackee_engine::scene::Name)>()
            .find(|(_, n)| n.0 == name)
            .map(|(e, _)| e)
            .unwrap();
        let material = world.get::<MeshRenderer>(entity).unwrap().material;
        *world
            .resource::<Renderer>()
            .unwrap()
            .material_desc(material)
            .unwrap()
    };
    let gun = desc("Gun");
    assert!(gun.view_model);
    assert!(
        gun.cast_shadows,
        "the renderer drops a view model's shadow itself"
    );
    let lamp = desc("Lamp");
    assert!(!lamp.cast_shadows && !lamp.view_model);
    let crate_ = desc("Crate");
    assert!(crate_.cast_shadows && !crate_.view_model);
    std::fs::remove_dir_all(&dir).unwrap();
}
