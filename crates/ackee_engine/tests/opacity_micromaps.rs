//! Cooking opacity micromaps (Phase 28h): a model with a masked material comes out of the cook
//! with a `<model>.omm` side-car beside it, baked from the textures as they were cooked, and
//! cached between cooks by everything the bake reads; a model with none gets none.

mod support;

use std::path::Path;

use ackee_asset::{
    AlphaMode, ImageData, MaterialData, MeshData, ModelData, Primitive, TextureData, TextureRef,
};
use ackee_engine::cook::{CookKind, CookOptions, CookReport, cook_to_file};
use ackee_engine::vfs;

const LEVEL: &str = r#"(entities: [
    (name: Some("Leaves"), mesh: Some(Gltf("models/leaves.glb"))),
    (name: Some("Crate"), transform: (translation: (4.0, 0.0, 0.0)), mesh: Some(Gltf("models/crate.glb"))),
])"#;

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// A card with a leaf's alpha, 256 texels square, and the material that cuts it out.
fn leaves(alpha_mode: AlphaMode) -> ModelData {
    let mut rgba8 = Vec::new();
    for y in 0..256u32 {
        for x in 0..256u32 {
            let (dx, dy) = (x as f32 - 128.0, y as f32 - 128.0);
            let r = (dx * dx + dy * dy).sqrt() / 128.0;
            let alpha = ((0.8 - r) * 1024.0).clamp(0.0, 255.0) as u8;
            rgba8.extend_from_slice(&[50, 130, 40, alpha]);
        }
    }
    ModelData {
        primitives: vec![Primitive::new(MeshData::plane(1.0, 1.0), Some(0), IDENTITY)],
        materials: vec![MaterialData {
            alpha_mode,
            alpha_cutoff: 0.5,
            base_color_texture: Some(TextureRef {
                image: 0,
                uv_set: 0,
            }),
            double_sided: true,
            ..Default::default()
        }],
        images: vec![TextureData::Image(ImageData {
            width: 256,
            height: 256,
            rgba8,
        })],
        ..Default::default()
    }
}

fn assets(scratch: &Path) -> std::path::PathBuf {
    let assets = scratch.join("assets");
    std::fs::create_dir_all(assets.join("models")).unwrap();
    std::fs::write(
        assets.join("models/leaves.glb"),
        ackee_asset::export_glb(&leaves(AlphaMode::Mask)),
    )
    .unwrap();
    std::fs::write(
        assets.join("models/crate.glb"),
        ackee_asset::export_glb(&leaves(AlphaMode::Opaque)),
    )
    .unwrap();
    std::fs::write(assets.join("level.ron"), LEVEL).unwrap();
    assets
}

fn cook(assets: &Path, pack: &Path, cache: Option<&Path>, compress: bool) -> CookReport {
    cook_to_file(
        &CookOptions {
            root: assets.to_owned(),
            scene: Some(assets.join("level.ron")),
            input: None,
            compress_textures: compress,
            cache: cache.map(Path::to_owned),
            ..Default::default()
        },
        pack,
    )
    .unwrap()
}

#[test]
fn a_masked_model_is_cooked_with_its_micromaps() {
    let scratch = support::scratch("opacity_micromaps", "cook");
    let assets = assets(&scratch);
    let pack = scratch.join("game.ackpak");
    let report = cook(&assets, &pack, None, true);
    assert_eq!(report.count(CookKind::Model), 2);
    assert_eq!(
        report.count(CookKind::OpacityMicromap),
        1,
        "the masked model alone"
    );

    let mounted = scratch.join("mounted");
    vfs::mount(&mounted, vfs::Pack::open(&pack).unwrap());
    let bytes = vfs::read(mounted.join("models/leaves.glb.omm")).expect("the side-car");
    let file = ackee_geometry::micromap::decode(&bytes).expect("a side-car that decodes");
    assert!(file.is_current());
    assert_eq!(file.primitives.len(), 1);
    // Baked from the cooked model: the side-car is valid for the model the pack holds.
    let model =
        ackee_asset::cooked::decode_model(&vfs::read(mounted.join("models/leaves.glb")).unwrap())
            .expect("a cooked model");
    assert!(ackee_asset::micromap::still_valid(&file, &model, 0));
    assert!(vfs::read(mounted.join("models/crate.glb.omm")).is_err());
}

/// The cache is transparent: a cook that reads the side-car back gives the pack a cook that
/// baked it gives, byte for byte; and two cooks without one agree.
#[test]
fn the_micromap_cache_gives_back_what_a_bake_would() {
    let scratch = support::scratch("opacity_micromaps", "cache");
    let assets = assets(&scratch);
    let cache = scratch.join("cache");
    let cold = scratch.join("cold.ackpak");
    cook(&assets, &cold, Some(&cache), false);
    let cached = std::fs::read_dir(&cache)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "omm"))
        .count();
    assert_eq!(cached, 1, "one side-car in the cache");
    let warm = scratch.join("warm.ackpak");
    cook(&assets, &warm, Some(&cache), false);
    assert_eq!(std::fs::read(&cold).unwrap(), std::fs::read(&warm).unwrap());
    let once = scratch.join("once.ackpak");
    cook(&assets, &once, None, false);
    assert_eq!(std::fs::read(&cold).unwrap(), std::fs::read(&once).unwrap());
}
