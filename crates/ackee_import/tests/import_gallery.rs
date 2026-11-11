//! The import gallery sample's committed assets are what the import pipeline makes of its
//! committed sources: every model is imported again from the source and with the settings its
//! `<model>.model.ron` records, and the tile maps are made into a material again, into a
//! scratch folder, and every file written has to match the committed one byte for byte.
//!
//! That is the sample's claim -- these files came in through the door, not round it -- and it
//! is also what catches a change to an importer that moves a committed model without anyone
//! regenerating it (`cargo run --release -p ackee_import --example make_import_gallery_assets`).

use std::path::{Path, PathBuf};

use ackee_import::texture_set::{DetectOptions, MaterialRequest};
use ackee_import::{ImportRequest, ModelSettings};

fn assets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/import_gallery_assets")
        .canonicalize()
        .unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ackee-import-gallery-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

/// The committed models, by their settings files.
fn committed_models() -> Vec<PathBuf> {
    let mut models: Vec<PathBuf> = std::fs::read_dir(assets().join("models"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| file_name(p).ends_with(".model.ron"))
        .map(|p| PathBuf::from(p.to_string_lossy().trim_end_matches(".model.ron")))
        .collect();
    models.sort();
    models
}

#[test]
fn every_committed_model_is_what_its_source_imports_to() {
    let models = committed_models();
    let names: Vec<String> = models.iter().map(|m| file_name(m)).collect();
    assert_eq!(names, ["knot.glb", "plinth.glb", "vase.glb"]);
    for model in models {
        let name = file_name(&model);
        let (settings, source) =
            ackee_import::recorded_source(&model).unwrap_or_else(|e| panic!("{name}: {e}"));
        // The recorded source is in the sample, next to the models, and has not changed since
        // the model was made from it.
        assert!(
            settings.source.starts_with("../source/"),
            "{name}: {}",
            settings.source
        );
        assert_eq!(
            ackee_import::hash_file(&source).unwrap(),
            settings.source_hash,
            "{name}: the source changed after the import"
        );

        let root = scratch(model.file_stem().unwrap().to_str().unwrap());
        let imported = ackee_import::import(&ImportRequest {
            source: source.clone(),
            into: root.join("models"),
            name: Some(model.file_stem().unwrap().to_string_lossy().into_owned()),
            settings: settings.clone(),
            overwrite: false,
            asset_root: Some(root.clone()),
            tool_device: ackee_gpu_jobs::ToolDevice::Auto,
        })
        .unwrap_or_else(|e| panic!("{name}: {e}"));

        for written in &imported.written {
            let committed = assets().join("models").join(file_name(written));
            if written == &imported.settings_path {
                // The one line that differs is where the source is, which a scratch folder
                // names by its absolute path; the rest is the same recipe.
                let mut again =
                    ModelSettings::parse(&std::fs::read_to_string(written).unwrap(), written)
                        .unwrap();
                again.import.as_mut().unwrap().source = settings.source.clone();
                let before = ModelSettings::load_for(&model).unwrap();
                assert_eq!(again, before, "{name}: the settings file");
            } else {
                assert!(
                    std::fs::read(written).unwrap() == std::fs::read(&committed).unwrap(),
                    "{} is not what `{}` imports to; run make_import_gallery_assets",
                    committed.display(),
                    settings.source
                );
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn the_committed_material_is_what_the_tile_maps_make() {
    let tiles = assets().join("source/tiles");
    let sets = ackee_import::texture_set::detect_folder(&tiles, &DetectOptions::default()).unwrap();
    assert_eq!(sets.len(), 1);
    let root = scratch("tiles");
    let written = ackee_import::texture_set::write_material(
        &sets[0],
        &MaterialRequest {
            asset_root: Some(root.clone()),
            ..MaterialRequest::new(root.join("textures"))
        },
    )
    .unwrap();
    // Every map the material uses, the packed one, the normal map's side-car and the material.
    assert_eq!(written.written.len(), 6, "{:?}", written.written);
    for file in &written.written {
        let committed = assets().join("textures").join(file_name(file));
        assert!(
            std::fs::read(file).unwrap() == std::fs::read(&committed).unwrap(),
            "{} is not what the tile maps make; run make_import_gallery_assets",
            committed.display()
        );
    }
    // The DirectX normal map is turned over by its side-car rather than by rewriting it.
    let side_car =
        std::fs::read_to_string(assets().join("textures/gallery_tiles_nor_dx.png.texture.ron"))
            .unwrap();
    assert!(side_car.contains("flip_green: true"), "{side_car}");
    let _ = std::fs::remove_dir_all(&root);
}
