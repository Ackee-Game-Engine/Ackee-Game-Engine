//! The asset library (Phase 24i): Poly Haven and ambientCG searched, downloaded and brought
//! into the project as one undo step, with the `LICENSES.md` line written.
//!
//! Talking to the sites is `ackee_import::library`'s. Everything here takes a
//! [`Fetch`], which in the editor is the network and in the tests a recording, and none of it
//! runs on its own: the Library tab calls it from worker threads (search, thumbnails and the
//! download) and from the editor's thread (the import, which changes the scene's history).
//!
//! The import goes through the editor's own import steps rather than
//! [`ackee_import::library::import_download`], choosing the files the same way that does, for
//! two reasons that only matter inside an editor: the steps are given the editor's asset root,
//! so a material names its maps relative to the folder the scene is in and not to wherever the
//! nearest `ackee.toml` points; and each step says what it wrote over, so undoing a second
//! download of the same asset puts the first back.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
pub use ackee_import::library::{
    AssetKind as LibraryKind, Downloaded, Fetch, HttpFetch, LibraryAsset, MAX_DOWNLOAD, Query,
    Source, USER_AGENT, default_cache,
};

use crate::editor::Editor;
use crate::history::Edit;
use crate::import::{ImportRecord, Licence, Output, Step, run_step};

/// How many results a search asks for: a screen of tiles, and few requests of a site run by
/// one person.
pub const RESULTS: usize = 48;

/// The longer side of a thumbnail as it is kept.
pub const THUMBNAIL_SIDE: u32 = 256;

/// Searches one library.
pub fn search(fetch: &dyn Fetch, query: &Query) -> Result<Vec<LibraryAsset>, String> {
    ackee_import::library::search(fetch, query)
}

/// Downloads an asset at `resolution` into `cache`, or finds it there.
pub fn download(
    fetch: &dyn Fetch,
    asset: &LibraryAsset,
    resolution: &str,
    cache: &Path,
) -> Result<Downloaded, String> {
    ackee_import::library::download(fetch, asset, resolution, cache)
}

/// Where an asset's thumbnail is kept: `<cache>/thumbs/<source>-<id>.<extension>`, the
/// extension the site's URL has. `None` for an asset without one, or with an id that cannot
/// name a file.
pub fn thumbnail_path(cache: &Path, asset: &LibraryAsset) -> Option<PathBuf> {
    let url = asset.thumbnail.as_deref()?;
    let file = url.rsplit('/').next().unwrap_or_default();
    let file = file.split(['?', '#']).next().unwrap_or_default();
    let extension = Path::new(file)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp"))
        .unwrap_or_else(|| "png".into());
    let safe = |text: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            && !text.starts_with('.')
    };
    if !safe(&asset.id) {
        return None;
    }
    let source = match asset.source {
        Source::PolyHaven => "polyhaven",
        Source::AmbientCg => "ambientcg",
    };
    Some(
        cache
            .join("thumbs")
            .join(format!("{source}-{}.{extension}", asset.id)),
    )
}

/// An asset's thumbnail, fitted into [`THUMBNAIL_SIDE`]: from the cache, or fetched and kept
/// there. A response that is not an image is not kept.
pub fn thumbnail(
    fetch: &dyn Fetch,
    asset: &LibraryAsset,
    cache: &Path,
) -> Result<ackee_engine::asset::ImageData, String> {
    let path = thumbnail_path(cache, asset).ok_or("the asset has no thumbnail")?;
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(_) => {
            let url = asset
                .thumbnail
                .as_deref()
                .ok_or("the asset has no thumbnail")?;
            let bytes = fetch.get(url)?;
            image::load_from_memory(&bytes).map_err(|e| format!("{url}: {e}"))?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            std::fs::write(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            bytes
        }
    };
    let mut image =
        image::load_from_memory(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    // Made smaller when it is larger, and never larger: the tile scales it for the screen.
    if image.width().max(image.height()) > THUMBNAIL_SIDE {
        image = image.thumbnail(THUMBNAIL_SIDE, THUMBNAIL_SIDE);
    }
    let image = image.into_rgba8();
    Ok(ackee_engine::asset::ImageData {
        width: image.width(),
        height: image.height(),
        rgba8: image.into_raw(),
    })
}

/// The licence fields a library asset fills in: its authors, CC0, and its page.
pub fn licence_of(asset: &LibraryAsset) -> Licence {
    Licence {
        author: asset.authors.join(", "),
        licence: LibraryAsset::LICENCE.into(),
        source_url: asset.page.clone(),
    }
}

/// What to do with an asset once it is in.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LibraryImportOptions {
    /// Place a model at this point.
    pub place_at: Option<Vec3>,
    /// Make an HDRI the scene's sky.
    pub set_sky: bool,
}

/// What a download became.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryImport {
    pub kind: LibraryKind,
    /// The file a scene uses: the model, the material, or the sky.
    pub primary: PathBuf,
    /// Every file written.
    pub written: Vec<PathBuf>,
    pub warnings: Vec<String>,
    /// The credit, as [`LibraryAsset::credit`] words it.
    pub credit: String,
    /// The `LICENSES.md` the line went into.
    pub licence_file: Option<PathBuf>,
    /// The entity a model was placed as.
    pub placed: Option<Entity>,
    /// Whether an HDRI became the scene's sky.
    pub sky: bool,
}

/// The import step that brings a download in: a model through the import pipeline, a set of
/// maps as a material, a sky copied as its `.hdr`, each named after the asset's id. The files
/// are picked the way [`ackee_import::library::import_download`] picks them.
fn step_for(download: &Downloaded, into: &Path, asset_root: &Path) -> Result<Step, String> {
    let asset = &download.asset;
    let files: Vec<PathBuf> = download
        .files
        .iter()
        .map(|f| download.dir.join(f))
        .collect();
    let nothing = |what: &str| format!("the download of {} holds no {what}", asset.name);
    Ok(match asset.kind {
        LibraryKind::Model => {
            let model = files
                .iter()
                .find(|f| ackee_import::is_importable(f))
                .ok_or_else(|| nothing("model"))?;
            Step::Model {
                source: model.clone(),
                into: into.to_path_buf(),
                name: Some(asset.id.clone()),
                settings: Default::default(),
                overwrite: true,
                asset_root: asset_root.to_path_buf(),
                // A library model has no mesh maps to bake.
                tool_device: ackee_gpu_jobs::ToolDevice::Auto,
            }
        }
        LibraryKind::Texture => {
            use ackee_import::texture_set::{DetectOptions, detect};
            // A download is one set; the maps the engine has no slot for are left out.
            let set = detect(&files, &DetectOptions::default())
                .into_iter()
                .max_by_key(|set| set.maps.len())
                .ok_or_else(|| nothing("texture maps"))?;
            Step::Material {
                set,
                into: into.to_path_buf(),
                name: Some(asset.id.clone()),
                overwrite: true,
                asset_root: asset_root.to_path_buf(),
            }
        }
        LibraryKind::Hdri => {
            let sky = files
                .iter()
                .find(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("hdr")))
                .ok_or_else(|| nothing(".hdr"))?;
            Step::Copy {
                from: sky.clone(),
                to: into.join(format!("{}.hdr", asset.id)),
            }
        }
    })
}

impl Editor {
    /// Brings a downloaded library asset into `into` (a folder under the asset directory) as
    /// one undo step: its files, its `LICENSES.md` line, and a placed model or the scene's new
    /// sky when `options` asks for them. Undo takes all of it back; redo imports it again from
    /// the download, which stays in the cache.
    pub fn import_library_download(
        &mut self,
        download: &Downloaded,
        into: &Path,
        options: &LibraryImportOptions,
    ) -> Result<LibraryImport, String> {
        self.require_editing()?;
        let into = self.import_folder(into)?;
        let asset = &download.asset;
        let step = step_for(download, &into, self.asset_root())?;
        let first = self.history.next_id();
        let (run, output) = run_step(&step)?;
        let written = run.written().to_vec();
        let (primary, warnings) = match (output, &step) {
            (Output::Model(imported), _) => (imported.model_path.clone(), imported.warnings),
            (Output::Material(material), _) => (material.material.clone(), material.notes),
            (Output::Copied, Step::Copy { to, .. }) => (to.clone(), Vec::new()),
            (Output::Copied, _) => unreachable!("only a copy step copies"),
        };
        let mut record = ImportRecord::default();
        record.add(run);
        let label = format!("Import {} from {}", asset.name, asset.source.label());
        self.history.push(
            Edit::Import {
                record: Arc::new(record),
                present: true,
            },
            &label,
            None,
        );
        self.forget_file_caches();
        if asset.kind == LibraryKind::Model {
            self.sources.note(&primary);
        }

        let source = format!("{}, {}", asset.name, asset.source.label());
        let row = self.licence_row(&into, &primary, &licence_of(asset), &source);
        let licence_file = match self.append_licence_rows(&into, &[row], &label) {
            Ok(file) => Some(file),
            Err(error) => {
                ackee_engine::core::log::warn!(%error, "cannot write the licence line");
                None
            }
        };

        let mut placed = None;
        if asset.kind == LibraryKind::Model
            && let Some(point) = options.place_at
        {
            match self.instantiate(&primary, point) {
                Ok(entity) => placed = Some(entity),
                Err(error) => {
                    ackee_engine::core::log::warn!(%error, "cannot place a library model")
                }
            }
        }
        let mut sky = false;
        if asset.kind == LibraryKind::Hdri && options.set_sky {
            match self.use_as_sky(&primary) {
                Ok(_) => sky = true,
                Err(error) => ackee_engine::core::log::warn!(%error, "cannot set the sky"),
            }
        }

        let steps = (self.history.next_id() - first) as usize;
        self.history.combine_last(steps, &label);
        self.history.seal();
        Ok(LibraryImport {
            kind: asset.kind,
            primary,
            written,
            warnings,
            credit: asset.credit(),
            licence_file,
            placed,
            sky,
        })
    }

    /// Makes an `.hdr` in the asset directory the scene's sky in one step (Phase 50g): a
    /// `*.sky.ron` beside it calibrated to [`crate::sky_tools::DEFAULT_SKY_LUX`] with its sun
    /// extracted, the scene's sky, and the scene's sun light matched to the image's sun. One
    /// undo step. The sky asset it wrote.
    pub fn use_as_sky(&mut self, hdr: &Path) -> Result<std::path::PathBuf, String> {
        self.use_image_as_sky(hdr, crate::sky_tools::DEFAULT_SKY_LUX)
            .map(|(path, _)| path)
    }
}
