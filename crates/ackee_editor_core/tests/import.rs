//! Importing into the editor (Phase 24): a batch of files dropped on the scene, copied with
//! everything they name and placed where they landed, taken back and brought back as one undo
//! step, credited in `LICENSES.md`, a broken file left out of an otherwise good batch, and a
//! changed source noticed once and reimported without moving what was placed.

use std::path::{Path, PathBuf};

use ackee_editor_core::import::{ImportBatch, ImportItem, Licence};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::asset::{MaterialData, MeshData, ModelData, Primitive};
use ackee_engine::core::math::{Mat4, Quat, Vec3};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::import_report::{ImportReport, LICENCE_FILE};
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::MeshDesc;

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != "saves" {
                copy_dir(&entry.path(), &target);
            }
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A private copy of the demo assets with the editor open on its level, and a folder of
/// "art" outside the asset directory to import from.
fn setup(name: &str) -> (Editor, PathBuf, PathBuf) {
    let dir = root().join("target/ackee-test-scratch/import").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(
        &root().join("samples/demo_assets"),
        &dir.join("demo_assets"),
    );
    let art = dir.join("art");
    std::fs::create_dir_all(&art).unwrap();
    let editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("demo_assets/level.ron")),
            ..Default::default()
        },
    )
    .unwrap();
    let assets = editor.asset_root().to_path_buf();
    (editor, assets, art)
}

fn cube_model(size: f32, cubes: usize) -> ModelData {
    let mut model = ModelData::default();
    model.materials.push(MaterialData::default());
    for index in 0..cubes {
        model.primitives.push(Primitive::new(
            MeshData::cube(size),
            Some(0),
            Mat4::from_translation(Vec3::X * index as f32 * 2.0).to_cols_array_2d(),
        ));
    }
    model
}

fn write_glb(dir: &Path, name: &str, model: &ModelData) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, ackee_engine::asset::export_glb(model)).unwrap();
    path
}

/// Splits a `.glb` into a `.gltf` and a `.bin` in a folder beside it, with a space in the
/// buffer's name so its URI is percent-encoded: the shape an exporter's "separate" option
/// writes, and the one that has to be copied whole.
fn write_gltf_with_bin(dir: &Path) -> PathBuf {
    let glb = ackee_engine::asset::export_glb(&cube_model(1.0, 1));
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

fn names(editor: &Editor) -> Vec<String> {
    editor
        .hierarchy()
        .into_iter()
        .map(|row| row.label)
        .collect()
}

fn mesh_of(editor: &Editor, entity: Entity) -> Option<MeshDesc> {
    editor.description(entity).and_then(|desc| desc.mesh)
}

#[test]
fn a_dropped_gltf_arrives_with_its_buffers_and_is_placed() {
    let (mut editor, assets, art) = setup("drop");
    let source = write_gltf_with_bin(&art);
    let into = assets.join("imported/props");
    let point = Vec3::new(2.0, 0.0, -3.0);
    let outcome = editor
        .import_batch(&ImportBatch {
            items: vec![ImportItem::new(&source)],
            into: into.clone(),
            place_at: Some(point),
        })
        .unwrap();

    assert_eq!(outcome.failed().count(), 0, "{outcome:?}");
    let file = outcome.imported().next().unwrap();
    assert!(
        file.copied,
        "a plain glTF with no settings is copied as it is"
    );
    assert_eq!(file.asset, into.join("cube.gltf"));
    for written in ["cube.gltf", "data/cube data.bin", "cube.gltf.model.ron"] {
        assert!(into.join(written).is_file(), "{written} was copied");
        assert!(
            file.written.contains(&into.join(written)),
            "{written} is in {:?}",
            file.written
        );
    }
    assert_eq!(
        std::fs::read(art.join("data/cube data.bin")).unwrap(),
        std::fs::read(into.join("data/cube data.bin")).unwrap()
    );

    // Placed where it was dropped, drawing the imported file, and selected.
    assert_eq!(outcome.placed.len(), 1);
    let entity = outcome.placed[0];
    assert_eq!(
        mesh_of(&editor, entity),
        Some(MeshDesc::Gltf("imported/props/cube.gltf".into()))
    );
    let placed = editor.transform(entity).unwrap();
    assert!((placed.translation - point).length() < 1e-5, "{placed:?}");
    assert_eq!(editor.selection(), Some(entity));
    assert_eq!(editor.history().undo_label(), Some("Import cube.gltf"));
    assert!(
        outcome.summary().starts_with("Imported 1 file"),
        "{}",
        outcome.summary()
    );
}

#[test]
fn undo_takes_the_files_and_the_entity_back_together() {
    let (mut editor, assets, art) = setup("undo");
    let gltf = write_gltf_with_bin(&art);
    let glb = write_glb(&art, "crate.glb", &cube_model(0.5, 1));
    let into = assets.join("imported");
    let before = names(&editor);
    let steps = editor.history().undo_labels().count();
    editor
        .import_batch(&ImportBatch {
            items: vec![ImportItem::new(&gltf), ImportItem::new(&glb)],
            into: into.clone(),
            place_at: Some(Vec3::ZERO),
        })
        .unwrap();
    assert_eq!(names(&editor).len(), before.len() + 2, "both models placed");
    assert_eq!(
        editor.history().undo_labels().count(),
        steps + 1,
        "files and entities are one step"
    );
    assert_eq!(editor.history().undo_label(), Some("Import 2 files"));

    editor.undo().unwrap();
    assert_eq!(names(&editor), before, "the entities went with the undo");
    assert!(
        !into.exists(),
        "the files, and the folder made for them, went too"
    );

    editor.redo().unwrap();
    assert_eq!(names(&editor).len(), before.len() + 2);
    for written in [
        "cube.gltf",
        "data/cube data.bin",
        "cube.gltf.model.ron",
        "crate.glb",
        "crate.glb.model.ron",
    ] {
        assert!(into.join(written).is_file(), "{written} came back");
    }
    let placed: Vec<MeshDesc> = editor
        .hierarchy()
        .into_iter()
        .filter_map(|row| mesh_of(&editor, row.entity))
        .collect();
    assert!(placed.contains(&MeshDesc::Gltf("imported/crate.glb".into())));
}

#[test]
fn licence_fields_write_a_line_the_report_accepts() {
    let (mut editor, assets, art) = setup("licence");
    let glb = write_glb(&art, "barrel.glb", &cube_model(1.0, 1));
    let into = assets.join("imported");
    let model = into.join("barrel.glb");

    // Without a line, the report asks for one.
    let mut item = ImportItem::new(&glb);
    editor
        .import_batch(&ImportBatch {
            items: vec![item.clone()],
            into: into.clone(),
            place_at: None,
        })
        .unwrap();
    let report = ImportReport::of(&model, Some(&assets)).unwrap();
    assert!(!report.licence.credited);
    assert!(report.warnings.iter().any(|w| w.contains(LICENCE_FILE)));
    editor.undo().unwrap();
    assert!(!model.exists());

    item.licence = Licence {
        author: "Jane Doe".into(),
        licence: "CC0-1.0".into(),
        source_url: "https://example.com/barrel".into(),
    };
    let outcome = editor
        .import_batch(&ImportBatch {
            items: vec![item],
            into: into.clone(),
            place_at: None,
        })
        .unwrap();
    let licences = assets.join(LICENCE_FILE);
    assert_eq!(outcome.licence_file.as_deref(), Some(licences.as_path()));
    let text = std::fs::read_to_string(&licences).unwrap();
    let row = text
        .lines()
        .find(|line| line.contains("barrel.glb"))
        .unwrap_or_else(|| panic!("no line for the model in\n{text}"));
    assert_eq!(
        row,
        "| `imported/barrel.glb` | Imported from `barrel.glb`. By Jane Doe. Licence: CC0-1.0. \
         From <https://example.com/barrel>. |"
    );
    assert!(
        text.contains("| File | What it is |\n|---|---|\n"),
        "{text}"
    );

    let report = ImportReport::of(&model, Some(&assets)).unwrap();
    assert!(report.licence.credited, "{:?}", report.licence);
    assert!(
        !report.warnings.iter().any(|w| w.contains(LICENCE_FILE)),
        "{:?}",
        report.warnings
    );
    assert!(ackee_editor_core::asset_inspector::is_credited(
        &assets, &model
    ));

    // The line is part of the import's undo step.
    editor.undo().unwrap();
    assert!(
        !licences.exists(),
        "the licence file the import made went with it"
    );
}

#[test]
fn a_failed_file_leaves_the_rest_of_the_batch_imported_and_names_itself() {
    let (mut editor, assets, art) = setup("failure");
    let good = write_glb(&art, "good.glb", &cube_model(1.0, 1));
    let broken = art.join("broken.gltf");
    std::fs::write(&broken, "{ this is not glTF").unwrap();
    let missing = art.join("missing.obj");
    let also_good = write_glb(&art, "also_good.glb", &cube_model(1.0, 2));
    let into = assets.join("imported");

    let outcome = editor
        .import_batch(&ImportBatch {
            items: [&good, &broken, &missing, &also_good]
                .into_iter()
                .map(ImportItem::new)
                .collect(),
            into: into.clone(),
            place_at: None,
        })
        .unwrap();
    let failed: Vec<&Path> = outcome.failed().map(|(source, _)| source).collect();
    assert_eq!(failed, [broken.as_path(), missing.as_path()]);
    for (_, error) in outcome.failed() {
        assert!(!error.is_empty());
    }
    assert!(into.join("good.glb").is_file());
    assert!(into.join("also_good.glb").is_file());
    assert!(
        !into.join("broken.gltf").exists() && !into.join("broken.glb").exists(),
        "a failed file leaves nothing behind"
    );
    assert!(
        outcome.summary().contains("2 failed"),
        "{}",
        outcome.summary()
    );

    // A batch in which nothing imports is an error and records nothing.
    let steps = editor.history().undo_labels().count();
    let error = editor
        .import_batch(&ImportBatch {
            items: vec![ImportItem::new(&broken)],
            into,
            place_at: None,
        })
        .unwrap_err();
    assert!(error.contains("broken.gltf"), "{error}");
    assert_eq!(editor.history().undo_labels().count(), steps);
}

#[test]
fn a_changed_source_is_seen_once_and_reimport_keeps_the_placement() {
    let (mut editor, assets, art) = setup("reimport");
    let source = write_glb(&art, "rock.glb", &cube_model(1.0, 1));
    let into = assets.join("imported");
    let outcome = editor
        .import_batch(&ImportBatch {
            items: vec![ImportItem::new(&source)],
            into: into.clone(),
            place_at: Some(Vec3::ZERO),
        })
        .unwrap();
    let model = into.join("rock.glb");
    let entity = outcome.placed[0];
    // Put it somewhere of its own, as a level designer would.
    let moved = Transform {
        translation: Vec3::new(4.0, 1.0, -2.0),
        rotation: Quat::from_rotation_y(0.7),
        scale: Vec3::splat(1.5),
    };
    editor.set_transform(entity, moved, None).unwrap();
    let placed = editor.description(entity).unwrap();
    let before = editor.transform(entity).unwrap();
    assert!(
        editor.check_source_changes().is_empty(),
        "nothing changed yet"
    );

    // The artist exports again: a different model at the same path.
    let changed = cube_model(1.0, 3);
    write_glb(&art, "rock.glb", &changed);
    let seen = editor.check_source_changes();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].model, model);
    assert!(
        editor.check_source_changes().is_empty(),
        "a change is reported once"
    );
    assert_eq!(editor.pending_source_changes().len(), 1);
    assert_eq!(ackee_import::source_changed(&model), Some(true));

    // What auto reimport does on seeing it.
    for change in seen {
        editor.reimport_model(&change.model).unwrap();
    }
    assert_eq!(
        std::fs::read(&model).unwrap(),
        std::fs::read(&source).unwrap(),
        "the new export is what the model is now"
    );
    assert_eq!(
        ackee_engine::asset::load_gltf(&model)
            .unwrap()
            .primitives
            .len(),
        3
    );
    assert_eq!(ackee_import::source_changed(&model), Some(false));
    assert!(editor.pending_source_changes().is_empty());
    assert!(editor.check_source_changes().is_empty());

    // The entity did not move and still draws the same file.
    assert_eq!(editor.description(entity).unwrap(), placed);
    let now = editor.transform(entity).unwrap();
    assert_eq!(now, before);
    assert!((now.translation - moved.translation).length() < 1e-5);
    assert!((now.scale - moved.scale).length() < 1e-5);

    // A reimport is an undo step that puts the old model back.
    assert_eq!(editor.history().undo_label(), Some("Reimport rock.glb"));
    editor.undo().unwrap();
    assert_eq!(
        ackee_engine::asset::load_gltf(&model)
            .unwrap()
            .primitives
            .len(),
        1
    );
    assert!(model.is_file());
}

#[test]
fn the_settings_form_saves_and_reimports_as_one_step() {
    let (mut editor, assets, art) = setup("settings");
    let source = write_glb(&art, "pillar.glb", &cube_model(1.0, 1));
    let into = assets.join("imported");
    editor
        .import_batch(&ImportBatch {
            items: vec![ImportItem::new(&source)],
            into: into.clone(),
            place_at: None,
        })
        .unwrap();
    let model = into.join("pillar.glb");
    let original = std::fs::read(&model).unwrap();
    let settings_path = ackee_engine::scene::format::ModelSettings::path_for(&model);
    let read_settings = || {
        let text = std::fs::read_to_string(&settings_path).unwrap();
        ackee_engine::scene::format::ModelSettings::parse(&text, &settings_path).unwrap()
    };

    // A form that only changes cooking settings saves without importing again.
    let mut settings = read_settings();
    settings.lod_fade = 0.25;
    assert!(!editor.apply_model_settings(&model, &settings).unwrap());
    assert_eq!(read_settings().lod_fade, 0.25);
    assert_eq!(std::fs::read(&model).unwrap(), original);

    // One that changes the import imports again with it.
    let steps = editor.history().undo_labels().count();
    let mut settings = read_settings();
    settings.import.as_mut().unwrap().scale = 2.0;
    assert!(editor.apply_model_settings(&model, &settings).unwrap());
    assert_eq!(editor.history().undo_labels().count(), steps + 1);
    assert_eq!(read_settings().import.unwrap().scale, 2.0);
    assert_ne!(
        std::fs::read(&model).unwrap(),
        original,
        "rewritten at twice the size"
    );

    editor.undo().unwrap();
    assert_eq!(read_settings().import.unwrap().scale, 1.0);
    assert_eq!(std::fs::read(&model).unwrap(), original);
}

#[test]
fn a_folder_of_maps_becomes_a_material_in_the_same_step() {
    let (mut editor, assets, art) = setup("texture-set");
    let map = |name: &str, rgb: [u8; 3]| {
        let path = art.join(name);
        image::RgbaImage::from_pixel(8, 8, image::Rgba([rgb[0], rgb[1], rgb[2], 255]))
            .save(&path)
            .unwrap();
        path
    };
    let files = [
        map("rock_diff.png", [120, 110, 100]),
        map("rock_nor_gl.png", [128, 128, 255]),
        map("rock_rough.png", [200, 200, 200]),
        // Not part of any set: copied as a texture of its own.
        map("decal.png", [255, 0, 0]),
    ];
    let into = assets.join("imported");
    let outcome = editor
        .import_batch(&ImportBatch {
            items: files.iter().map(ImportItem::new).collect(),
            into: into.clone(),
            place_at: None,
        })
        .unwrap();
    assert_eq!(outcome.failed().count(), 0, "{outcome:?}");
    assert_eq!(outcome.materials, [into.join("rock.material.ron")]);
    assert!(into.join("rock.material.ron").is_file());
    assert!(into.join("decal.png").is_file());
    assert_eq!(outcome.imported().count(), 4);

    editor.undo().unwrap();
    assert!(
        !into.exists(),
        "the material and its maps went with the undo"
    );
    editor.redo().unwrap();
    assert!(into.join("rock.material.ron").is_file());
    assert!(into.join("decal.png").is_file());
}

/// A plain `_Normal` map is OpenGL unless its preset is for a tool that writes DirectX ones.
#[test]
fn a_directx_preset_flips_a_plain_normal_map() {
    let (mut editor, assets, art) = setup("texture-set-directx");
    let map = |name: &str, rgb: [u8; 3]| {
        let path = art.join(name);
        image::RgbaImage::from_pixel(8, 8, image::Rgba([rgb[0], rgb[1], rgb[2], 255]))
            .save(&path)
            .unwrap();
        path
    };
    let files = [
        map("crate_BaseColor.png", [120, 110, 100]),
        map("crate_Normal.png", [128, 128, 255]),
    ];
    let side_car = |into: &std::path::Path| into.join("crate_Normal.png.texture.ron");

    let plain = assets.join("plain");
    editor
        .import_batch(&ImportBatch {
            items: files.iter().map(ImportItem::new).collect(),
            into: plain.clone(),
            place_at: None,
        })
        .unwrap();
    assert!(!side_car(&plain).exists(), "OpenGL by default");

    let unreal = assets.join("unreal");
    let items = files
        .iter()
        .map(|file| {
            let mut item = ImportItem::new(file);
            item.settings.preset = Some("substance_unreal".into());
            item
        })
        .collect();
    editor
        .import_batch(&ImportBatch {
            items,
            into: unreal.clone(),
            place_at: None,
        })
        .unwrap();
    let text = std::fs::read_to_string(side_car(&unreal)).expect("a side-car that flips it");
    assert!(text.contains("flip_green: true"), "{text}");
}

fn sphere_model(segments: u32, rings: u32) -> ModelData {
    let mut model = ModelData::default();
    model.materials.push(MaterialData::default());
    model.primitives.push(Primitive::new(
        MeshData::sphere(0.5, segments, rings),
        Some(0),
        Mat4::IDENTITY.to_cols_array_2d(),
    ));
    model
}

#[test]
fn undoing_a_reimport_restores_the_model_its_settings_and_its_levels() {
    let (mut editor, assets, art) = setup("reimport-levels");
    let source = write_glb(&art, "boulder.glb", &sphere_model(32, 16));
    let into = assets.join("imported");
    let mut item = ImportItem::new(&source);
    item.settings.lods = Some(ackee_import::AutoLods {
        count: 1,
        ratio: 0.5,
    });
    editor
        .import_batch(&ImportBatch {
            items: vec![item],
            into: into.clone(),
            place_at: None,
        })
        .unwrap();
    let files = [
        into.join("boulder.glb"),
        into.join("boulder.glb.model.ron"),
        into.join("boulder_LOD1.glb"),
    ];
    let before: Vec<Vec<u8>> = files.iter().map(|f| std::fs::read(f).unwrap()).collect();

    // A different export at the same path: every file the import wrote changes.
    write_glb(&art, "boulder.glb", &sphere_model(24, 12));
    editor.reimport_model(&files[0]).unwrap();
    for (file, old) in files.iter().zip(&before) {
        assert_ne!(
            &std::fs::read(file).unwrap(),
            old,
            "{} was rewritten",
            file.display()
        );
    }

    editor.undo().unwrap();
    for (file, old) in files.iter().zip(&before) {
        assert_eq!(
            &std::fs::read(file).unwrap(),
            old,
            "{} is back as it was, byte for byte",
            file.display()
        );
    }
}

#[test]
fn a_placed_model_brings_its_colliders_and_undo_takes_them_away() {
    let (mut editor, assets, art) = setup("colliders");
    let mut model = ModelData::default();
    model.materials.push(MaterialData::default());
    let mut body = Primitive::new(
        MeshData::cube(1.0),
        Some(0),
        Mat4::IDENTITY.to_cols_array_2d(),
    );
    body.name = Some("Crate".into());
    let mut hull = Primitive::new(MeshData::cube(1.2), None, Mat4::IDENTITY.to_cols_array_2d());
    hull.name = Some("UCX_Crate".into());
    let mut lid = Primitive::new(
        MeshData::cube(0.5),
        None,
        Mat4::from_translation(Vec3::new(0.0, 1.0, 0.0)).to_cols_array_2d(),
    );
    lid.name = Some("UBX_Lid".into());
    model.primitives = vec![body, hull, lid];
    let source = write_glb(&art, "crate.glb", &model);
    let into = assets.join("imported");
    let before = names(&editor);
    let point = Vec3::new(2.0, 0.0, -3.0);
    let outcome = editor
        .import_batch(&ImportBatch {
            items: vec![ImportItem::new(&source)],
            into: into.clone(),
            place_at: Some(point),
        })
        .unwrap();
    let entity = outcome.placed[0];

    // The hull names the mesh written beside the model, in the model's frame; the box sits
    // where the lid was.
    use ackee_engine::scene::format::ShapeDesc;
    let children = editor.children_of(entity);
    assert_eq!(children.len(), 2);
    let shapes: Vec<ShapeDesc> = children
        .iter()
        .map(|&child| editor.description(child).unwrap().collider.unwrap().shape)
        .collect();
    assert_eq!(
        shapes[0],
        ShapeDesc::ConvexHull {
            mesh: "imported/crate_UCX0.glb".into()
        }
    );
    assert!(into.join("crate_UCX0.glb").is_file());
    let ShapeDesc::Cuboid { half_extents } = shapes[1] else {
        panic!("{:?}", shapes[1]);
    };
    for h in half_extents {
        assert!((h - 0.25).abs() < 1e-4, "{half_extents:?}");
    }
    let lid = editor.world_transform(children[1]).unwrap();
    assert!(
        (lid.translation - (point + Vec3::Y)).length() < 1e-4,
        "the box is on the lid: {lid:?}"
    );
    let hull = editor.world_transform(children[0]).unwrap();
    assert!((hull.translation - point).length() < 1e-4, "{hull:?}");

    // Dragging it in from the content browser does the same.
    let again = editor
        .instantiate(&into.join("crate.glb"), Vec3::ZERO)
        .unwrap();
    assert_eq!(editor.children_of(again).len(), 2);
    editor.undo().unwrap();

    // The colliders are part of the import's step and go with it.
    editor.undo().unwrap();
    assert_eq!(names(&editor), before);
    assert!(!into.join("crate_UCX0.glb").exists());
}

#[test]
fn texture_settings_save_as_one_step_and_undo_takes_them_back() {
    use ackee_engine::scene::texture_settings::{Channel, ChannelMap, TextureSettings};
    let (mut editor, assets, _) = setup("texture-settings");
    let texture = assets.join("textures/grid.png");
    let sidecar = TextureSettings::path_for(&texture);
    assert!(!sidecar.exists());
    let steps = editor.history().undo_labels().count();

    // Create Settings: a file that says nothing.
    editor
        .save_texture_settings(&texture, Some(&TextureSettings::default()))
        .unwrap();
    assert_eq!(std::fs::read_to_string(&sidecar).unwrap().trim(), "()");

    let mut settings = TextureSettings::default();
    settings.max_size.full = Some(128);
    settings.max_size.downlevel = Some(64);
    settings.flip_green = true;
    settings.channels = Some(ChannelMap {
        r: Channel::Green,
        g: Channel::InvertedAlpha,
        b: Channel::Red,
        a: Channel::One,
    });
    editor
        .save_texture_settings(&texture, Some(&settings))
        .unwrap();
    let text = std::fs::read_to_string(&sidecar).unwrap();
    assert_eq!(TextureSettings::parse(&text, &sidecar).unwrap(), settings);
    assert_eq!(editor.history().undo_labels().count(), steps + 2);
    assert_eq!(
        editor.history().undo_label(),
        Some("Texture Settings of grid.png")
    );

    // The inspector's cost follows the file.
    let info = ackee_editor_core::asset_inspector::inspect_texture(&texture).unwrap();
    assert_eq!(info.applied_settings(), settings);
    assert_eq!((info.tiers[0].width, info.tiers[1].width), (128, 64));

    // Undo puts the empty file back, and undo again removes it.
    editor.undo().unwrap();
    assert_eq!(std::fs::read_to_string(&sidecar).unwrap().trim(), "()");
    editor.undo().unwrap();
    assert!(!sidecar.exists());
    editor.redo().unwrap();
    editor.redo().unwrap();
    assert_eq!(
        TextureSettings::parse(&std::fs::read_to_string(&sidecar).unwrap(), &sidecar).unwrap(),
        settings
    );

    // A form cannot save what the cook would refuse.
    let mut bad = settings;
    bad.max_size.downlevel = Some(1024);
    assert!(editor.save_texture_settings(&texture, Some(&bad)).is_err());
}
