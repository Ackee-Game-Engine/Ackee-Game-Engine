//! The asset library against a recording of Poly Haven's API (Phase 24i): a search lists what
//! the site answered, thumbnails are kept in the cache, a texture set arrives as a material
//! with its `LICENSES.md` line in one undo step, and a sky becomes the scene's environment.
//! Nothing here reaches the network.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ackee_editor_core::library::{self, Fetch, LibraryImportOptions, LibraryKind, Query, Source};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::World;
use ackee_engine::import_report::LICENCE_FILE;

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

/// A private copy of the demo assets with the editor open on its level, and an empty cache.
fn setup(name: &str) -> (Editor, PathBuf, PathBuf) {
    let dir = root().join("target/ackee-test-scratch/library").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(
        &root().join("samples/demo_assets"),
        &dir.join("demo_assets"),
    );
    let editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("demo_assets/level.ron")),
            ..Default::default()
        },
    )
    .unwrap();
    let assets = editor.asset_root().to_path_buf();
    (editor, assets, dir.join("cache"))
}

/// A recording: URL to bytes, and every URL asked for.
struct Recording {
    answers: HashMap<String, Vec<u8>>,
    asked: Mutex<Vec<String>>,
}

impl Fetch for Recording {
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        self.asked.lock().unwrap().push(url.to_owned());
        self.answers
            .get(url)
            .cloned()
            .ok_or_else(|| format!("not recorded: {url}"))
    }
}

fn png(color: [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(8, 8, image::Rgba(color)))
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

fn hdr() -> Vec<u8> {
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
        16,
        8,
        image::Rgb([1.5, 1.0, 0.5]),
    ))
    .write_to(
        &mut std::io::Cursor::new(&mut bytes),
        image::ImageFormat::Hdr,
    )
    .unwrap();
    bytes
}

/// What Poly Haven's API answered for a texture set and a sky, cut down to what is read.
fn poly_haven() -> Recording {
    let json = |value: serde_json::Value| serde_json::to_vec(&value).unwrap();
    let file = |name: &str, bytes: &[u8]| {
        serde_json::json!({"png": {"url": format!("https://dl.polyhaven.org/{name}"),
            "size": bytes.len()}})
    };
    let (diff, normal, arm) = (
        png([200, 100, 50, 255]),
        png([128, 128, 255, 255]),
        png([255, 128, 0, 255]),
    );
    let sky = hdr();
    let mut answers = HashMap::new();
    answers.insert(
        "https://api.polyhaven.com/assets?t=textures".into(),
        json(serde_json::json!({
            "aerial_asphalt_01": {"name": "Aerial Asphalt 01", "download_count": 10,
                "authors": {"Rob Tuytel": "All"}, "max_resolution": [8192, 8192],
                "thumbnail_url": "https://cdn.polyhaven.com/asset_img/thumbs/aerial_asphalt_01.png"},
            "brick_wall_02": {"name": "Brick Wall 02", "download_count": 50,
                "authors": {"Someone": "All"}, "max_resolution": [2048, 2048]}
        })),
    );
    answers.insert(
        "https://api.polyhaven.com/search?q=asphalt&t=textures&limit=48".into(),
        json(serde_json::json!({"results": [{"slug": "aerial_asphalt_01"}]})),
    );
    answers.insert(
        "https://cdn.polyhaven.com/asset_img/thumbs/aerial_asphalt_01.png".into(),
        png([90, 90, 90, 255]),
    );
    answers.insert(
        "https://api.polyhaven.com/files/aerial_asphalt_01".into(),
        json(serde_json::json!({
            "Diffuse": {"1k": file("aerial_asphalt_01_diff_1k.png", &diff)},
            "nor_gl": {"1k": file("aerial_asphalt_01_nor_gl_1k.png", &normal)},
            "arm": {"1k": file("aerial_asphalt_01_arm_1k.png", &arm)}
        })),
    );
    answers.insert(
        "https://dl.polyhaven.org/aerial_asphalt_01_diff_1k.png".into(),
        diff,
    );
    answers.insert(
        "https://dl.polyhaven.org/aerial_asphalt_01_nor_gl_1k.png".into(),
        normal,
    );
    answers.insert(
        "https://dl.polyhaven.org/aerial_asphalt_01_arm_1k.png".into(),
        arm,
    );
    answers.insert(
        "https://api.polyhaven.com/assets?t=hdris".into(),
        json(serde_json::json!({
            "kloofendal_48d_partly_cloudy": {"name": "Kloofendal 48d Partly Cloudy",
                "download_count": 99, "authors": {"Greg Zaal": "All"},
                "max_resolution": [16384, 8192]}
        })),
    );
    answers.insert(
        "https://api.polyhaven.com/files/kloofendal_48d_partly_cloudy".into(),
        json(serde_json::json!({"hdri": {"1k": {"hdr": {
            "url": "https://dl.polyhaven.org/kloofendal_48d_partly_cloudy_1k.hdr",
            "size": sky.len()}}}})),
    );
    answers.insert(
        "https://dl.polyhaven.org/kloofendal_48d_partly_cloudy_1k.hdr".into(),
        sky,
    );
    Recording {
        answers,
        asked: Mutex::new(Vec::new()),
    }
}

fn query(kind: LibraryKind, text: &str) -> Query {
    Query {
        source: Source::PolyHaven,
        kind,
        text: text.into(),
        limit: library::RESULTS,
    }
}

#[test]
fn a_search_lists_what_the_site_answered_and_keeps_thumbnails() {
    let (_, _, cache) = setup("search");
    let fetch = poly_haven();
    let found = library::search(&fetch, &query(LibraryKind::Texture, "asphalt")).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "Aerial Asphalt 01");
    assert_eq!(found[0].authors, ["Rob Tuytel"]);
    assert_eq!(found[0].resolutions, ["1k", "2k", "4k", "8k"]);
    let popular = library::search(&fetch, &query(LibraryKind::Texture, "")).unwrap();
    assert_eq!(popular[0].id, "brick_wall_02", "most downloaded first");

    let thumbnail = library::thumbnail(&fetch, &found[0], &cache).unwrap();
    assert_eq!((thumbnail.width, thumbnail.height), (8, 8));
    let kept = library::thumbnail_path(&cache, &found[0]).unwrap();
    assert!(kept.starts_with(cache.join("thumbs")) && kept.is_file());
    // The second time comes from the cache, without asking the site.
    let asked = fetch.asked.lock().unwrap().len();
    library::thumbnail(&fetch, &found[0], &cache).unwrap();
    assert_eq!(fetch.asked.lock().unwrap().len(), asked);
}

#[test]
fn a_texture_download_imports_as_a_material_in_one_step_with_its_licence_line() {
    let (mut editor, assets, cache) = setup("texture");
    let fetch = poly_haven();
    let asset = library::search(&fetch, &query(LibraryKind::Texture, "asphalt"))
        .unwrap()
        .remove(0);
    let downloaded = library::download(&fetch, &asset, "1k", &cache).unwrap();
    let into = assets.join("library");
    let steps = editor.history().undo_labels().count();
    let imported = editor
        .import_library_download(&downloaded, &into, &LibraryImportOptions::default())
        .unwrap();

    let material = into.join("aerial_asphalt_01.material.ron");
    assert_eq!(imported.primary, material);
    assert!(material.is_file());
    let text = std::fs::read_to_string(&material).unwrap();
    assert!(
        text.contains("library/aerial_asphalt_01_diff_1k.png"),
        "the maps are named from the asset root:\n{text}"
    );
    assert_eq!(editor.history().undo_labels().count(), steps + 1);
    assert_eq!(
        editor.history().undo_label(),
        Some("Import Aerial Asphalt 01 from Poly Haven")
    );

    let licences = assets.join(LICENCE_FILE);
    assert_eq!(imported.licence_file.as_deref(), Some(licences.as_path()));
    let text = std::fs::read_to_string(&licences).unwrap();
    let line = text
        .lines()
        .find(|line| line.contains("aerial_asphalt_01.material.ron"))
        .unwrap_or_else(|| panic!("no line for the material in\n{text}"));
    assert_eq!(
        line,
        "| `library/aerial_asphalt_01.material.ron` | Imported from `Aerial Asphalt 01, Poly \
         Haven`. By Rob Tuytel. Licence: CC0-1.0. From <https://polyhaven.com/a/aerial_asphalt_01>. |"
    );

    editor.undo().unwrap();
    assert!(!into.exists(), "the material, its maps and the folder went");
    assert!(!licences.exists(), "and the licence file the import made");
    editor.redo().unwrap();
    assert!(material.is_file());
    assert!(licences.is_file());
}

#[test]
fn an_hdri_becomes_the_sky_and_undo_puts_the_old_one_back() {
    let (mut editor, assets, cache) = setup("hdri");
    let fetch = poly_haven();
    let asset = library::search(&fetch, &query(LibraryKind::Hdri, ""))
        .unwrap()
        .remove(0);
    assert_eq!(asset.resolutions.first().map(String::as_str), Some("1k"));
    let downloaded = library::download(&fetch, &asset, "1k", &cache).unwrap();
    let before = editor.document().environment.skybox.clone();
    let imported = editor
        .import_library_download(
            &downloaded,
            &assets.join("skies"),
            &LibraryImportOptions {
                set_sky: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(imported.sky);
    assert_eq!(
        imported.primary,
        assets.join("skies/kloofendal_48d_partly_cloudy.hdr")
    );
    // The scene's sky is a sky asset beside the image, calibrated to a day's light, made in
    // the same step (Phase 50g).
    assert_eq!(
        editor.document().environment.skybox.as_deref(),
        Some("skies/kloofendal_48d_partly_cloudy.sky.ron")
    );
    let sky = assets.join("skies/kloofendal_48d_partly_cloudy.sky.ron");
    let asset =
        ackee_engine::asset::sky::SkyAsset::parse(&std::fs::read_to_string(&sky).unwrap()).unwrap();
    assert_eq!(
        asset.exposure,
        ackee_engine::asset::sky::SkyExposure::Lux(20_000.0)
    );
    editor.undo().unwrap();
    assert_eq!(editor.document().environment.skybox, before);
    assert!(!imported.primary.exists());
    assert!(!sky.exists(), "the sky asset went with it");
}
