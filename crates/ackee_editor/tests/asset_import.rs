//! Phase 24's editor panels, rendered offscreen on the demo level: the import dialog on a
//! batch, the asset inspector on a model and on a texture, and the Preview tab in each of its
//! views. Pictures go to `ACKEE_TEST_OUTPUT` when it is set.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set, as it is in CI.

use std::path::{Path, PathBuf};

use ackee_editor::{EditorApp, Tab};
use ackee_editor_core::EditorOptions;
use ackee_editor_core::material_editor::PreviewView;
use ackee_engine::asset::{ImageData, MaterialData, MeshData, ModelData, Primitive};
use ackee_engine::core::log::LogBuffer;
use ackee_engine::core::math::Mat4;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn demo_assets() -> PathBuf {
    root().join("samples/demo_assets")
}

fn render(size: [u32; 2], frames: u32, setup: impl FnOnce(&mut EditorApp)) -> Option<ImageData> {
    let options = EditorOptions {
        scene: Some(demo_assets().join("level.ron")),
        ..Default::default()
    };
    match ackee_editor::screenshot(options, size, frames, LogBuffer::new(100), setup) {
        Ok(image) => Some(image),
        Err(error)
            if error.contains("no suitable GPU adapter")
                && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
        {
            eprintln!("skipping GPU test: {error}");
            None
        }
        Err(error) => panic!("{error}"),
    }
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

fn distinct_colors(image: &ImageData, x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> usize {
    let mut colors = std::collections::HashSet::new();
    for y in y.step_by(5) {
        for x in x.clone().step_by(5) {
            colors.insert(image.pixel(x, y));
        }
    }
    colors.len()
}

/// A folder of things to import, outside any asset directory.
fn art(name: &str) -> PathBuf {
    let dir = root()
        .join("target/ackee-test-scratch/editor-import")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut model = ModelData::default();
    model.materials.push(MaterialData::default());
    model.primitives.push(Primitive::new(
        MeshData::cube(1.0),
        Some(0),
        Mat4::IDENTITY.to_cols_array_2d(),
    ));
    std::fs::write(
        dir.join("crate.glb"),
        ackee_engine::asset::export_glb(&model),
    )
    .unwrap();
    // A texture that is not a multiple of four, which the dialog warns about.
    image::RgbaImage::from_fn(30, 30, |x, y| {
        image::Rgba([(x * 8) as u8, (y * 8) as u8, 90, 255])
    })
    .save(dir.join("rust_diff.png"))
    .unwrap();
    dir
}

#[test]
fn the_import_dialog_shows_a_batch() {
    let dir = art("dialog");
    let files = vec![dir.join("crate.glb"), dir.join("rust_diff.png")];
    // Enough frames for the window to have faded in.
    let Some(image) = render([1600, 900], 24, |app| {
        app.open_import(files, Some(demo_assets().join("models")), None);
        let dialog = app.ui.import.as_mut().unwrap();
        dialog.wait();
        assert_eq!(dialog.items.len(), 2);
        dialog.items[0].item.licence.licence = "CC0-1.0".into();
        dialog.items[0].item.licence.author = "Ackee".into();
        let preview = dialog.items[0].preview().unwrap().as_ref().unwrap();
        assert_eq!(preview.triangles, 12);
        let texture = dialog.items[1].preview().unwrap().as_ref().unwrap();
        assert_eq!(texture.size, Some([30, 30]));
        assert_eq!(texture.warnings.len(), 1, "{:?}", texture.warnings);
    }) else {
        return;
    };
    save(&image, "editor_import_dialog.png");
    assert!(
        distinct_colors(&image, 500..1100, 250..650) > 12,
        "the dialog draws over the editor"
    );
}

#[test]
fn the_asset_inspector_shows_a_model() {
    let Some(image) = render([1600, 900], 6, |app| {
        app.select_asset(demo_assets().join("models/robot.gltf"));
    }) else {
        return;
    };
    save(&image, "editor_asset_model.png");
    // The inspector (right) lists the model's settings, its cost and its report.
    assert!(distinct_colors(&image, 1200..1590, 100..700) > 8);
}

#[test]
fn the_asset_inspector_shows_a_texture() {
    let Some(image) = render([1600, 900], 6, |app| {
        app.select_asset(demo_assets().join("textures/grid.png"));
    }) else {
        return;
    };
    save(&image, "editor_asset_texture.png");
    assert!(distinct_colors(&image, 1200..1590, 100..500) > 8);
}

#[test]
fn the_preview_draws_each_view() {
    let model = demo_assets().join("models/robot.gltf");
    let mut pictures = Vec::new();
    for view in PreviewView::ALL {
        let model = model.clone();
        let Some(image) = render([1600, 900], 8, move |app| {
            app.select_asset(model);
            app.show_tab(Tab::Preview);
            let preview = app
                .ui
                .asset
                .preview
                .get_or_insert_with(|| app.editor.material_preview());
            preview.view = view;
        }) else {
            return;
        };
        save(
            &image,
            &format!("editor_preview_{}.png", view.label().to_lowercase()),
        );
        pictures.push((view, image));
    }
    // The preview sits beside the inspector; each view draws something there, and the views
    // are not all the same picture.
    let region = |image: &ImageData| -> Vec<[u8; 4]> {
        (150..650)
            .step_by(9)
            .flat_map(|y| (1200..1590).step_by(9).map(move |x| (x, y)))
            .map(|(x, y)| image.pixel(x, y))
            .collect()
    };
    for (view, image) in &pictures {
        assert!(
            distinct_colors(image, 1200..1590, 150..650) > 6,
            "{view:?} draws something"
        );
    }
    let lit = region(&pictures[0].1);
    let differing = pictures[1..]
        .iter()
        .filter(|(_, image)| region(image) != lit)
        .count();
    assert!(
        differing >= 3,
        "the views look different ({differing} of 4)"
    );
}

/// A texture a channel at a time in the Preview tab.
#[test]
fn the_preview_shows_a_texture_channel() {
    let texture = demo_assets().join("textures/grid.png");
    let Some(image) = render([1600, 900], 30, |app| {
        app.select_asset(texture);
        app.show_tab(Tab::Preview);
        app.ui.asset.channel = ackee_editor_core::asset_inspector::Channel::R;
    }) else {
        return;
    };
    save(&image, "editor_preview_channel.png");
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != "saves" && entry.file_name() != ".ackee" {
                copy_dir(&entry.path(), &target);
            }
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Models and materials get drawn thumbnails, kept on disk by a hash of the file, and a
/// changed file gets a new one.
#[test]
fn model_and_material_thumbnails_are_drawn_and_redrawn_after_a_change() {
    let dir = root().join("target/ackee-test-scratch/editor-import/thumbnails");
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&demo_assets(), &dir);
    // Spelled as the editor spells its asset root, for the content browser to accept it.
    let dir = ackee_project::normalize(&dir).unwrap();
    let options = || EditorOptions {
        scene: Some(dir.join("level.ron")),
        ..Default::default()
    };
    let cache = dir.join(".ackee/thumbnails");
    let model = dir.join("models/robot.gltf");
    let material = dir.join("materials/gold.material.ron");
    let key = |path: &Path| ackee_editor_core::material_editor::thumbnail_key(path).unwrap();
    let shoot = |folder: &str| {
        let folder = dir.join(folder);
        match ackee_editor::screenshot(options(), [1280, 720], 60, LogBuffer::new(100), |app| {
            app.ui.content_dir = Some(folder);
        }) {
            Ok(image) => Some(image),
            Err(error)
                if error.contains("no suitable GPU adapter")
                    && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
            {
                eprintln!("skipping GPU test: {error}");
                None
            }
            Err(error) => panic!("{error}"),
        }
    };

    let Some(image) = shoot("models") else {
        return;
    };
    save(&image, "editor_model_thumbnails.png");
    assert!(
        cache.join(format!("{}.png", key(&model))).is_file(),
        "the robot was drawn and kept"
    );
    shoot("materials").unwrap();
    let before = key(&material);
    assert!(cache.join(format!("{before}.png")).is_file());

    // Gold becomes blue: a new file, so a new thumbnail.
    let text = std::fs::read_to_string(&material).unwrap();
    std::fs::write(
        &material,
        text.replace("(1.0, 0.72, 0.18, 1.0)", "(0.1, 0.3, 1.0, 1.0)"),
    )
    .unwrap();
    let after = key(&material);
    assert_ne!(before, after);
    let image = shoot("materials").unwrap();
    save(&image, "editor_material_thumbnails.png");
    assert!(
        cache.join(format!("{after}.png")).is_file(),
        "the changed material was drawn again"
    );
}

/// The destination the dialog imports into is the one it was opened on, relative to the
/// asset root.
#[test]
fn the_dialog_imports_where_it_was_opened() {
    let dir = art("destination");
    let options = EditorOptions {
        scene: Some(demo_assets().join("level.ron")),
        ..Default::default()
    };
    let editor = ackee_editor_core::Editor::new(ackee_engine::ecs::World::new(), options).unwrap();
    let mut app = EditorApp::new(editor, LogBuffer::new(10));
    app.open_import(
        vec![dir.join("crate.glb")],
        Some(demo_assets().join("models")),
        None,
    );
    let dialog = app.ui.import.as_ref().unwrap();
    assert_eq!(dialog.into, "models");
    let batch = dialog.batch(&app.editor);
    assert!(batch.into.ends_with(Path::new("models")));
    assert_eq!(batch.items.len(), 1);
}
