//! UDIM sets (Phase 75d): a material that names `hero.<UDIM>.png` draws its tiles through one
//! atlas, and renders as the same model drawn with that atlas made by hand and its UVs moved
//! into it. The cook packs the same atlas, and a pack loads it as the asset directory does.
//!
//! The render half skips (and says so) without a GPU adapter, unless `ACKEE_REQUIRE_GPU=1` is
//! set.

use std::path::{Path, PathBuf};

use ackee_engine::asset::{ImageData, MaterialData, MeshData, ModelData, Primitive, export_glb};
use ackee_engine::cook::{CookOptions, cook};
use ackee_engine::game::spawn_scene;
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::texture_settings::load_udim_texture;
use ackee_engine::vfs;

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

const TILE: u32 = 64;

/// A tile: a smooth ramp in one channel, so a texel off is a small difference.
fn tile(channel: usize) -> ImageData {
    let mut rgba8 = Vec::new();
    for y in 0..TILE {
        for x in 0..TILE {
            let mut texel = [40, 40, 40, 255];
            texel[channel] = (60 + (x + y) * 150 / (2 * TILE)) as u8;
            rgba8.extend_from_slice(&texel);
        }
    }
    ImageData {
        width: TILE,
        height: TILE,
        rgba8,
    }
}

/// The atlas made by hand: 1011 top left, 1001 bottom left, 1002 bottom right, black above it.
fn atlas() -> ImageData {
    let mut rgba8 = vec![0u8; (4 * TILE * TILE * 4) as usize];
    for (image, (x0, y0)) in [
        (tile(2), (0, 0)),
        (tile(0), (0, TILE)),
        (tile(1), (TILE, TILE)),
    ] {
        for y in 0..TILE {
            for x in 0..TILE {
                let to = (((y0 + y) * 2 * TILE + x0 + x) * 4) as usize;
                rgba8[to..to + 4].copy_from_slice(&image.pixel(x, y));
            }
        }
    }
    ImageData {
        width: 2 * TILE,
        height: 2 * TILE,
        rgba8,
    }
}

/// A 4 m square on the ground whose UVs are `uv` at its corners.
fn quad(uv: impl Fn([f32; 2]) -> [f32; 2]) -> Vec<u8> {
    let corners = [[-2.0, -2.0], [2.0, -2.0], [2.0, 2.0], [-2.0, 2.0]];
    // U across x from 0 to 2; glTF v down z from -1 to 1: tiles 1011 and 1012 on the far half.
    let udim = [[0.0, -1.0], [2.0, -1.0], [2.0, 1.0], [0.0, 1.0]];
    let mesh = MeshData {
        positions: corners.iter().map(|[x, z]| [*x, 0.0, *z]).collect(),
        normals: vec![[0.0, 1.0, 0.0]; 4],
        uvs: udim.iter().map(|&c| uv(c)).collect(),
        indices: vec![0, 2, 1, 0, 3, 2],
        ..Default::default()
    };
    let mut model = ModelData::default();
    model.materials.push(MaterialData::default());
    model.primitives.push(Primitive::new(
        mesh,
        Some(0),
        ackee_engine::core::math::Mat4::IDENTITY.to_cols_array_2d(),
    ));
    export_glb(&model)
}

fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/udim")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    std::fs::create_dir_all(dir.join("models")).unwrap();
    for (number, channel) in [(1001, 0), (1002, 1), (1011, 2)] {
        tile(channel)
            .save_png(dir.join(format!("textures/hero.{number}.png")))
            .unwrap();
    }
    atlas().save_png(dir.join("textures/atlas.png")).unwrap();
    std::fs::write(dir.join("models/udim.glb"), quad(|uv| uv)).unwrap();
    // The same square with its UVs moved into the atlas on the CPU: u / 2, (v + 1) / 2.
    std::fs::write(
        dir.join("models/atlas.glb"),
        quad(|[u, v]| [u / 2.0, (v + 1.0) / 2.0]),
    )
    .unwrap();
    dir
}

fn scene(model: &str, texture: &str) -> String {
    format!(
        r#"(entities: [
    (
        transform: (translation: (0.0, 3.0, 0.001), look_at: Some((0.0, 0.0, 0.0))),
        camera: Some(()),
    ),
    (
        mesh: Some(Gltf("{model}")),
        material: Some((template: Unlit, texture: Some("{texture}"))),
    ),
])"#
    )
}

fn render(dir: &Path, model: &str, texture: &str) -> Option<ImageData> {
    let renderer = headless_renderer()?;
    let file = SceneFile::parse(&scene(model, texture), &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_scene(&mut world, &file, dir).unwrap();
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(&world).unwrap();
    Some(renderer.read_pixels().unwrap())
}

#[test]
fn a_udim_model_renders_as_its_atlas_version() {
    let dir = assets("render");
    let Some(udim) = render(&dir, "models/udim.glb", "textures/hero.<UDIM>.png") else {
        return;
    };
    let atlas = render(&dir, "models/atlas.glb", "textures/atlas.png").unwrap();
    let mut worst = 0u8;
    let mut differing = 0;
    for (a, b) in udim.rgba8.chunks(4).zip(atlas.rgba8.chunks(4)) {
        let d = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
        worst = worst.max(d);
        differing += usize::from(d > 0);
    }
    // The transform is applied to interpolated UVs in the shader and to the corners on the CPU
    // here: the same texels to the last bit almost everywhere, a step of a ramp at most.
    assert!(worst <= 3, "worst {worst}, {differing} pixels differ");
    assert!(
        differing * 50 < udim.rgba8.len() / 4,
        "{differing} pixels differ"
    );
    // And the picture has all three tiles in it: red, green and blue dominate somewhere.
    for channel in 0..3 {
        assert!(
            udim.rgba8
                .chunks(4)
                .any(|t| t[channel] > 100 && (0..3).all(|c| c == channel || t[c] < 60)),
            "channel {channel} missing"
        );
    }
}

#[test]
fn the_cook_packs_the_same_atlas() {
    let dir = assets("cook");
    std::fs::create_dir_all(dir.join("materials")).unwrap();
    std::fs::write(
        dir.join("materials/hero.material.ron"),
        r#"(texture: Some("textures/hero.<UDIM>.png"))"#,
    )
    .unwrap();
    let pattern = dir.join("textures/hero.<UDIM>.png");
    let (loose, layout) =
        load_udim_texture(&pattern, ackee_engine::asset::ColorSpace::Srgb, false).unwrap();
    assert_eq!((layout.columns, layout.rows), (2, 2));
    assert_eq!(*loose.data.image(), atlas());

    let (pack, report) = cook(&CookOptions {
        root: dir.clone(),
        compress_textures: false,
        ..Default::default()
    })
    .unwrap();
    let names: Vec<&str> = report.files.iter().map(|f| f.name.as_str()).collect();
    assert!(names.contains(&"textures/hero.<UDIM>.png"), "{names:?}");
    assert!(names.contains(&"textures/hero.<UDIM>.png.udim"));
    assert!(
        !names.contains(&"textures/hero.1001.png"),
        "the tiles are in the atlas, not beside it"
    );
    let mounted = dir.join("mounted");
    vfs::mount(&mounted, vfs::Pack::from_bytes(pack.to_bytes()).unwrap());
    let (packed, packed_layout) = load_udim_texture(
        &mounted.join("textures/hero.<UDIM>.png"),
        ackee_engine::asset::ColorSpace::Srgb,
        false,
    )
    .unwrap();
    vfs::unmount(&mounted);
    assert_eq!(packed_layout, layout);
    assert_eq!(packed.data.image(), loose.data.image());
}
