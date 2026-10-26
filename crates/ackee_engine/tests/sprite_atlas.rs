//! Sprite atlases packed by the cook (Phase 58d): a folder's images go onto a page with padding
//! and extruded edges, the images themselves stay out of the pack, and a packaged game draws
//! its sprites, its tilemap's sheet and its nine-slices from the page exactly as the loose
//! game draws them from the images.
//!
//! The GPU comparison is skipped when no adapter is available, unless `ACKEE_REQUIRE_GPU=1`.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::cook::{CookKind, CookOptions, cook_to_file};
use ackee_engine::game::{GameAssets, GamePlugin, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::{RenderError, Sprite};
use ackee_engine::scene::Name;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::two_d::Tilemap2d;
use ackee_engine::vfs;

const TILES: &str = r#"(sheet: "tiles.png", tile_size: (8, 8), columns: 4, count: 4)"#;

const LEVEL: &str = r#"(
    environment: (tonemapping: false),
    entities: [
        (name: Some("Camera"), transform: (translation: (0.0, 0.0, 10.0)),
         camera_2d: Some((height: 9.0, clear_color: (0.05, 0.05, 0.08, 1.0)))),
        (name: Some("Map"), transform: (translation: (-8.0, -1.0, 0.0)), tilemap: Some((
            tileset: "sprites/tiles.tileset.ron",
            layers: [(name: "ground", chunks: [
                (at: (0, 0), runs: [(0, 1), (1, 1), (2, 1), (3, 1), (2, 1), (1, 1), (0, 1), (3, 9),
                                    (65535, 16), (1, 4), (65535, 988)]),
            ])],
        ))),
        (name: Some("Plain"), transform: (translation: (-4.0, 2.0, 0.0)),
         sprite: Some((texture: Some("sprites/badge.png"), size: (2.5, 2.5)))),
        (name: Some("Sheet"), transform: (translation: (0.5, 2.0, 0.0)),
         sprite: Some((texture: Some("sprites/frames.png"), size: (2.0, 3.0), sheet: (2, 1), frame: 1, flip_x: true))),
        (name: Some("Panel"), transform: (translation: (4.5, -1.5, 0.0)),
         sprite: Some((texture: Some("sprites/badge.png"), size: (4.0, 2.0), nine_slice: Some((2.0, 2.0, 2.0, 2.0)), layer: 2))),
    ],
)"#;

/// A test image: every texel its own colour, so a sample from the wrong place shows.
fn image(width: u32, height: u32, seed: u32) -> ImageData {
    let rgba8 = (0..width * height)
        .flat_map(|i| {
            let (x, y) = (i % width, i / width);
            [
                (x * 255 / width.max(1)) as u8,
                (y * 255 / height.max(1)) as u8,
                ((x + y + seed) * 37 % 256) as u8,
                255,
            ]
        })
        .collect();
    ImageData {
        width,
        height,
        rgba8,
    }
}

/// The asset directory: three images and a tile set in `sprites/`, packed by a folder atlas.
fn stage(name: &str) -> (PathBuf, PathBuf) {
    let scratch = support::scratch("sprite_atlas", name);
    let root = scratch.join("assets");
    std::fs::create_dir_all(root.join("sprites")).unwrap();
    image(10, 10, 1)
        .save_png(root.join("sprites/badge.png"))
        .unwrap();
    image(12, 9, 2)
        .save_png(root.join("sprites/frames.png"))
        .unwrap();
    image(32, 8, 3)
        .save_png(root.join("sprites/tiles.png"))
        .unwrap();
    std::fs::write(root.join("sprites/tiles.tileset.ron"), TILES).unwrap();
    std::fs::write(
        root.join("sprites/sprites.atlas.ron"),
        "(source: Folder(), padding: 2, extrude: 1)",
    )
    .unwrap();
    std::fs::write(root.join("level.ron"), LEVEL).unwrap();
    (scratch, root)
}

/// Cooks the directory and mounts the pack where nothing is on disk.
fn cook_and_mount(scratch: &Path, root: &Path) -> (PathBuf, ackee_engine::cook::CookReport) {
    let pack = scratch.join("game.ackpak");
    let report = cook_to_file(
        &CookOptions {
            root: root.to_owned(),
            scene: Some(root.join("level.ron")),
            ..Default::default()
        },
        &pack,
    )
    .unwrap();
    let mount = scratch.join("content");
    assert!(!mount.exists());
    vfs::mount(&mount, vfs::Pack::open(&pack).unwrap());
    (mount, report)
}

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

fn spawn(root: &Path) -> World {
    let text = vfs::read_to_string(root.join("level.ron")).unwrap();
    let scene = SceneFile::parse(&text, &root.join("level.ron")).unwrap();
    let mut world = World::new();
    spawn_scene(&mut world, &scene, root).unwrap();
    world
}

#[test]
fn the_cook_packs_a_folder_and_leaves_its_images_out() {
    let (scratch, root) = stage("cook");
    let (mount, report) = cook_and_mount(&scratch, &root);
    assert_eq!(report.count(CookKind::AtlasPage), 1);
    assert_eq!(
        report.count(CookKind::SpriteAtlas),
        2,
        "the atlas and the index"
    );
    let mut packed: Vec<&str> = report
        .skipped
        .iter()
        .filter(|(_, why)| *why == "packed into a sprite atlas")
        .map(|(name, _)| name.as_str())
        .collect();
    packed.sort_unstable();
    assert_eq!(
        packed,
        [
            "sprites/badge.png",
            "sprites/frames.png",
            "sprites/tiles.png"
        ]
    );
    assert!(vfs::is_packed(mount.join("sprites/sprites.atlas.0.png")));
    assert!(!vfs::is_packed(mount.join("sprites/badge.png")));
    let index = ackee_engine::atlases::SpriteAtlases::load(&mount);
    let badge = &index.index().sprites["sprites/badge.png"];
    assert_eq!(badge.page, "sprites/sprites.atlas.0.png");
    assert_eq!(badge.size, [10, 10]);

    // The page holds each image's texels where the index says, with its edges extruded.
    let page = ackee_engine::asset::load_image(mount.join(&badge.page)).unwrap();
    let source = image(10, 10, 1);
    let [u0, v0, _, _] = badge.uv_rect;
    let (x, y) = (
        (u0 * page.width as f32).round() as u32,
        (v0 * page.height as f32).round() as u32,
    );
    for (sx, sy) in [(0, 0), (9, 0), (3, 7), (9, 9)] {
        assert_eq!(page.pixel(x + sx, y + sy), source.pixel(sx, sy));
    }
    assert_eq!(page.pixel(x - 1, y), source.pixel(0, 0), "extruded");

    // A loose run has no index: every sprite draws its image whole.
    let loose = spawn(&root);
    let sprite = loose.get::<Sprite>(find(&loose, "Plain")).unwrap();
    assert_eq!(sprite.uv_rect, [0.0, 0.0, 1.0, 1.0]);

    // From the pack, each draws its region of the page: a frame of a sheet its part of it,
    // a tilemap's tiles theirs.
    let packaged = spawn(&mount);
    let plain = packaged.get::<Sprite>(find(&packaged, "Plain")).unwrap();
    assert_eq!(plain.uv_rect, badge.uv_rect);
    let frames = &index.index().sprites["sprites/frames.png"];
    let sheet = packaged.get::<Sprite>(find(&packaged, "Sheet")).unwrap();
    let expected = ackee_2d::atlas::map_uv(frames.uv_rect, [0.5, 0.0, 1.0, 1.0]);
    assert_eq!(sheet.uv_rect, expected);
    let map = packaged.get::<Tilemap2d>(find(&packaged, "Map")).unwrap();
    assert_eq!(map.sheet, [32, 8], "the sheet's own size, from the index");
    assert_eq!(
        map.region,
        index.index().sprites["sprites/tiles.png"].uv_rect
    );
}

fn screenshot(root: &Path, saves: &Path) -> Option<ImageData> {
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: root.to_owned(),
            scene: root.join("level.ron"),
            save_dir: saves.to_owned(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    match app.run_headless(480, 270, 2) {
        Ok(image) => Some(image),
        Err(EngineError::Render(RenderError::NoAdapter(error)))
            if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
        {
            eprintln!("skipping GPU comparison: {error}");
            None
        }
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn a_packed_atlas_renders_exactly_as_the_loose_images() {
    let (scratch, root) = stage("render");
    let (mount, _) = cook_and_mount(&scratch, &root);
    let loose = screenshot(&root, &scratch.join("a"));
    let packed = screenshot(&mount, &scratch.join("b"));
    if let (Some(loose), Some(packed)) = (loose, packed) {
        if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
            let dir = PathBuf::from(dir);
            loose.save_png(dir.join("atlas_loose.png")).unwrap();
            packed.save_png(dir.join("atlas_packed.png")).unwrap();
        }
        // Something was drawn: the frame is not all clear colour.
        let first = loose.pixel(0, 0);
        assert!((0..loose.width).any(|x| loose.pixel(x, 135) != first));
        let differ = loose
            .rgba8
            .chunks(4)
            .zip(packed.rgba8.chunks(4))
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(differ, 0, "{differ} pixels differ between loose and packed");
    }
}
