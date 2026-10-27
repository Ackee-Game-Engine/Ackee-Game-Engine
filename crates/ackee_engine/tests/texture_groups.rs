//! Texture groups (Phase 75c): `[texture_groups]` gives each group of material textures its
//! own largest size, level bias and streaming priority per graphics preset, and a preset change
//! moves each group's budget as written at the next scene load. A texture in no group loads
//! exactly as before.
//!
//! Needs a GPU for the uploads; skips (and says so) without one, unless `ACKEE_REQUIRE_GPU=1` is
//! set.

use std::path::{Path, PathBuf};

use ackee_engine::game::{clear_scene, configure_texture_groups, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::{RenderError, Scalability};
use ackee_engine::scene::format::SceneFile;
use ackee_project::texture_groups::TextureGroupsSection;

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

/// A 1024-square picture as a PNG.
fn png(size: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(size, size, |x, y| {
        image::Rgba([(x % 251) as u8, (y % 241) as u8, 90, 255])
    });
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

/// Three walls with a texture each: one in `world/`, one in `characters/` and one in neither.
fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/texture_groups")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    for folder in ["world", "characters", "effects"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        std::fs::write(dir.join(folder).join("albedo.png"), png(1024)).unwrap();
    }
    dir
}

const SCENE: &str = r#"(entities: [
    (name: Some("World"), mesh: Some(Cube), material: Some((texture: Some("world/albedo.png")))),
    (name: Some("Character"), mesh: Some(Cube), material: Some((texture: Some("characters/albedo.png")))),
    (name: Some("Effect"), mesh: Some(Cube), material: Some((texture: Some("effects/albedo.png")))),
])"#;

const GROUPS: &str = r#"
[world]
folders = ["world"]
high = { max_size = 512 }
medium = { max_size = 512, lod_bias = 1 }

[characters]
folders = ["characters"]
medium = { max_size = 1024, priority = 4.0 }
low = { max_size = 2048 }
"#;

fn load(world: &mut World, dir: &Path) {
    let file = SceneFile::parse(SCENE, &dir.join("level.ron")).unwrap();
    spawn_scene(world, &file, dir).unwrap();
}

/// The base colour texture's size of each wall, by name.
fn sizes(world: &World) -> [(u32, u32); 3] {
    let renderer = world.resource::<Renderer>().unwrap();
    ["World", "Character", "Effect"].map(|name| {
        let entity = world
            .query_ref::<(Entity, &ackee_engine::scene::Name)>()
            .find(|(_, n)| n.0 == name)
            .map(|(e, _)| e)
            .expect(name);
        let drawn = world.get::<MeshRenderer>(entity).unwrap();
        let texture = renderer
            .material_desc(drawn.material)
            .unwrap()
            .base_color_texture
            .expect("a texture")
            .texture;
        renderer.texture_size(texture).unwrap()
    })
}

fn reload_at(world: &mut World, dir: &Path, texture_quality: u32) -> [(u32, u32); 3] {
    world
        .resource_mut::<Renderer>()
        .unwrap()
        .set_scalability(Scalability {
            texture_quality,
            ..Default::default()
        });
    clear_scene(world);
    load(world, dir);
    sizes(world)
}

#[test]
fn a_preset_change_moves_each_groups_budget_as_written() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets("presets");
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    let groups: TextureGroupsSection = toml::from_str(GROUPS).unwrap();
    configure_texture_groups(&mut world, &groups);

    // Ultra: nothing said, so every texture as authored.
    load(&mut world, &dir);
    assert_eq!(sizes(&world), [(1024, 1024); 3]);
    // High: the world group at 512; the characters and the ungrouped effect under
    // `texture_quality` 1's own 2048, which leaves them whole.
    assert_eq!(
        reload_at(&mut world, &dir, 1),
        [(512, 512), (1024, 1024), (1024, 1024)]
    );
    // Medium: the world at 512 and one level less; the characters keep 1024 where the preset's
    // own limit would also be 1024, and the effect has that.
    assert_eq!(
        reload_at(&mut world, &dir, 2),
        [(256, 256), (1024, 1024), (1024, 1024)]
    );
    // Low: the preset's own 512 for the world (it says nothing at low) and the effect; the
    // characters' 2048 overrides it, so they stay whole.
    assert_eq!(
        reload_at(&mut world, &dir, 3),
        [(512, 512), (1024, 1024), (512, 512)]
    );
    // And back to ultra.
    assert_eq!(reload_at(&mut world, &dir, 0), [(1024, 1024); 3]);
}

#[test]
fn without_groups_textures_load_as_before() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets("none");
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    configure_texture_groups(&mut world, &TextureGroupsSection::new());
    load(&mut world, &dir);
    assert_eq!(sizes(&world), [(1024, 1024); 3]);
    assert_eq!(reload_at(&mut world, &dir, 3), [(512, 512); 3]);
}

#[test]
fn a_settings_file_names_the_group() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets("named");
    // The effect says it is a character's.
    std::fs::write(
        dir.join("effects/albedo.png.texture.ron"),
        r#"(group: Some("characters"))"#,
    )
    .unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    let groups: TextureGroupsSection = toml::from_str(GROUPS).unwrap();
    configure_texture_groups(&mut world, &groups);
    load(&mut world, &dir);
    assert_eq!(
        reload_at(&mut world, &dir, 3),
        [(512, 512), (1024, 1024), (1024, 1024)]
    );
}
