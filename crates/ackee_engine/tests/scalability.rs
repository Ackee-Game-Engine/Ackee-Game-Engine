//! The scalability settings as a game meets them (ADR 0071): `mesh_quality` and
//! `texture_quality` decide what a scene load uploads, a scene loaded after either changed
//! lets go of what the old one decided, and a player's settings from an earlier run are in
//! force before the first scene loads anything.
//!
//! Needs a GPU for the uploads; skips (and says so) without one, unless `ACKEE_REQUIRE_GPU=1` is
//! set.

use std::path::{Path, PathBuf};

use ackee_engine::asset::{
    ImageData, MaterialData, MeshData, ModelData, Primitive, TextureData, TextureRef, export_glb,
};
use ackee_engine::game::{clear_scene, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::{MeshLods, RenderError, Scalability};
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

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// A one-primitive model of `mesh`, its material sampling a `size`-square picture.
fn model(mesh: MeshData, size: u32) -> Vec<u8> {
    let mut data = ModelData::default();
    data.images.push(TextureData::Image(ImageData {
        width: size,
        height: size,
        rgba8: (0..size * size * 4).map(|i| (i % 251) as u8).collect(),
    }));
    data.materials.push(MaterialData {
        name: Some("Rock".into()),
        base_color_texture: Some(TextureRef {
            image: 0,
            uv_set: 0,
        }),
        ..Default::default()
    });
    data.primitives
        .push(Primitive::new(mesh, Some(0), IDENTITY));
    export_glb(&data)
}

/// A rock of three levels, each with a 2048 texture, in a scratch asset directory.
fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/scalability")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(
        dir.join("models/rock.glb"),
        model(MeshData::sphere(1.0, 64, 32), 2048),
    )
    .unwrap();
    std::fs::write(
        dir.join("models/rock_lod1.glb"),
        model(MeshData::sphere(1.0, 16, 8), 2048),
    )
    .unwrap();
    std::fs::write(
        dir.join("models/rock_lod2.glb"),
        model(MeshData::sphere(1.0, 6, 3), 2048),
    )
    .unwrap();
    std::fs::write(
        dir.join("models/rock.glb.model.ron"),
        r#"(lods: [
            (screen_size: 0.4),
            (model: Some("models/rock_lod1.glb"), screen_size: 0.15),
            (model: Some("models/rock_lod2.glb"), screen_size: 0.0),
        ])"#,
    )
    .unwrap();
    dir
}

const SCENE: &str = r#"(entities: [(name: Some("Rock"), mesh: Some(Gltf("models/rock.glb")))])"#;

fn load(world: &mut World, dir: &Path) {
    let file = SceneFile::parse(SCENE, &dir.join("level.ron")).unwrap();
    spawn_scene(world, &file, dir).unwrap();
}

fn rock(world: &World) -> Entity {
    world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == "Rock")
        .map(|(e, _)| e)
        .expect("the rock")
}

/// The rock's own mesh's triangles, how many levels it has, and its texture's size.
fn rock_state(world: &World) -> (u32, usize, (u32, u32)) {
    let rock = rock(world);
    let renderer = world.resource::<Renderer>().unwrap();
    let drawn = world.get::<MeshRenderer>(rock).unwrap();
    let levels = world
        .get::<MeshLods>(rock)
        .map_or(1, |lods| lods.levels.len());
    let texture = renderer
        .material_desc(drawn.material)
        .unwrap()
        .base_color_texture
        .expect("the rock's texture")
        .texture;
    (
        renderer.mesh_triangles(drawn.mesh).unwrap(),
        levels,
        renderer.texture_size(texture).unwrap(),
    )
}

#[test]
fn the_qualities_decide_what_a_scene_load_uploads() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets("qualities");
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    load(&mut world, &dir);
    let (fine, levels, size) = rock_state(&world);
    assert_eq!(levels, 3, "every level");
    assert_eq!(size, (2048, 2048), "the texture as authored");

    // Low: the second level and a 1024 cap. Nothing changes until the next scene load...
    world
        .resource_mut::<Renderer>()
        .unwrap()
        .set_scalability(Scalability {
            texture_quality: 2,
            mesh_quality: 2,
            ..Default::default()
        });
    assert_eq!(
        rock_state(&world).0,
        fine,
        "the scene already loaded stands"
    );
    // ...which loads the rock from its second level, with its texture at 1024.
    clear_scene(&mut world);
    load(&mut world, &dir);
    let (coarse, levels, size) = rock_state(&world);
    assert!(
        coarse < fine,
        "the finest level is not loaded: {coarse} of {fine}"
    );
    assert_eq!(levels, 2, "the second and third levels are left");
    assert_eq!(size, (1024, 1024), "the texture capped at 1024");

    // Back to everything at the next load.
    world
        .resource_mut::<Renderer>()
        .unwrap()
        .set_scalability(Scalability::default());
    clear_scene(&mut world);
    load(&mut world, &dir);
    let (again, levels, size) = rock_state(&world);
    assert_eq!((again, levels, size), (fine, 3, (2048, 2048)));
}

/// `mesh_quality` 1 loads from the second level only where the finest is heavy: the rock's
/// 4,000 triangles are not, so it loads whole.
#[test]
fn a_light_model_loads_whole_at_mesh_quality_one() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_scalability(Scalability {
        mesh_quality: 1,
        ..Default::default()
    });
    let dir = assets("light");
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    load(&mut world, &dir);
    assert_eq!(rock_state(&world).1, 3, "under the heavy line: every level");
}

/// A player's settings from an earlier run (`scalability.<name>` in their settings) are given to
/// the renderer before the first scene loads, and a setting made by name is kept there.
#[test]
fn the_players_settings_are_in_force_before_the_first_load() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets("restored");
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    let mut settings = ackee_engine::scene::PlayerSettings::default();
    settings
        .values
        .insert("scalability.texture_quality".into(), 3.0);
    settings.values.insert("scalability.lod_bias".into(), 1.5);
    settings
        .values
        .insert("scalability.particle_density".into(), 0.5);
    world.insert_resource(settings);
    load(&mut world, &dir);
    let renderer = world.resource::<Renderer>().unwrap();
    assert_eq!(renderer.scalability().texture_quality, 3);
    assert_eq!(renderer.scalability().lod_bias, 1.5);
    assert_eq!(renderer.scalability().particle_density, 0.5);
    assert_eq!(
        rock_state(&world).2,
        (512, 512),
        "loaded under the player's cap"
    );
}
