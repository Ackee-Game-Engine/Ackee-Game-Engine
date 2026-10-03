//! A scene that replaces another frees what only the old one used
//! ([`free_unused_render_assets`]): a campaign's GPU memory is what the current mission
//! needs, not every mission played. What both scenes use stays loaded, and a scene loaded
//! again uploads afresh.
//!
//! Needs a GPU for the uploads; skips (and says so) without one, unless `ACKEE_REQUIRE_GPU=1` is
//! set.

use std::path::{Path, PathBuf};

use ackee_engine::asset::{
    ImageData, MaterialData, MeshData, ModelData, Primitive, TextureData, TextureRef, export_glb,
};
use ackee_engine::game::{clear_scene, free_unused_render_assets, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::{GpuMesh, GpuTexture, MeshLods, RenderError};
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

/// A one-primitive model of `mesh`, its material sampling a picture of its own `seed`.
fn model(mesh: MeshData, seed: u8) -> Vec<u8> {
    let size = 64;
    let mut data = ModelData::default();
    data.images.push(TextureData::Image(ImageData {
        width: size,
        height: size,
        rgba8: (0..size * size * 4)
            .map(|i| (i % 251) as u8 ^ seed)
            .collect(),
    }));
    data.materials.push(MaterialData {
        name: Some("Surface".into()),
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

/// A rock with two levels of detail, a crate and a lamp, in a scratch asset directory.
fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/scene_assets")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    let write = |file: &str, bytes: Vec<u8>| std::fs::write(dir.join(file), bytes).unwrap();
    write("models/rock.glb", model(MeshData::sphere(1.0, 32, 16), 1));
    write(
        "models/rock_lod1.glb",
        model(MeshData::sphere(1.0, 8, 4), 2),
    );
    std::fs::write(
        dir.join("models/rock.glb.model.ron"),
        r#"(lods: [
            (screen_size: 0.2),
            (model: Some("models/rock_lod1.glb"), screen_size: 0.0),
        ])"#,
    )
    .unwrap();
    write("models/crate.glb", model(MeshData::cube(1.0), 3));
    write("models/lamp.glb", model(MeshData::sphere(0.2, 8, 4), 4));
    dir
}

/// The quarry has the rock and the lamp; the yard the crate and the lamp.
const QUARRY: &str = r#"(entities: [
    (name: Some("Rock"), mesh: Some(Gltf("models/rock.glb"))),
    (name: Some("Lamp"), mesh: Some(Gltf("models/lamp.glb"))),
])"#;
const YARD: &str = r#"(entities: [
    (name: Some("Crate"), mesh: Some(Gltf("models/crate.glb"))),
    (name: Some("Lamp"), mesh: Some(Gltf("models/lamp.glb"))),
])"#;

/// Replaces whatever scene is loaded with `scene`, as a mission load does.
fn load(world: &mut World, dir: &Path, scene: &str) {
    clear_scene(world);
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    spawn_scene(world, &file, dir).unwrap();
    free_unused_render_assets(world);
}

/// An entity's meshes (its own and its levels') and its texture.
fn uploads(world: &World, name: &str) -> (Vec<Handle<GpuMesh>>, Handle<GpuTexture>) {
    let entity = world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no {name}"));
    let drawn = world.get::<MeshRenderer>(entity).unwrap();
    let mut meshes = vec![drawn.mesh];
    if let Some(lods) = world.get::<MeshLods>(entity) {
        meshes.extend(lods.levels.iter().map(|level| level.mesh));
    }
    meshes.sort_unstable_by_key(|mesh| mesh.to_bits());
    meshes.dedup();
    let texture = world
        .resource::<Renderer>()
        .unwrap()
        .material_desc(drawn.material)
        .unwrap()
        .base_color_texture
        .expect("a texture")
        .texture;
    (meshes, texture)
}

/// Whether an entity's uploads are all still on the GPU; panics if only some are.
fn resident(world: &World, (meshes, texture): &(Vec<Handle<GpuMesh>>, Handle<GpuTexture>)) -> bool {
    let renderer = world.resource::<Renderer>().unwrap();
    let meshes_left = meshes
        .iter()
        .filter(|&&mesh| renderer.mesh_triangles(mesh).is_some())
        .count();
    let texture_left = renderer.texture_size(*texture).is_some();
    assert!(
        (meshes_left == 0 && !texture_left) || (meshes_left == meshes.len() && texture_left),
        "partly resident: {meshes_left} of {} meshes, texture {texture_left}",
        meshes.len()
    );
    texture_left
}

fn draw(world: &mut World) {
    world
        .resource_scope::<Renderer, _>(|world, renderer| renderer.render_world(world))
        .expect("the frame draws");
}

#[test]
fn a_new_scene_frees_what_only_the_old_one_used() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets("freed");
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);

    load(&mut world, &dir, QUARRY);
    draw(&mut world);
    let rock = uploads(&world, "Rock");
    let lamp = uploads(&world, "Lamp");
    assert_eq!(
        rock.0.len(),
        2,
        "the rock's mesh, which is its first level, and its second"
    );
    assert!(resident(&world, &rock) && resident(&world, &lamp));

    // The yard: the rock goes, its levels and texture with it; the lamp both use stays, as
    // the same upload.
    load(&mut world, &dir, YARD);
    draw(&mut world);
    assert!(!resident(&world, &rock), "the rock is freed");
    assert!(resident(&world, &lamp), "the lamp stays");
    assert_eq!(uploads(&world, "Lamp"), lamp, "and is not uploaded again");
    let crate_ = uploads(&world, "Crate");
    assert!(resident(&world, &crate_));

    // Back to the quarry: the rock is uploaded afresh and draws; the crate goes in turn.
    load(&mut world, &dir, QUARRY);
    draw(&mut world);
    assert!(resident(&world, &uploads(&world, "Rock")));
    assert!(!resident(&world, &crate_), "the crate is freed");
    assert_eq!(uploads(&world, "Lamp"), lamp);
}
