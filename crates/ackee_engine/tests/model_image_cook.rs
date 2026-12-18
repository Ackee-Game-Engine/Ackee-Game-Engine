//! Models that keep their images in files beside them, cooked (ADR 0161): each file is cooked
//! once for every model naming it, the cooked models carry it as a model whose images were
//! inside it would, and a file only models name is left out of the pack.

mod support;

use ackee_engine::asset::{
    ImageData, MaterialData, MeshData, ModelData, Primitive, TextureData, TextureRef, export_glb,
};
use ackee_engine::cook::{CookOptions, cook_to_file};
use ackee_engine::vfs;

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// A cube whose material samples one image as its base colour and another as its normals.
fn model(seed: u8) -> ModelData {
    let image = |seed: u8| ImageData {
        width: 64,
        height: 64,
        rgba8: (0..64 * 64 * 4u32)
            .map(|i| (i as u8).wrapping_mul(seed))
            .collect(),
    };
    ModelData {
        images: vec![image(seed).into(), image(seed + 1).into()],
        materials: vec![MaterialData {
            base_color_texture: Some(TextureRef::new(0)),
            normal_texture: Some(TextureRef::new(1)),
            ..Default::default()
        }],
        primitives: vec![Primitive::new(MeshData::cube(1.0), Some(0), IDENTITY)],
        ..Default::default()
    }
}

/// `glb` with its images moved out to the files `uris` name, in order.
fn with_image_files(glb: &[u8], uris: &[&str]) -> Vec<u8> {
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let mut json: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    for (image, uri) in json["images"].as_array_mut().unwrap().iter_mut().zip(uris) {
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

#[test]
fn image_files_cook_into_every_model_that_names_them_and_not_into_the_pack() {
    let scratch = support::scratch("model_image_cook", "shared");
    let assets = scratch.join("assets");
    std::fs::create_dir_all(assets.join("tank")).unwrap();
    let source = model(3);
    for (index, name) in ["sheet.png", "sheet_normal.png"].iter().enumerate() {
        source.images[index]
            .image()
            .save_png(assets.join("tank").join(name))
            .unwrap();
    }
    // The same model with its images inside it, for what a cook made of models before.
    std::fs::write(assets.join("inside.glb"), export_glb(&source)).unwrap();
    let apart = with_image_files(&export_glb(&source), &["sheet.png", "sheet_normal.png"]);
    for name in ["hull.glb", "hull_lod1.glb", "turret.glb"] {
        std::fs::write(assets.join("tank").join(name), &apart).unwrap();
    }
    // A scene that draws the turret, so the cook has a scene to check.
    std::fs::write(
        assets.join("level.ron"),
        r#"(entities: [(name: Some("Turret"), mesh: Some(Gltf("tank/turret.glb")))])"#,
    )
    .unwrap();
    let pack = scratch.join("game.ackpak");
    let report = cook_to_file(
        &CookOptions {
            root: assets.clone(),
            scene: Some(assets.join("level.ron")),
            input: None,
            cache: None,
            ..Default::default()
        },
        &pack,
    )
    .unwrap();
    assert!(!scratch.join("game.ackpak.part").exists());
    for name in ["tank/sheet.png", "tank/sheet_normal.png"] {
        assert!(
            report
                .skipped
                .iter()
                .any(|(file, why)| file == name && why.contains("models that name it")),
            "{name}: {:?}",
            report.skipped
        );
    }
    let mounted = scratch.join("mounted");
    vfs::mount(&mounted, vfs::Pack::open(&pack).unwrap());
    assert!(vfs::read_packed(mounted.join("tank/sheet.png")).is_none());
    let inside = ackee_engine::asset::load_gltf(mounted.join("inside.glb")).unwrap();
    for name in ["hull.glb", "hull_lod1.glb", "turret.glb"] {
        let cooked = ackee_engine::asset::load_gltf(mounted.join("tank").join(name)).unwrap();
        assert_eq!(cooked.images.len(), 2);
        for (image, expected) in cooked.images.iter().zip(&inside.images) {
            assert!(matches!(image, TextureData::Cooked(_)), "{name}: cooked");
            assert_eq!(image, expected, "{name}: as if its images were inside it");
        }
    }
}
