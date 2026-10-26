//! Bringing files from elsewhere into the asset directory (Phase 24): a batch of models and
//! images imported into one folder as one undo step, a licence line for each, models placed
//! where they were dropped, and reimports when a source changes.
//!
//! The work is `ackee_import`'s: it reads an FBX, an OBJ or a glTF, applies the settings and
//! writes a plain glTF with its `<model>.model.ron` beside it. What the editor adds is what an
//! import means to a person at a desk. A batch is one step of the scene's history, so Ctrl+Z
//! takes back the files, the `LICENSES.md` line and the entity placed from them together, and
//! Ctrl+Y brings them back by importing again from the same sources. A file that fails does
//! not stop the rest, and says why. And the sources a project was imported from are watched,
//! so a model re-exported from the tool that made it can be brought in again where it stands.
//!
//! Everything here is headless: the import dialog and the drops are a view over it, and so
//! will the MCP tools be.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use ackee_engine::import_report::LICENCE_FILE;
use ackee_engine::scene::format::ModelSettings;
use ackee_import::texture_set::TextureSet;
pub use ackee_import::{
    AutoLods, ColliderImport, ImportSettings, SourceFormat, TangentImport, UpAxis,
};

use crate::editor::Editor;
use crate::history::Edit;

/// Image files a batch copies into the asset directory as they are. The engine loads PNG,
/// JPEG and `.hdr` today; the rest arrive with Phase 24d's cook and are copied now so a
/// folder of maps can be brought in whole.
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "hdr", "exr", "tga", "tif", "tiff", "webp", "dds", "bmp",
];

/// SPDX identifiers the licence field offers first: the free licences the engine's content
/// rule allows, and a way to say "ours".
pub const COMMON_LICENCES: &[&str] = &[
    "CC0-1.0",
    "CC-BY-4.0",
    "CC-BY-SA-4.0",
    "MIT",
    "Apache-2.0",
    "LicenseRef-Proprietary",
];

/// What a file in a batch is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceKind {
    /// A model `ackee_import` reads.
    Model(SourceFormat),
    /// An image, copied as it is.
    Image,
}

impl SourceKind {
    pub fn of(path: &Path) -> Option<Self> {
        if let Some(format) = SourceFormat::of(path) {
            return Some(Self::Model(format));
        }
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        IMAGE_EXTENSIONS
            .contains(&extension.as_str())
            .then_some(Self::Image)
    }

    /// What the dialog calls it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Model(format) => format.label(),
            Self::Image => "Image",
        }
    }

    pub fn is_model(self) -> bool {
        matches!(self, Self::Model(_))
    }
}

/// Whether a batch can take `path`: a model an importer reads, or an image.
pub fn is_importable(path: &Path) -> bool {
    path.is_file() && SourceKind::of(path).is_some()
}

/// Who made a file and on what terms, as the import dialog asks for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Licence {
    pub author: String,
    /// An SPDX licence identifier or expression: `CC0-1.0`, `CC-BY-4.0`, `MIT OR Apache-2.0`.
    pub licence: String,
    /// Where the file came from, when it came from the web.
    pub source_url: String,
}

impl Licence {
    /// Whether nothing was filled in, which writes no line.
    pub fn is_empty(&self) -> bool {
        self.author.trim().is_empty()
            && self.licence.trim().is_empty()
            && self.source_url.trim().is_empty()
    }

    /// Checks what can be checked without a network: the licence reads as an SPDX
    /// expression and the URL as a URL. Nothing here can tell whether the licence is true.
    pub fn validate(&self) -> Result<(), String> {
        let licence = self.licence.trim();
        if !self.is_empty() && licence.is_empty() {
            return Err("an author or a source needs a licence beside it (CC0-1.0, say)".into());
        }
        let is_id = |word: &str| {
            !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | ':'))
        };
        // An expression is identifiers joined by operators: `MIT OR Apache-2.0`, never two
        // identifiers side by side, which is how "free for anything" is told from a licence.
        let words: Vec<&str> = licence
            .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
            .filter(|w| !w.is_empty())
            .collect();
        let operator = |word: &str| matches!(word, "AND" | "OR" | "WITH");
        let well_formed = words.len() % 2 == 1
            && words.iter().enumerate().all(|(i, word)| match i % 2 {
                0 => is_id(word) && !operator(word),
                _ => operator(word),
            });
        if !licence.is_empty() && !well_formed {
            return Err(format!(
                "`{licence}` is not an SPDX licence identifier (such as CC0-1.0, CC-BY-4.0 \
                 or MIT)"
            ));
        }
        let url = self.source_url.trim();
        if !(url.is_empty() || url.starts_with("https://") || url.starts_with("http://")) {
            return Err(format!("`{url}` is not a web address"));
        }
        Ok(())
    }

    /// The row this licence writes in a `LICENSES.md` for `file` (the file as the licence
    /// file's folder reaches it), imported from `source` (the source's file name).
    ///
    /// Two columns, file and what it is, as every `LICENSES.md` in the repository has them;
    /// `ackee import` only asks that the file's name is in it.
    pub fn line(&self, file: &str, source: &str) -> String {
        let mut what = format!("Imported from `{}`.", cell(source));
        if !self.author.trim().is_empty() {
            what.push_str(&format!(" By {}.", cell(self.author.trim())));
        }
        if !self.licence.trim().is_empty() {
            what.push_str(&format!(" Licence: {}.", cell(self.licence.trim())));
        }
        if !self.source_url.trim().is_empty() {
            what.push_str(&format!(" From <{}>.", cell(self.source_url.trim())));
        }
        format!("| `{}` | {what} |", cell(file))
    }
}

/// Text fit for one cell of a Markdown table: one line, and no bar that would end the cell.
fn cell(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
        .replace('|', "\\|")
        .replace('`', "'")
}

/// One file of a batch and how to import it.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportItem {
    pub source: PathBuf,
    /// The name it gets, without an extension; the source's own when `None`.
    pub name: Option<String>,
    /// How a model is imported. Of it, images read only the preset, which says which way a
    /// normal map called plain `_Normal` points.
    pub settings: ImportSettings,
    pub licence: Licence,
    /// Write over a file at the destination that another source made.
    pub overwrite: bool,
}

impl ImportItem {
    pub fn new(source: impl Into<PathBuf>) -> Self {
        Self {
            source: source.into(),
            name: None,
            settings: ImportSettings::default(),
            licence: Licence::default(),
            overwrite: false,
        }
    }
}

/// Files to import together, as one undo step.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportBatch {
    pub items: Vec<ImportItem>,
    /// The folder they go into: under the asset directory, absolute or relative to it.
    pub into: PathBuf,
    /// Place the models imported at this point in the scene, side by side: what a drop on the
    /// scene view asks for.
    pub place_at: Option<Vec3>,
}

/// A file that arrived.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedFile {
    pub source: PathBuf,
    pub kind: SourceKind,
    /// What the engine loads: the model written, or the image copied.
    pub asset: PathBuf,
    /// Every file written for it.
    pub written: Vec<PathBuf>,
    /// Whether a glTF was copied as it was rather than rewritten.
    pub copied: bool,
    pub warnings: Vec<String>,
}

/// One file's part in a batch.
#[derive(Debug, Clone, PartialEq)]
pub struct FileOutcome {
    pub source: PathBuf,
    pub result: Result<ImportedFile, String>,
}

/// What a batch did, file by file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BatchOutcome {
    pub files: Vec<FileOutcome>,
    /// The entities placed from the models, in the order of the batch.
    pub placed: Vec<Entity>,
    /// The `LICENSES.md` that got lines, if any did.
    pub licence_file: Option<PathBuf>,
    /// Materials made from texture sets in the batch.
    pub materials: Vec<PathBuf>,
}

impl BatchOutcome {
    pub fn imported(&self) -> impl Iterator<Item = &ImportedFile> {
        self.files.iter().filter_map(|f| f.result.as_ref().ok())
    }

    /// The files that failed, and why.
    pub fn failed(&self) -> impl Iterator<Item = (&Path, &str)> {
        self.files.iter().filter_map(|f| match &f.result {
            Ok(_) => None,
            Err(error) => Some((f.source.as_path(), error.as_str())),
        })
    }

    /// One line for the status bar.
    pub fn summary(&self) -> String {
        let done = self.imported().count();
        let failed = self.failed().count();
        let warnings: usize = self.imported().map(|f| f.warnings.len()).sum();
        let mut text = format!("Imported {done} file{}", plural(done));
        if failed > 0 {
            text.push_str(&format!(", {failed} failed"));
        }
        if warnings > 0 {
            text.push_str(&format!(", {warnings} warning{}", plural(warnings)));
        }
        if !self.placed.is_empty() {
            text.push_str(&format!(", placed {}", self.placed.len()));
        }
        text
    }
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// What a source holds, for the dialog to show before anything is written.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourcePreview {
    pub kind: Option<SourceKind>,
    pub primitives: usize,
    pub triangles: usize,
    pub vertices: usize,
    pub materials: usize,
    pub images: usize,
    pub joints: usize,
    pub animations: usize,
    /// An image's size.
    pub size: Option<[u32; 2]>,
    /// Whether a glTF would be copied as it is.
    pub copy_as_is: bool,
    pub warnings: Vec<String>,
    /// An image's picture, at most [`PREVIEW_SIZE`] texels a side: the mips' box filter on
    /// the tool device (Phase 57b), so a 16K texture previews as soon as it is decoded.
    pub thumbnail: Option<ackee_engine::asset::ImageData>,
}

/// The largest side of an image's preview in the import dialog.
pub const PREVIEW_SIZE: u32 = 256;

/// Reads a source with `settings` applied, without writing anything: the import dialog runs
/// this on a worker thread for each file in the batch. An image's preview is reduced on the
/// tool device `auto` picks.
pub fn preview_source(path: &Path, settings: &ImportSettings) -> Result<SourcePreview, String> {
    preview_source_on(path, settings, ackee_gpu_jobs::ToolDevice::Auto)
}

/// [`preview_source`] with an image's preview reduced on `device`: the GPU's box filter is the
/// CPU's to the byte, so `auto` takes it where there is a GPU.
pub fn preview_source_on(
    path: &Path,
    settings: &ImportSettings,
    device: ackee_gpu_jobs::ToolDevice,
) -> Result<SourcePreview, String> {
    let kind = SourceKind::of(path).ok_or_else(|| {
        format!(
            "`{}` is neither a model nor an image this can import",
            path.display()
        )
    })?;
    match kind {
        SourceKind::Model(_) => {
            let source = ackee_import::read_source(path, settings).map_err(|e| e.to_string())?;
            let model = &source.model;
            let triangles = model
                .primitives
                .iter()
                .map(|p| match p.mesh.indices.is_empty() {
                    true => p.mesh.vertex_count() / 3,
                    false => p.mesh.indices.len() / 3,
                })
                .sum();
            Ok(SourcePreview {
                kind: Some(kind),
                primitives: model.primitives.len(),
                triangles,
                vertices: model.primitives.iter().map(|p| p.mesh.vertex_count()).sum(),
                materials: model.materials.len(),
                images: model.images.len(),
                joints: model.skeleton.as_ref().map_or(0, |s| s.joints.len()),
                animations: model.animations.len(),
                size: None,
                copy_as_is: source.copy_as_is,
                warnings: source.warnings,
                thumbnail: None,
            })
        }
        SourceKind::Image => {
            let (width, height) =
                image::image_dimensions(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
            let mut warnings = crate::asset_inspector::texture_warnings(width, height);
            let thumbnail = match image_thumbnail(path, device) {
                Ok(thumbnail) => Some(thumbnail),
                Err(error) => {
                    warnings.push(format!("no preview: {error}"));
                    None
                }
            };
            Ok(SourcePreview {
                kind: Some(kind),
                size: Some([width, height]),
                warnings,
                thumbnail,
                ..Default::default()
            })
        }
    }
}

/// An image decoded and reduced by the mips' box filter (in sRGB, as it is shown) until it is at
/// most [`PREVIEW_SIZE`] a side, on `device`.
fn image_thumbnail(
    path: &Path,
    device: ackee_gpu_jobs::ToolDevice,
) -> Result<ackee_engine::asset::ImageData, String> {
    use ackee_engine::asset::{ColorSpace, SourceImage, gpu_tools};
    let bytes = std::fs::read(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
    let image = SourceImage::decode(path, &bytes)
        .map_err(|e| e.to_string())?
        .into_rgba8(ColorSpace::Srgb);
    gpu_tools::preview_on(&image, ColorSpace::Srgb, PREVIEW_SIZE, device, false)
        .map(|(preview, _)| preview)
}

/// What a batch did to the disk, kept in the history so it can be taken back and done again.
///
/// Undoing deletes what was written and puts back the bytes of anything written over (a
/// reimport's old model, say), then removes the folders the import made if they are empty.
/// Redoing imports again from the recorded sources and settings, which is what the import
/// was: the settings file is the recipe.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImportRecord {
    steps: Vec<Step>,
    written: Vec<PathBuf>,
    replaced: Vec<(PathBuf, Arc<[u8]>)>,
    created_dirs: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    Model {
        source: PathBuf,
        into: PathBuf,
        name: Option<String>,
        settings: ImportSettings,
        overwrite: bool,
        /// What the paths in the model's settings are relative to: the editor's asset root.
        asset_root: PathBuf,
        /// Where its mesh maps are baked (Phase 57h): the editor's tool device.
        tool_device: ackee_gpu_jobs::ToolDevice,
    },
    Copy {
        from: PathBuf,
        to: PathBuf,
    },
    /// A folder's worth of maps written as a `*.material.ron`, by Phase 24d's texture sets.
    Material {
        set: TextureSet,
        into: PathBuf,
        /// The material's name; the set's own when `None`.
        name: Option<String>,
        /// Write over maps and a material in the way, as a library download of the same
        /// asset at another resolution has to.
        overwrite: bool,
        asset_root: PathBuf,
    },
}

/// What a step made, beside the files it wrote.
pub(crate) enum Output {
    Model(Box<ackee_import::Imported>),
    Material(Box<ackee_import::texture_set::WrittenMaterial>),
    Copied,
}

impl ImportRecord {
    /// Every file the import wrote.
    pub fn written(&self) -> &[PathBuf] {
        &self.written
    }

    pub(crate) fn add(&mut self, run: Run) {
        self.steps.push(run.step);
        for path in run.written {
            if !self.written.contains(&path) {
                self.written.push(path);
            }
        }
        for (path, bytes) in run.replaced {
            if !self.replaced.iter().any(|(seen, _)| *seen == path) {
                self.replaced.push((path, bytes));
            }
        }
        for dir in run.created_dirs {
            if !self.created_dirs.contains(&dir) {
                self.created_dirs.push(dir);
            }
        }
    }

    /// Takes the import back. Never fails: a file that cannot be removed is logged and left,
    /// because an undo that stops half way is worse than one that leaves a stray file.
    pub(crate) fn remove(&self) {
        for path in &self.written {
            let restored = self.replaced.iter().any(|(p, _)| p == path);
            if !restored
                && path.is_file()
                && let Err(error) = std::fs::remove_file(path)
            {
                ackee_engine::core::log::warn!(%error, path = %path.display(), "cannot remove an imported file");
            }
        }
        for (path, bytes) in &self.replaced {
            if let Err(error) = std::fs::write(path, bytes) {
                ackee_engine::core::log::warn!(%error, path = %path.display(), "cannot restore a file an import wrote over");
            }
        }
        let mut dirs = self.created_dirs.clone();
        // Deepest first, so a folder emptied by removing its child goes too.
        dirs.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));
        for dir in dirs {
            let empty = std::fs::read_dir(&dir).is_ok_and(|mut entries| entries.next().is_none());
            if empty {
                let _ = std::fs::remove_dir(&dir);
            }
        }
    }

    /// Does the import again from the recorded sources. On a failure, what this attempt
    /// wrote is taken away again.
    pub(crate) fn restore(&self) -> Result<(), String> {
        let mut attempt = ImportRecord::default();
        for step in &self.steps {
            match run_step(step) {
                Ok((run, _)) => attempt.add(run),
                Err(error) => {
                    attempt.remove();
                    return Err(format!("cannot import again: {error}"));
                }
            }
        }
        Ok(())
    }
}

/// One step, run.
pub(crate) struct Run {
    step: Step,
    written: Vec<PathBuf>,
    replaced: Vec<(PathBuf, Arc<[u8]>)>,
    created_dirs: Vec<PathBuf>,
}

impl Run {
    /// Every file the step wrote.
    pub(crate) fn written(&self) -> &[PathBuf] {
        &self.written
    }
}

/// Runs one step: imports or copies, keeps the bytes of whatever it wrote over, and cleans up
/// after a failure. Returns the run and what the step made.
///
/// A model's import says for itself what it wrote over ([`ackee_import::Imported::replaced`]),
/// levels of detail and collision meshes included, so nothing here has to guess at the names
/// an importer gives its files. A copy and a texture set are simple enough to snapshot first.
pub(crate) fn run_step(step: &Step) -> Result<(Run, Output), String> {
    let destinations = step_destinations(step);
    let missing_dirs = missing_dirs(&destinations.paths());
    let present = destinations.present();
    let mut replaced: Vec<(PathBuf, Arc<[u8]>)> = match step {
        Step::Model { .. } => Vec::new(),
        Step::Copy { to, .. } => snapshot(std::slice::from_ref(to)),
        Step::Material {
            set, into, name, ..
        } => snapshot(&material_outputs(set, into, name.as_deref())),
    };
    let result = match step {
        Step::Model {
            source,
            into,
            name,
            settings,
            overwrite,
            asset_root,
            tool_device,
        } => ackee_import::import(&ackee_import::ImportRequest {
            source: source.clone(),
            into: into.clone(),
            name: name.clone(),
            settings: settings.clone(),
            overwrite: *overwrite,
            asset_root: Some(asset_root.clone()),
            tool_device: *tool_device,
        })
        .map(|imported| {
            replaced = imported
                .replaced
                .iter()
                .map(|(path, bytes)| (path.clone(), Arc::from(bytes.as_slice())))
                .collect();
            (imported.written.clone(), Output::Model(Box::new(imported)))
        })
        .map_err(|e| e.to_string()),
        Step::Copy { from, to } => copy_file(from, to).map(|()| (vec![to.clone()], Output::Copied)),
        Step::Material {
            set,
            into,
            name,
            overwrite,
            asset_root,
        } => ackee_import::texture_set::write_material(
            set,
            &ackee_import::texture_set::MaterialRequest {
                name: name.clone(),
                asset_root: Some(asset_root.clone()),
                overwrite: *overwrite,
                // Channel packing on the GPU is the CPU's to the byte (Phase 57b), so `auto`.
                ..ackee_import::texture_set::MaterialRequest::new(into.clone())
            },
        )
        .map(|written| (written.written.clone(), Output::Material(Box::new(written))))
        .map_err(|e| e.to_string()),
    };
    let created_dirs: Vec<PathBuf> = missing_dirs.into_iter().filter(|d| d.is_dir()).collect();
    match result {
        Ok((written, output)) => {
            // Only what a write actually changed needs putting back.
            replaced.retain(|(path, _)| written.contains(path) || !path.is_file());
            Ok((
                Run {
                    step: step.clone(),
                    written,
                    replaced,
                    created_dirs,
                },
                output,
            ))
        }
        Err(error) => {
            // An import that fails does so before it writes, almost always: reading the
            // source is where things go wrong. When a write fails part way, the files that
            // appeared are taken away again and what was snapshotted is put back; a model the
            // importer had already written over stays as it left it, since only a finished
            // import says what it replaced.
            for path in destinations.present() {
                if !present.contains(&path) {
                    let _ = std::fs::remove_file(&path);
                }
            }
            for (path, bytes) in &replaced {
                let _ = std::fs::write(path, bytes);
            }
            for dir in created_dirs.iter().rev() {
                let _ = std::fs::remove_dir(dir);
            }
            Err(error)
        }
    }
}

/// The bytes of those of `paths` that are files, before a step writes over them.
fn snapshot(paths: &[PathBuf]) -> Vec<(PathBuf, Arc<[u8]>)> {
    paths
        .iter()
        .filter(|path| path.is_file())
        .filter_map(|path| Some((path.clone(), Arc::from(std::fs::read(path).ok()?))))
        .collect()
}

/// Every file a texture set can write into `into`: the material, a copy of each map and its
/// settings file, and the maps packed from several, all of which the writer names after the
/// material.
fn material_outputs(set: &TextureSet, into: &Path, name: Option<&str>) -> Vec<PathBuf> {
    let name = name.unwrap_or(&set.name);
    let mut outputs = vec![into.join(format!("{name}.material.ron"))];
    for map in set.maps.values() {
        if let Some(file) = map.file_name() {
            let copy = into.join(file);
            outputs.push(ackee_engine::scene::texture_settings::TextureSettings::path_for(&copy));
            outputs.push(copy);
        }
    }
    if let Ok(entries) = std::fs::read_dir(into) {
        let prefix = format!("{name}_").to_lowercase();
        for entry in entries.flatten() {
            let file = entry.file_name().to_string_lossy().to_lowercase();
            if file.starts_with(&prefix) && entry.path().is_file() {
                outputs.push(entry.path());
            }
        }
    }
    outputs.sort();
    outputs.dedup();
    outputs
}

fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    if !from.is_file() {
        return Err(format!("`{}` is not there", from.display()));
    }
    if to.exists() && canonical(to) == canonical(from) {
        return Err(format!(
            "`{}` is already where the import would put it",
            from.display()
        ));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
    }
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("cannot copy `{}`: {e}", from.display()))
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// Where a step writes, known before it runs: the folders its files land in, and single files
/// outside them. A `.gltf` copied as it is brings the buffers and images it names, at the same
/// paths below the model, which may be in folders of their own.
#[derive(Debug, Default)]
struct Destinations {
    dirs: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

fn step_destinations(step: &Step) -> Destinations {
    match step {
        Step::Copy { to, .. } => Destinations {
            dirs: Vec::new(),
            files: vec![to.clone()],
        },
        Step::Material { into, .. } => Destinations {
            dirs: vec![into.clone()],
            files: Vec::new(),
        },
        Step::Model { source, into, .. } => {
            let mut files = Vec::new();
            if SourceFormat::of(source) == Some(SourceFormat::Gltf) {
                for file in ackee_import::external_files(source).unwrap_or_default() {
                    let inside = file.is_relative()
                        && !file
                            .components()
                            .any(|c| matches!(c, std::path::Component::ParentDir));
                    if inside {
                        files.push(into.join(file));
                    }
                }
            }
            Destinations {
                dirs: vec![into.clone()],
                files,
            }
        }
    }
}

impl Destinations {
    /// A path in each folder and each file, for the folders a step will make.
    fn paths(&self) -> Vec<PathBuf> {
        self.dirs
            .iter()
            .map(|dir| dir.join("file"))
            .chain(self.files.iter().cloned())
            .collect()
    }

    /// The files there now: every file in each folder, and each single file that exists.
    /// What appears between two calls is what the step wrote.
    fn present(&self) -> BTreeSet<PathBuf> {
        let mut present = BTreeSet::new();
        for dir in &self.dirs {
            if let Ok(entries) = std::fs::read_dir(dir) {
                present.extend(
                    entries
                        .flatten()
                        .map(|e| e.path())
                        .filter(|path| path.is_file()),
                );
            }
        }
        present.extend(self.files.iter().filter(|f| f.is_file()).cloned());
        present
    }
}

/// The folders above `outputs` that do not exist yet, which an import will make.
fn missing_dirs(outputs: &[PathBuf]) -> Vec<PathBuf> {
    let mut missing = BTreeSet::new();
    for output in outputs {
        let mut dir = output.parent();
        while let Some(current) = dir {
            if current.as_os_str().is_empty() || current.exists() {
                break;
            }
            missing.insert(current.to_path_buf());
            dir = current.parent();
        }
    }
    missing.into_iter().collect()
}

/// The `LICENSES.md` a file in `dir` is credited in: the first one on the way up from `dir`
/// to the asset root, which is where `ackee import` looks, or a new one at the root.
pub fn licence_file_for(asset_root: &Path, dir: &Path) -> PathBuf {
    let mut current = Some(dir);
    while let Some(folder) = current {
        let file = folder.join(LICENCE_FILE);
        if file.is_file() {
            return file;
        }
        if folder == asset_root || !folder.starts_with(asset_root) {
            break;
        }
        current = folder.parent();
    }
    asset_root.join(LICENCE_FILE)
}

/// A `LICENSES.md` with `rows` added: under the table it ends with, or under a new table (and
/// a heading, for a new file).
pub fn licence_text(existing: Option<&str>, root_name: &str, rows: &[String]) -> String {
    let mut text = match existing {
        Some(text) => text.trim_end().to_owned(),
        None => format!(
            "# Where the assets in `{root_name}` came from\n\n\
             Every file imported with its licence filled in has a line here, written by the \
             editor's import dialog. `ackee import` reads this file to tell whether a model is \
             credited."
        ),
    };
    let in_table = text
        .lines()
        .last()
        .is_some_and(|line| line.trim_start().starts_with('|'));
    if !in_table {
        text.push_str("\n\n| File | What it is |\n|---|---|");
    }
    for row in rows {
        text.push('\n');
        text.push_str(row);
    }
    text.push('\n');
    text
}

/// A source that changed since its model was imported.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SourceChange {
    /// The model, in the asset directory.
    pub model: PathBuf,
    /// Where its settings say it came from.
    pub source: PathBuf,
}

/// How often the watched sources are looked at.
pub const SOURCE_POLL: Duration = Duration::from_secs(2);
/// How often the asset directory is walked for models with an import recorded.
const SOURCE_RESCAN: Duration = Duration::from_secs(10);
/// A bound on the settings files a walk reads, which no project should reach.
const MAX_SETTINGS_FILES: usize = 20_000;

#[derive(Debug, Clone)]
struct Watched {
    source: PathBuf,
    /// The source's hash when the model was last imported, from its settings file.
    recorded: String,
    /// The source's modification time and length when it was last hashed, so an unchanged
    /// file is not read again.
    stamp: Option<(Option<SystemTime>, u64)>,
    /// The hash the source had when its change was reported, so a change is reported once.
    reported: Option<String>,
}

/// The sources the `import` sections of a project's model settings name, watched by polling:
/// no file-watcher dependency, and sources outside the project are watched the same way.
#[derive(Debug, Default)]
pub struct SourceWatch {
    root: PathBuf,
    watched: BTreeMap<PathBuf, Watched>,
    pending: BTreeSet<SourceChange>,
    scanned: Option<Instant>,
    polled: Option<Instant>,
}

impl SourceWatch {
    /// Looks at the sources if [`SOURCE_POLL`] has passed, and returns the changes seen for
    /// the first time.
    pub fn poll(&mut self, asset_root: &Path) -> Vec<SourceChange> {
        if self.polled.is_some_and(|at| at.elapsed() < SOURCE_POLL) {
            return Vec::new();
        }
        self.check(asset_root)
    }

    /// Looks at the sources now, and returns the changes seen for the first time.
    pub fn check(&mut self, asset_root: &Path) -> Vec<SourceChange> {
        self.polled = Some(Instant::now());
        if self.root != asset_root {
            *self = Self {
                root: asset_root.to_path_buf(),
                ..Default::default()
            };
        }
        if self.scanned.is_none_or(|at| at.elapsed() >= SOURCE_RESCAN) {
            self.scan();
        }
        let mut new = Vec::new();
        for (model, watched) in &mut self.watched {
            let Ok(metadata) = std::fs::metadata(&watched.source) else {
                continue;
            };
            let stamp = (metadata.modified().ok(), metadata.len());
            if watched.stamp == Some(stamp) {
                continue;
            }
            watched.stamp = Some(stamp);
            let Ok(hash) = ackee_import::hash_file(&watched.source) else {
                continue;
            };
            let change = SourceChange {
                model: model.clone(),
                source: watched.source.clone(),
            };
            if hash == watched.recorded {
                watched.reported = None;
                self.pending.remove(&change);
            } else if watched.reported.as_ref() != Some(&hash) {
                watched.reported = Some(hash);
                self.pending.insert(change.clone());
                new.push(change);
            }
        }
        new
    }

    /// Changes reported and not yet reimported or dismissed.
    pub fn pending(&self) -> Vec<SourceChange> {
        self.pending.iter().cloned().collect()
    }

    /// Stops asking about a change until the source changes again.
    pub fn dismiss(&mut self, model: &Path) {
        self.pending.retain(|change| change.model != model);
    }

    /// Reads a model's settings again: after an import or a reimport has written them.
    pub fn note(&mut self, model: &Path) {
        self.pending.retain(|change| change.model != model);
        match watched_entry(model) {
            Some(mut entry) => {
                // The source was hashed by the import itself, so it needs no reading now.
                entry.stamp = std::fs::metadata(&entry.source)
                    .ok()
                    .map(|m| (m.modified().ok(), m.len()));
                self.watched.insert(model.to_path_buf(), entry);
            }
            None => {
                self.watched.remove(model);
            }
        }
    }

    /// Forgets a model whose files have gone (an undone import).
    pub fn forget(&mut self, model: &Path) {
        self.watched.remove(model);
        self.pending.retain(|change| change.model != model);
    }

    /// Walks the asset directory for models whose settings record an import.
    fn scan(&mut self) {
        self.scanned = Some(Instant::now());
        let mut found = BTreeMap::new();
        for settings in settings_files(&self.root) {
            let Some(model) = model_of_settings(&settings) else {
                continue;
            };
            let Some(entry) = watched_entry(&model) else {
                continue;
            };
            // Keep what is known about a source that is still the same source.
            let entry = match self.watched.remove(&model) {
                Some(old) if old.source == entry.source && old.recorded == entry.recorded => old,
                _ => entry,
            };
            found.insert(model, entry);
        }
        self.pending
            .retain(|change| found.contains_key(&change.model));
        self.watched = found;
    }
}

fn watched_entry(model: &Path) -> Option<Watched> {
    let path = ModelSettings::path_for(model);
    let text = std::fs::read_to_string(&path).ok()?;
    let import = ModelSettings::parse(&text, &path).ok()?.import?;
    if !model.is_file() {
        return None;
    }
    Some(Watched {
        source: ackee_import::resolve_source(model, &import.source),
        recorded: import.source_hash,
        stamp: None,
        reported: None,
    })
}

/// The model a `<model>.model.ron` belongs to.
fn model_of_settings(settings: &Path) -> Option<PathBuf> {
    let text = settings.to_str()?;
    text.strip_suffix(ackee_engine::scene::format::MODEL_SETTINGS_SUFFIX)
        .map(PathBuf::from)
}

/// Every `*.model.ron` under `root`, hidden folders left out.
fn settings_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.filter_map(Result::ok) {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(_)
                    if path
                        .to_string_lossy()
                        .ends_with(ackee_engine::scene::format::MODEL_SETTINGS_SUFFIX) =>
                {
                    files.push(path);
                    if files.len() >= MAX_SETTINGS_FILES {
                        return files;
                    }
                }
                _ => {}
            }
        }
    }
    files.sort();
    files
}

/// Images in a batch that make one material between them — `rock_diff.png`,
/// `rock_nor_gl.png`, `rock_rough.png` — as Poly Haven, ambientCG, Substance and Quixel name
/// their maps, found by Phase 24d's [`ackee_import::texture_set::detect`].
///
/// A set is two maps or more: one image whose name happens to end in `_diff` is a texture
/// someone wants, not a material they asked for.
///
/// A map called only `_Normal` says nothing about which way its green channel points. When an
/// image in the batch was given a preset for a tool that writes DirectX normal maps
/// (Substance's Unreal preset, say), such a map is read as DirectX and flipped; a map that
/// names its convention (`_nor_dx`, `_NormalGL`) is read as it says.
fn texture_sets(batch: &ImportBatch, project: Option<&Path>, asset_root: &Path) -> Vec<TextureSet> {
    let images: Vec<&ImportItem> = batch
        .items
        .iter()
        .filter(|item| SourceKind::of(&item.source) == Some(SourceKind::Image))
        .collect();
    let normal_is_directx = images.iter().any(|item| {
        item.settings.preset.as_deref().is_some_and(|key| {
            ackee_import::presets::find(key, project, Some(asset_root)).is_some_and(|found| {
                found.preset.normal_maps == ackee_import::presets::NormalConvention::DirectX
            })
        })
    });
    let images: Vec<PathBuf> = images.iter().map(|item| item.source.clone()).collect();
    ackee_import::texture_set::detect(
        &images,
        &ackee_import::texture_set::DetectOptions {
            normal_is_directx,
            ..Default::default()
        },
    )
    .into_iter()
    .filter(|set| set.maps.len() >= 2)
    .collect()
}

impl Editor {
    /// The folder the import dialog offers first: the asset directory's `imported` folder
    /// when it has one, else the asset directory itself.
    pub fn default_import_folder(&self) -> PathBuf {
        let imported = self.asset_root().join("imported");
        match imported.is_dir() {
            true => imported,
            false => self.asset_root().to_path_buf(),
        }
    }

    /// Where a destination is, as an absolute path inside the asset directory.
    pub(crate) fn import_folder(&self, into: &Path) -> Result<PathBuf, String> {
        let into = match into.is_absolute() {
            true => into.to_path_buf(),
            false => self.asset_root().join(into),
        };
        if !into.starts_with(self.asset_root()) {
            return Err(format!(
                "`{}` is outside the asset directory `{}`; import into a folder inside it",
                into.display(),
                self.asset_root().display()
            ));
        }
        Ok(into)
    }

    /// Imports a batch of files into one folder, as one undo step: the files, the licence
    /// lines and the entities placed.
    ///
    /// A file that fails is named in the outcome and the rest go on. Only when nothing at all
    /// could be imported is the batch an error, and then nothing was written.
    pub fn import_batch(&mut self, batch: &ImportBatch) -> Result<BatchOutcome, String> {
        self.require_editing()?;
        if batch.items.is_empty() {
            return Err("nothing to import".into());
        }
        let into = self.import_folder(&batch.into)?;
        let first_id = self.history.next_id();
        let mut record = ImportRecord::default();
        let mut outcome = BatchOutcome::default();
        let mut licence_rows: Vec<String> = Vec::new();

        // Maps that make a material between them go in as that material, set by set; every
        // other file goes in on its own.
        let mut results: Vec<Option<Result<ImportedFile, String>>> = vec![None; batch.items.len()];
        let project = self.project().map(|project| project.dir.clone());
        for set in texture_sets(batch, project.as_deref(), self.asset_root()) {
            let members: Vec<usize> = (0..batch.items.len())
                .filter(|&i| set.maps.values().any(|map| *map == batch.items[i].source))
                .collect();
            match self.import_texture_set(set, &into, &mut record) {
                Ok((material, written, notes)) => {
                    for (n, &index) in members.iter().enumerate() {
                        let source = &batch.items[index].source;
                        let copy = into.join(source.file_name().unwrap_or_default());
                        results[index] = Some(Ok(ImportedFile {
                            source: source.clone(),
                            kind: SourceKind::Image,
                            asset: match copy.is_file() {
                                true => copy,
                                false => material.clone(),
                            },
                            // The set's files and notes go with its first map.
                            written: match n {
                                0 => written.clone(),
                                _ => Vec::new(),
                            },
                            copied: false,
                            warnings: match n {
                                0 => notes.clone(),
                                _ => Vec::new(),
                            },
                        }));
                    }
                    outcome.materials.push(material);
                }
                Err(error) => {
                    for index in members {
                        results[index] = Some(Err(error.clone()));
                    }
                }
            }
        }

        for (index, item) in batch.items.iter().enumerate() {
            let result = match results[index].take() {
                Some(result) => result,
                None => self.import_item(item, &into, &mut record),
            };
            if let Ok(file) = &result
                && !item.licence.is_empty()
            {
                let source = item
                    .source
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                licence_rows.push(self.licence_row(&into, &file.asset, &item.licence, &source));
            }
            outcome.files.push(FileOutcome {
                source: item.source.clone(),
                result,
            });
        }
        if outcome.imported().next().is_none() {
            return Err(match outcome.failed().next() {
                Some((source, error)) if outcome.files.len() == 1 => {
                    format!("cannot import `{}`: {error}", source.display())
                }
                _ => "none of the files could be imported".into(),
            });
        }

        let label = match outcome.imported().count() {
            1 => format!(
                "Import {}",
                outcome
                    .imported()
                    .next()
                    .and_then(|f| f.source.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ),
            count => format!("Import {count} files"),
        };
        let models: Vec<PathBuf> = outcome
            .imported()
            .filter(|f| f.kind.is_model())
            .map(|f| f.asset.clone())
            .collect();
        self.history.push(
            Edit::Import {
                record: Arc::new(record),
                present: true,
            },
            &label,
            None,
        );
        self.forget_file_caches();
        for model in &models {
            self.sources.note(model);
        }

        if !licence_rows.is_empty() {
            match self.append_licence_rows(&into, &licence_rows, &label) {
                Ok(file) => outcome.licence_file = Some(file),
                Err(error) => {
                    ackee_engine::core::log::warn!(%error, "cannot write the licence lines")
                }
            }
        }

        if let Some(point) = batch.place_at {
            // The first model lands on the point and the rest in a row to its right, half a
            // metre apart, so a drop of several files does not stack them in one another.
            let mut offset = 0.0f32;
            let mut previous_half: Option<f32> = None;
            for model in &models {
                let half = self.model_width(model) * 0.5;
                if let Some(previous) = previous_half {
                    offset += previous + 0.5 + half;
                }
                previous_half = Some(half);
                match self.instantiate(model, point + Vec3::X * offset) {
                    Ok(entity) => outcome.placed.push(entity),
                    Err(error) => {
                        ackee_engine::core::log::warn!(%error, "cannot place an imported model")
                    }
                }
            }
            if !outcome.placed.is_empty() {
                self.set_selection(outcome.placed.clone());
            }
        }

        let steps = (self.history.next_id() - first_id) as usize;
        self.history.combine_last(steps, &label);
        self.history.seal();
        Ok(outcome)
    }

    /// The `LICENSES.md` row for `asset`, imported into `into` from `source` (a file's name, or
    /// what a library calls the asset), naming the asset as that licence file reaches it.
    pub(crate) fn licence_row(
        &self,
        into: &Path,
        asset: &Path,
        licence: &Licence,
        source: &str,
    ) -> String {
        let licence_file = licence_file_for(self.asset_root(), into);
        let dir = licence_file.parent().unwrap_or(self.asset_root());
        let reference =
            ackee_project::relative_to(asset, dir).unwrap_or_else(|| asset.display().to_string());
        licence.line(&reference, source)
    }

    /// Adds `rows` to the `LICENSES.md` that credits files in `into`, as an undo step labelled
    /// `label` for the caller to combine with the import's. Returns the file written.
    pub(crate) fn append_licence_rows(
        &mut self,
        into: &Path,
        rows: &[String],
        label: &str,
    ) -> Result<PathBuf, String> {
        let licence_file = licence_file_for(self.asset_root(), into);
        let root_name = self
            .asset_root()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "assets".into());
        let before = std::fs::read_to_string(&licence_file).ok();
        let after = licence_text(before.as_deref(), &root_name, rows);
        let relative = licence_file
            .strip_prefix(self.asset_root())
            .map_err(|_| "the licence file is outside the asset directory".to_owned())?
            .to_path_buf();
        self.perform(
            Edit::File {
                path: relative,
                before,
                after: Some(after),
            },
            label,
            None,
        )?;
        Ok(licence_file)
    }

    /// Imports one file of a batch into `into`, adding what it wrote to `record`.
    fn import_item(
        &mut self,
        item: &ImportItem,
        into: &Path,
        record: &mut ImportRecord,
    ) -> Result<ImportedFile, String> {
        item.licence.validate()?;
        let kind = SourceKind::of(&item.source).ok_or_else(|| {
            format!(
                "`{}` is neither a model nor an image this can import",
                item.source.display()
            )
        })?;
        let step = match kind {
            SourceKind::Model(_) => Step::Model {
                source: item.source.clone(),
                into: into.to_path_buf(),
                name: item.name.clone().filter(|n| !n.trim().is_empty()),
                settings: item.settings.clone(),
                overwrite: item.overwrite,
                asset_root: self.asset_root().to_path_buf(),
                tool_device: self.tool_device,
            },
            SourceKind::Image => {
                let name = match &item.name {
                    Some(name) if !name.trim().is_empty() => {
                        let extension = item
                            .source
                            .extension()
                            .map(|e| e.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        format!("{}.{extension}", name.trim())
                    }
                    _ => item
                        .source
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                };
                let to = into.join(name);
                if to.exists() && !item.overwrite && canonical(&to) != canonical(&item.source) {
                    return Err(format!(
                        "`{}` already exists; pick another name or allow overwriting",
                        to.display()
                    ));
                }
                Step::Copy {
                    from: item.source.clone(),
                    to,
                }
            }
        };
        let (run, output) = run_step(&step)?;
        let (asset, copied, warnings) = match (output, &step) {
            (Output::Model(imported), _) => (
                imported.model_path.clone(),
                imported.copied,
                imported.warnings,
            ),
            (_, Step::Copy { to, .. }) => (
                to.clone(),
                false,
                image::image_dimensions(&item.source)
                    .map(|(w, h)| crate::asset_inspector::texture_warnings(w, h))
                    .unwrap_or_default(),
            ),
            _ => unreachable!("a model step makes a model and a copy copies"),
        };
        let file = ImportedFile {
            source: item.source.clone(),
            kind,
            asset,
            written: run.written.clone(),
            copied,
            warnings,
        };
        record.add(run);
        Ok(file)
    }

    /// Writes a texture set as a material into `into`, adding what it wrote to `record`.
    /// Returns the material, the files written and what is worth telling the user.
    fn import_texture_set(
        &mut self,
        set: TextureSet,
        into: &Path,
        record: &mut ImportRecord,
    ) -> Result<(PathBuf, Vec<PathBuf>, Vec<String>), String> {
        let step = Step::Material {
            set,
            into: into.to_path_buf(),
            name: None,
            overwrite: false,
            asset_root: self.asset_root().to_path_buf(),
        };
        let (run, output) = run_step(&step)?;
        let Output::Material(written) = output else {
            unreachable!("a material step makes a material")
        };
        let files = run.written.clone();
        record.add(run);
        Ok((written.material.clone(), files, written.notes))
    }

    /// The model's width along X, for placing several side by side; a metre when its bounds
    /// cannot be read.
    fn model_width(&mut self, model: &Path) -> f32 {
        let Some(relative) = ackee_project::relative_to(model, self.asset_root()) else {
            return 1.0;
        };
        let root = self.asset_root().to_path_buf();
        self.bounds
            .mesh(
                &ackee_engine::scene::format::MeshDesc::Gltf(relative),
                &root,
            )
            .map_or(1.0, |bounds| (bounds.max.x - bounds.min.x).max(0.1))
    }

    /// Imports a model again from the source and the settings its `<model>.model.ron`
    /// records, over the files it was imported to, as an undo step.
    ///
    /// The model keeps its path, so every entity that draws it keeps its place, its material
    /// overrides and its references; the running world picks the new file up by hot reload.
    pub fn reimport_model(&mut self, model: &Path) -> Result<ImportedFile, String> {
        self.require_editing()?;
        let (settings, source) = ackee_import::recorded_source(model).map_err(|e| e.to_string())?;
        let step = Step::Model {
            source: source.clone(),
            into: model.parent().unwrap_or(Path::new(".")).to_path_buf(),
            name: model.file_stem().map(|s| s.to_string_lossy().into_owned()),
            settings,
            overwrite: true,
            asset_root: self.asset_root().to_path_buf(),
            tool_device: self.tool_device,
        };
        let (run, output) = run_step(&step)?;
        let Output::Model(imported) = output else {
            unreachable!("a model step makes a model")
        };
        let file = ImportedFile {
            source,
            kind: SourceKind::of(model).unwrap_or(SourceKind::Model(SourceFormat::Glb)),
            asset: imported.model_path.clone(),
            written: run.written.clone(),
            copied: imported.copied,
            warnings: imported.warnings.clone(),
        };
        let mut record = ImportRecord::default();
        record.add(run);
        let name = model
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.history.push(
            Edit::Import {
                record: Arc::new(record),
                present: true,
            },
            format!("Reimport {name}"),
            None,
        );
        self.history.seal();
        self.forget_file_caches();
        self.sources.note(model);
        Ok(file)
    }

    /// Applies an import record: `present` imports it again, otherwise it is taken back.
    pub(crate) fn apply_import(
        &mut self,
        record: &ImportRecord,
        present: bool,
    ) -> Result<(), String> {
        match present {
            true => record.restore()?,
            false => record.remove(),
        }
        self.forget_file_caches();
        for path in record.written() {
            if path.is_file() {
                self.sources.note(path);
            } else {
                self.sources.forget(path);
            }
        }
        Ok(())
    }

    /// Forgets what the editor read from model files, after files changed under it. The
    /// renderer's copies reload by themselves when the file's time changes.
    pub(crate) fn forget_file_caches(&mut self) {
        self.bounds.clear();
        self.geometry.clear();
        self.models.clear();
    }

    /// Looks at the imported models' sources if a couple of seconds have passed, and returns
    /// the changes seen for the first time: the editor calls this once a frame.
    pub fn poll_source_changes(&mut self) -> Vec<SourceChange> {
        let root = self.asset_root().to_path_buf();
        self.sources.poll(&root)
    }

    /// Looks at the imported models' sources now.
    pub fn check_source_changes(&mut self) -> Vec<SourceChange> {
        let root = self.asset_root().to_path_buf();
        self.sources.check(&root)
    }

    /// Changed sources not yet reimported or dismissed.
    pub fn pending_source_changes(&self) -> Vec<SourceChange> {
        self.sources.pending()
    }

    /// Stops asking to reimport a model until its source changes again.
    pub fn dismiss_source_change(&mut self, model: &Path) {
        self.sources.dismiss(model);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn licence_lines_are_one_table_row() {
        let licence = Licence {
            author: "Jane | Doe".into(),
            licence: "CC-BY-4.0".into(),
            source_url: "https://example.com/crate".into(),
        };
        licence.validate().unwrap();
        let line = licence.line("props/crate.glb", "crate.fbx");
        assert_eq!(
            line,
            "| `props/crate.glb` | Imported from `crate.fbx`. By Jane \\| Doe. Licence: \
             CC-BY-4.0. From <https://example.com/crate>. |"
        );
        assert!(Licence::default().is_empty());
        assert!(
            Licence {
                licence: "MIT OR Apache-2.0".into(),
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
        assert!(
            Licence {
                licence: "free for anything".into(),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Licence {
                author: "Jane".into(),
                ..Default::default()
            }
            .validate()
            .is_err(),
            "an author without a licence says nothing about the terms"
        );
    }

    #[test]
    fn licence_rows_go_under_a_table() {
        let fresh = licence_text(None, "assets", &["| `a.glb` | x |".into()]);
        assert!(fresh.starts_with("# Where the assets in `assets` came from"));
        assert!(fresh.ends_with("| File | What it is |\n|---|---|\n| `a.glb` | x |\n"));
        let existing = "# Credits\n\n| File | What it is |\n|---|---|\n| `b.png` | y |\n";
        let added = licence_text(Some(existing), "assets", &["| `a.glb` | x |".into()]);
        assert_eq!(added, format!("{existing}| `a.glb` | x |\n"));
        let prose = licence_text(Some("# Credits\n\nAll ours."), "assets", &["| r |".into()]);
        assert_eq!(
            prose,
            "# Credits\n\nAll ours.\n\n| File | What it is |\n|---|---|\n| r |\n"
        );
    }

    #[test]
    fn kinds_by_extension() {
        assert_eq!(
            SourceKind::of(Path::new("a/crate.FBX")),
            Some(SourceKind::Model(SourceFormat::Fbx))
        );
        // Motion capture: a skeleton and a clip, which the dialog imports like any model.
        let take = SourceKind::of(Path::new("mocap/02_01.bvh"));
        assert_eq!(take, Some(SourceKind::Model(SourceFormat::Bvh)));
        assert_eq!(take.unwrap().label(), "BVH");
        assert_eq!(
            SourceKind::of(Path::new("rock_diff.png")),
            Some(SourceKind::Image)
        );
        assert_eq!(SourceKind::of(Path::new("notes.txt")), None);
    }
}
