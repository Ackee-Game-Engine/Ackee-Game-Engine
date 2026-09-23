//! The import pipeline on glTF sources: copied when nothing changes them, rewritten when the
//! settings do, deterministic, and reimported from what the settings file records.

use std::path::{Path, PathBuf};

use ackee_asset::{MaterialData, MeshData, ModelData, Primitive};
use ackee_import::{ImportRequest, ImportSettings, ModelSettings, UpAxis};
use glam::{Mat4, Vec3};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee-import-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cube_model() -> ModelData {
    let mut model = ModelData::default();
    model.materials.push(MaterialData::default());
    model.primitives.push(Primitive::new(
        MeshData::cube(1.0),
        Some(0),
        Mat4::IDENTITY.to_cols_array_2d(),
    ));
    model
}

fn write_glb(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, ackee_asset::export_glb(&cube_model())).unwrap();
    path
}

/// Splits a `.glb` into a `.gltf` and a `.bin` beside it, with a space in the buffer's name
/// so the URI has to be percent-encoded.
fn write_gltf_with_bin(dir: &Path) -> PathBuf {
    let glb = ackee_asset::export_glb(&cube_model());
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let mut json: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    let bin_start = 20 + json_len;
    let bin_len = u32::from_le_bytes(glb[bin_start..bin_start + 4].try_into().unwrap()) as usize;
    let bin = &glb[bin_start + 8..bin_start + 8 + bin_len];
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(dir.join("data/cube data.bin"), bin).unwrap();
    json["buffers"][0]["uri"] = "data/cube%20data.bin".into();
    let path = dir.join("cube.gltf");
    std::fs::write(&path, serde_json::to_vec_pretty(&json).unwrap()).unwrap();
    path
}

fn settings_of(model: &Path) -> ModelSettings {
    let path = ModelSettings::path_for(model);
    ModelSettings::parse(&std::fs::read_to_string(&path).unwrap(), &path).unwrap()
}

#[test]
fn a_plain_glb_is_copied_byte_for_byte() {
    let dir = scratch("copy");
    let source = write_glb(&dir, "crate.glb");
    let imported = ackee_import::import(&ImportRequest::new(&source, dir.join("assets"))).unwrap();
    assert!(imported.copied);
    assert_eq!(imported.model_path, dir.join("assets/crate.glb"));
    assert_eq!(
        std::fs::read(&source).unwrap(),
        std::fs::read(&imported.model_path).unwrap()
    );
    let import = settings_of(&imported.model_path).import.unwrap();
    assert_eq!(
        import.source_hash,
        ackee_import::hash_file(&source).unwrap()
    );
    assert_eq!(
        ackee_import::resolve_source(&imported.model_path, &import.source),
        source.canonicalize().unwrap()
    );
    assert_eq!(
        ackee_import::source_changed(&imported.model_path),
        Some(false)
    );
}

#[test]
fn a_gltf_is_copied_with_the_files_it_names() {
    let dir = scratch("deps");
    let source = write_gltf_with_bin(&dir.join("art"));
    let into = dir.join("assets/props");
    let imported = ackee_import::import(&ImportRequest::new(&source, &into)).unwrap();
    assert!(imported.copied);
    assert!(into.join("data/cube data.bin").is_file());
    assert_eq!(imported.written.last().unwrap(), &imported.settings_path);
    // The copy loads as the engine loads it.
    let model = ackee_asset::load_gltf(&imported.model_path).unwrap();
    assert_eq!(model.primitives[0].mesh.indices.len(), 36);
}

#[test]
fn settings_that_change_the_model_rewrite_it() {
    let dir = scratch("scale");
    // A cube lifted one unit along the source's Z, so which way is up shows.
    let mut lifted = cube_model();
    for p in &mut lifted.primitives[0].mesh.positions {
        p[2] += 1.0;
    }
    let source = dir.join("crate.glb");
    std::fs::write(&source, ackee_asset::export_glb(&lifted)).unwrap();
    let mut request = ImportRequest::new(&source, dir.join("assets"));
    request.settings = ImportSettings {
        scale: 0.01,
        up_axis: UpAxis::Z,
        ..Default::default()
    };
    let imported = ackee_import::import(&request).unwrap();
    assert!(!imported.copied);
    let model = ackee_asset::load_gltf(&imported.model_path).unwrap();
    // The engine draws a model's primitives in the model's frame, so the conversion is in the
    // vertices, not on a node.
    assert_eq!(
        model.primitives[0].transform,
        Mat4::IDENTITY.to_cols_array_2d()
    );
    // Z up in the source is Y up in the engine, a hundredth of the size.
    let positions = &model.primitives[0].mesh.positions;
    let centre = positions.iter().map(|p| Vec3::from(*p)).sum::<Vec3>() / positions.len() as f32;
    assert!(
        (centre - Vec3::new(0.0, 0.01, 0.0)).length() < 1e-6,
        "{centre}"
    );
    let recorded = settings_of(&imported.model_path).import.unwrap();
    assert_eq!(recorded.scale, 0.01);
    assert_eq!(recorded.up_axis, UpAxis::Z);
}

#[test]
fn imports_are_deterministic() {
    let dir = scratch("determinism");
    let source = write_glb(&dir, "crate.glb");
    let mut outputs = Vec::new();
    for into in ["a", "b"] {
        let mut request = ImportRequest::new(&source, dir.join(into));
        request.settings.merge_meshes = true;
        request.settings.scale = 2.0;
        let imported = ackee_import::import(&request).unwrap();
        outputs.push(std::fs::read(&imported.model_path).unwrap());
    }
    assert_eq!(outputs[0], outputs[1]);
}

#[test]
fn reimport_follows_the_source() {
    let dir = scratch("reimport");
    let source = write_glb(&dir, "crate.glb");
    let mut request = ImportRequest::new(&source, dir.join("assets"));
    request.settings.scale = 3.0;
    let imported = ackee_import::import(&request).unwrap();

    // The source changes: a bigger cube.
    let mut bigger = cube_model();
    bigger.primitives[0].mesh = MeshData::cube(4.0);
    std::fs::write(&source, ackee_asset::export_glb(&bigger)).unwrap();
    assert_eq!(
        ackee_import::source_changed(&imported.model_path),
        Some(true)
    );

    let again = ackee_import::reimport(&imported.model_path).unwrap();
    assert_eq!(again.model_path, imported.model_path);
    assert_eq!(ackee_import::source_changed(&again.model_path), Some(false));
    // The recorded settings came along.
    assert_eq!(settings_of(&again.model_path).import.unwrap().scale, 3.0);
    let model = ackee_asset::load_gltf(&again.model_path).unwrap();
    let extent = model.primitives[0]
        .mesh
        .positions
        .iter()
        .map(|p| p[0])
        .fold(f32::MIN, f32::max);
    // The new cube's half size, at the recorded scale.
    assert_eq!(extent, 6.0);
}

#[test]
fn an_import_never_overwrites_a_file_it_did_not_write() {
    let dir = scratch("overwrite");
    let source = write_glb(&dir, "crate.glb");
    let into = dir.join("assets");
    std::fs::create_dir_all(&into).unwrap();
    std::fs::write(into.join("crate.glb"), b"someone else's").unwrap();
    let error = ackee_import::import(&ImportRequest::new(&source, &into)).unwrap_err();
    assert!(
        matches!(error, ackee_import::ImportError::Exists { .. }),
        "{error}"
    );
    // Importing the same source again is fine: it is the file the import wrote.
    std::fs::remove_file(into.join("crate.glb")).unwrap();
    ackee_import::import(&ImportRequest::new(&source, &into)).unwrap();
    ackee_import::import(&ImportRequest::new(&source, &into)).unwrap();
}

#[test]
fn hand_written_settings_survive_an_import() {
    let dir = scratch("keep");
    let source = write_glb(&dir, "statue.glb");
    let into = dir.join("assets");
    std::fs::create_dir_all(&into).unwrap();
    let model = into.join("statue.glb");
    std::fs::write(ModelSettings::path_for(&model), "(virtual: true)").unwrap();
    std::fs::copy(&source, &model).unwrap();
    let mut request = ImportRequest::new(&source, &into);
    request.overwrite = true;
    ackee_import::import(&request).unwrap();
    let settings = settings_of(&model);
    assert!(settings.virtual_geometry);
    assert!(settings.import.is_some());
}

#[test]
fn unknown_files_are_refused_by_name() {
    let dir = scratch("unknown");
    let path = dir.join("scene.blend");
    std::fs::write(&path, b"BLENDER").unwrap();
    let error = ackee_import::import(&ImportRequest::new(&path, &dir)).unwrap_err();
    assert!(error.to_string().contains(".fbx"), "{error}");
}

#[test]
fn an_import_says_what_it_wrote_over() {
    let dir = scratch("replaced");
    let source = write_glb(&dir, "crate.glb");
    let into = dir.join("assets");
    let first = ackee_import::import(&ImportRequest::new(&source, &into)).unwrap();
    assert!(first.replaced.is_empty(), "nothing was there before");
    let old_model = std::fs::read(&first.model_path).unwrap();
    let old_settings = std::fs::read(&first.settings_path).unwrap();

    let mut request = ImportRequest::new(&source, &into);
    request.settings.scale = 2.0;
    let again = ackee_import::import(&request).unwrap();
    let kept = |path: &Path| {
        again
            .replaced
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, bytes)| bytes.clone())
    };
    assert_eq!(kept(&again.model_path), Some(old_model));
    assert_eq!(kept(&again.settings_path), Some(old_settings));
}

#[test]
fn external_files_are_listed_decoded() {
    let dir = scratch("external");
    let source = write_gltf_with_bin(&dir);
    assert_eq!(
        ackee_import::external_files(&source).unwrap(),
        vec![PathBuf::from("data/cube data.bin")]
    );
}
