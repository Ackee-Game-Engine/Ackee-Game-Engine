//! A model's levels of detail as a scene loads them: a level's own material, and levels that
//! are the whole model -- every primitive of it, each wearing its own material.
//!
//! The models are written into a scratch asset directory as `.glb` files with
//! `ackee_asset::export_glb`: a "tree" of two primitives (a trunk and a crown, each its own
//! material), a coarser tree of two primitives in darker materials, and a one-primitive shell.
//! Needs a GPU for the materials; skips (and says so) without one, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::{Path, PathBuf};

use ackee_engine::asset::{MaterialData, MeshData, ModelData, Primitive, export_glb};
use ackee_engine::game::{despawn_entity, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::{MeshLods, MeshParts, RenderError};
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

fn material(name: &str, colour: [f32; 4]) -> MaterialData {
    MaterialData {
        name: Some(name.to_owned()),
        base_color_factor: colour,
        ..Default::default()
    }
}

/// A model of these primitives, each with a material of its own.
fn model(primitives: &[(MeshData, &str, [f32; 4])]) -> Vec<u8> {
    let mut data = ModelData::default();
    for (index, (mesh, name, colour)) in primitives.iter().enumerate() {
        data.materials.push(material(name, *colour));
        data.primitives
            .push(Primitive::new(mesh.clone(), Some(index), IDENTITY));
    }
    export_glb(&data)
}

const TRUNK: [f32; 4] = [0.6, 0.3, 0.1, 1.0];
const CROWN: [f32; 4] = [0.1, 0.7, 0.2, 1.0];
const FAR_CROWN: [f32; 4] = [0.05, 0.4, 0.1, 1.0];
const SHELL: [f32; 4] = [0.2, 0.3, 0.2, 1.0];

/// The asset directory: `models/tree.glb` and its levels, and the settings beside it.
fn assets(name: &str, lod_primitives: bool) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/lods")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("materials")).unwrap();
    let trunk = MeshData::cube(0.4);
    let crown = MeshData::sphere(1.0, 24, 12);
    std::fs::write(
        dir.join("models/tree.glb"),
        model(&[(trunk.clone(), "Bark", TRUNK), (crown, "Leaves", CROWN)]),
    )
    .unwrap();
    std::fs::write(
        dir.join("models/tree_lod1.glb"),
        model(&[
            (trunk.clone(), "Bark", TRUNK),
            (MeshData::sphere(1.0, 8, 4), "Leaves", FAR_CROWN),
        ]),
    )
    .unwrap();
    std::fs::write(
        dir.join("models/tree_lod2.glb"),
        model(&[(MeshData::sphere(1.0, 6, 3), "Shell", [1.0; 4])]),
    )
    .unwrap();
    std::fs::write(
        dir.join("materials/shell.material.ron"),
        format!("(base_color: {SHELL:?}, roughness: 1.0)")
            .replace('[', "(")
            .replace(']', ")"),
    )
    .unwrap();
    let settings = format!(
        r#"(lods: [
            (screen_size: 0.4),
            (model: Some("models/tree_lod1.glb"), screen_size: 0.15),
            (model: Some("models/tree_lod2.glb"), screen_size: 0.0,
             material: Some("materials/shell.material.ron")),
        ], lod_primitives: {lod_primitives})"#
    );
    std::fs::write(dir.join("models/tree.glb.model.ron"), settings).unwrap();
    dir
}

fn world_with(dir: &Path, renderer: Renderer) -> World {
    let scene = r#"(entities: [(name: Some("Tree"), mesh: Some(Gltf("models/tree.glb")))])"#;
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_scene(&mut world, &file, dir).unwrap();
    world
}

fn tree(world: &World) -> Entity {
    world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == "Tree")
        .map(|(e, _)| e)
        .expect("the tree")
}

fn colour(world: &World, material: Handle<ackee_engine::render::Material>) -> [f32; 4] {
    world
        .resource::<Renderer>()
        .unwrap()
        .material_desc(material)
        .unwrap()
        .base_color
}

#[test]
fn each_level_is_the_whole_model_and_the_last_wears_its_own_material() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets("whole", true);
    let mut world = world_with(&dir, renderer);
    let tree = tree(&world);
    let lods = world
        .get::<MeshLods>(tree)
        .expect("the tree has levels")
        .clone();
    let parts = world.get::<MeshParts>(tree).expect("the crown").clone();
    assert_eq!(lods.levels.len(), 3);
    assert_eq!(
        lods.level_parts.len(),
        3,
        "every level has its further primitives"
    );
    // The model itself: the entity's own crown.
    assert_eq!(lods.level_parts[0], parts.parts);
    assert_eq!(colour(&world, lods.level_parts[0][0].material), CROWN);
    // The middle level's crown is its own, in its own material.
    assert_eq!(lods.level_parts[1].len(), 1);
    assert_ne!(lods.level_parts[1][0].mesh, parts.parts[0].mesh);
    assert_eq!(colour(&world, lods.level_parts[1][0].material), FAR_CROWN);
    // The shell is one primitive, and wears the level's material file.
    assert!(lods.level_parts[2].is_empty());
    // The model itself wears the entity's material; a level of its own file wears that file's
    // own material for its first primitive.
    assert_eq!(lods.levels[0].material, None);
    let middle = lods.levels[1]
        .material
        .expect("the middle level's own material");
    assert_eq!(colour(&world, middle), TRUNK);
    let shell = lods.levels[2].material.expect("the shell's own material");
    assert_eq!(colour(&world, shell), SHELL);

    // Despawning gives every one of those materials back: none of them is left alive.
    let held = [shell, middle, lods.level_parts[1][0].material];
    assert!(despawn_entity(&mut world, tree));
    let renderer = world.resource::<Renderer>().unwrap();
    for material in held {
        assert!(
            renderer.material_desc(material).is_none(),
            "a level's material is freed with the model"
        );
    }
}

#[test]
fn without_lod_primitives_the_crown_stays_and_only_the_material_is_new() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets("first_only", false);
    let world = world_with(&dir, renderer);
    let tree = tree(&world);
    let lods = world.get::<MeshLods>(tree).expect("the tree has levels");
    assert!(
        lods.level_parts.is_empty(),
        "the further primitives draw at every level, as they always did"
    );
    assert_eq!(
        lods.levels[1].material, None,
        "a level without a material file wears the entity's, as it always did"
    );
    let shell = lods.levels[2].material.expect("the shell's own material");
    assert_eq!(colour(&world, shell), SHELL);
}

/// A character whose levels are whole (`lod_primitives` in its file): each level has its own
/// further primitives, dressed by the character's materials, and a level with fewer
/// primitives than the model is kept rather than skipped.
#[test]
fn a_character_whose_levels_are_whole() {
    use ackee_engine::asset::test_human::{TestHumanOptions, test_human, test_human_glb};
    use ackee_engine::render::SkinnedMeshRenderer;
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/lods/character");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    let options = TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    };
    std::fs::write(dir.join("models/human.glb"), test_human_glb(options)).unwrap();
    // The coarse level keeps the body and two more primitives.
    let mut coarse = test_human(options);
    coarse.primitives.truncate(3);
    std::fs::write(dir.join("models/human_lod1.glb"), export_glb(&coarse)).unwrap();
    std::fs::write(
        dir.join("human.character.ron"),
        r#"(model: "models/human.glb", lods: [(model: "models/human_lod1.glb", screen_height: 0.3)], lod_primitives: true)"#,
    )
    .unwrap();
    let scene =
        r#"(entities: [(name: Some("Tree"), character: Some((asset: "human.character.ron")))])"#;
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_scene(&mut world, &file, &dir).unwrap();
    let figure = tree(&world);
    assert!(world.get::<SkinnedMeshRenderer>(figure).is_some());
    let lods = world
        .get::<MeshLods>(figure)
        .expect("the character has levels");
    let parts = world.get::<MeshParts>(figure).expect("the figure's parts");
    assert_eq!(
        lods.levels.len(),
        2,
        "the level with fewer primitives is kept"
    );
    assert_eq!(lods.level_parts.len(), 2);
    assert_eq!(lods.level_parts[0], parts.parts);
    assert_eq!(
        lods.level_parts[1].len(),
        2,
        "the coarse level's own two further primitives"
    );
    // Dressed as the model's same primitives are: the same glTF material, read out of the
    // level's own file (a render material of the level's, as the model path is in its key).
    assert_eq!(
        colour(&world, lods.level_parts[1][0].material),
        colour(&world, parts.parts[0].material)
    );
    assert_ne!(lods.level_parts[1][0].mesh, parts.parts[0].mesh);
}

/// A model with one primitive whose material samples `image`.
fn textured(image: &ackee_engine::asset::ImageData) -> Vec<u8> {
    let mut data = ModelData::default();
    data.images
        .push(ackee_engine::asset::TextureData::Image(image.clone()));
    data.materials.push(MaterialData {
        name: Some("Atlas".into()),
        base_color_texture: Some(ackee_engine::asset::TextureRef {
            image: 0,
            uv_set: 0,
        }),
        ..Default::default()
    });
    data.primitives
        .push(Primitive::new(MeshData::cube(1.0), Some(0), IDENTITY));
    export_glb(&data)
}

/// Two models carrying the same picture share one GPU texture; a third with another picture
/// has its own (E6: a kit's atlas exported into every piece is uploaded once).
#[test]
fn models_with_the_same_picture_share_one_texture() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/lods/shared_textures");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    let picture = |seed: u8| ackee_engine::asset::ImageData {
        width: 16,
        height: 16,
        rgba8: (0..16 * 16 * 4)
            .map(|i| (i as u8).wrapping_mul(seed))
            .collect(),
    };
    std::fs::write(dir.join("models/a.glb"), textured(&picture(3))).unwrap();
    std::fs::write(dir.join("models/b.glb"), textured(&picture(3))).unwrap();
    std::fs::write(dir.join("models/c.glb"), textured(&picture(7))).unwrap();
    let scene = r#"(entities: [
        (name: Some("A"), mesh: Some(Gltf("models/a.glb"))),
        (name: Some("B"), mesh: Some(Gltf("models/b.glb"))),
        (name: Some("C"), mesh: Some(Gltf("models/c.glb"))),
    ])"#;
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_scene(&mut world, &file, &dir).unwrap();
    let texture = |name: &str| {
        let entity = world
            .query_ref::<(Entity, &ackee_engine::scene::Name)>()
            .find(|(_, n)| n.0 == name)
            .map(|(e, _)| e)
            .unwrap();
        let material = world.get::<MeshRenderer>(entity).unwrap().material;
        world
            .resource::<Renderer>()
            .unwrap()
            .material_desc(material)
            .unwrap()
            .base_color_texture
            .expect("the atlas")
            .texture
    };
    assert_eq!(texture("A"), texture("B"), "one picture, one texture");
    assert_ne!(
        texture("A"),
        texture("C"),
        "another picture, another texture"
    );
}

/// `glb` with each of its images moved out to the file `uri` names, as a modeller's export with
/// its textures beside it is.
fn with_image_file(glb: &[u8], uri: &str) -> Vec<u8> {
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let mut json: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    for image in json["images"].as_array_mut().unwrap() {
        *image = serde_json::json!({ "uri": uri });
    }
    let mut text = serde_json::to_vec(&json).unwrap();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let bin = &glb[20 + json_len..];
    let mut out = b"glTF".to_vec();
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&((12 + 8 + text.len() + bin.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(bin);
    out
}

/// Models that name one image file -- a vehicle's parts and their levels of detail, which share
/// their sheets -- draw it as one texture, as a material naming the file would, and the cache
/// keeps their meshes but none of the image's texels (ADR 0161).
#[test]
fn models_naming_one_image_file_share_its_texture_and_keep_no_texels() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/lods/image_files");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    let picture = |seed: u8| ackee_engine::asset::ImageData {
        width: 64,
        height: 64,
        rgba8: (0..64 * 64 * 4)
            .map(|i| (i as u8).wrapping_mul(seed))
            .collect(),
    };
    picture(3).save_png(dir.join("models/sheet.png")).unwrap();
    picture(7).save_png(dir.join("models/other.png")).unwrap();
    let glb = textured(&picture(1));
    for (file, uri) in [
        ("a.glb", "sheet.png"),
        ("b.glb", "sheet.png"),
        ("c.glb", "other.png"),
    ] {
        std::fs::write(dir.join("models").join(file), with_image_file(&glb, uri)).unwrap();
    }
    let scene = r#"(entities: [
        (name: Some("A"), mesh: Some(Gltf("models/a.glb"))),
        (name: Some("B"), mesh: Some(Gltf("models/b.glb"))),
        (name: Some("C"), mesh: Some(Gltf("models/c.glb"))),
        (name: Some("Sheet"), mesh: Some(Cube),
         material: Some((texture: Some("models/sheet.png")))),
    ])"#;
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_scene(&mut world, &file, &dir).unwrap();
    let texture = |name: &str| {
        let entity = world
            .query_ref::<(Entity, &ackee_engine::scene::Name)>()
            .find(|(_, n)| n.0 == name)
            .map(|(e, _)| e)
            .unwrap();
        let material = world.get::<MeshRenderer>(entity).unwrap().material;
        world
            .resource::<Renderer>()
            .unwrap()
            .material_desc(material)
            .unwrap()
            .base_color_texture
            .expect("the sheet")
            .texture
    };
    assert_eq!(texture("A"), texture("B"), "one file, one texture");
    assert_eq!(
        texture("A"),
        texture("Sheet"),
        "the file's own material texture"
    );
    assert_ne!(texture("A"), texture("C"), "another file, another texture");
    let cache = ackee_engine::game::render_cache_memory(&world);
    assert_eq!(cache.models, 3);
    assert!(
        cache.model_mesh_bytes > 0,
        "the meshes stay for the next spawn"
    );
    assert_eq!(cache.model_image_bytes, 0, "the texels are the GPU's alone");
}

/// A model nothing has asked for in a minute's frames is let go of by the render asset cache,
/// its entity still drawn by the mesh the GPU has, and imported again when it is spawned again
/// (ADR 0161).
#[test]
fn an_idle_model_is_let_go_and_comes_back_when_spawned() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets("idle", true);
    let mut world = world_with(&dir, renderer);
    let held = ackee_engine::game::render_cache_memory(&world).models;
    assert!(held > 0);
    let frames = ackee_engine::game::MODEL_IDLE_FRAMES + 2 * ackee_engine::game::MODEL_TRIM_EVERY;
    for _ in 0..frames {
        ackee_engine::game::trim_model_cache(&mut world);
    }
    assert_eq!(ackee_engine::game::render_cache_memory(&world).models, 0);
    assert!(world.get::<MeshLods>(tree(&world)).is_some(), "still drawn");
    let scene = r#"(entities: [(name: Some("Again"), mesh: Some(Gltf("models/tree.glb")))])"#;
    let file = SceneFile::parse(scene, &dir.join("again.ron")).unwrap();
    spawn_scene(&mut world, &file, &dir).unwrap();
    assert_eq!(ackee_engine::game::render_cache_memory(&world).models, held);
}
