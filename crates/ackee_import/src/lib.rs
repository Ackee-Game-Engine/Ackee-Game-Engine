//! Importing assets from other tools (Phase 24).
//!
//! The engine loads one model format, glTF 2.0, and this crate is how everything else becomes
//! it. An import reads a source file — an FBX, an OBJ, a glTF that needs decoding, or a glTF
//! that needs nothing — into [`ModelData`], applies the [`ImportSettings`], and writes the
//! result into the asset directory as a plain `.glb` (or copies a plain glTF as it was), with
//! a `<model>.model.ron` beside it whose `import` section records the source and the settings.
//! That settings file is the whole recipe: [`reimport`] reads it and nothing else.
//!
//! Nothing here is linked into a game. The player, the server and the cook only ever see the
//! glTF this writes, which is what lets the importers use C and C++ libraries while the
//! runtime crates stay pure Rust.
//!
//! An import is deterministic: the same source and the same settings write the same bytes, on
//! any machine and any thread count.

use std::fmt;
use std::path::{Path, PathBuf};

use ackee_asset::ModelData;
pub use ackee_scene::format::{
    AutoLods, ColliderImport, ImportSettings, ModelSettings, TangentImport, UpAxis,
};

pub mod conventions;
mod fbx;
mod gltf_ext;
mod gltf_source;
mod hash;
pub mod lods;
mod obj;
pub mod texture_set;
mod transform;

pub use hash::{hash_bytes, hash_file};
pub use transform::apply_settings;

/// The kinds of file an import reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceFormat {
    /// A `.gltf`, with its buffers and images embedded or beside it.
    Gltf,
    /// A binary `.glb`.
    Glb,
    /// Autodesk FBX, binary or ASCII.
    Fbx,
    /// Wavefront OBJ, with its MTL where it names one.
    Obj,
}

impl SourceFormat {
    /// Every extension an import accepts, lower case, without the dot.
    pub const EXTENSIONS: &'static [&'static str] = &["gltf", "glb", "fbx", "obj"];

    /// The format of a file, by its extension.
    pub fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match extension.as_str() {
            "gltf" => Self::Gltf,
            "glb" => Self::Glb,
            "fbx" => Self::Fbx,
            "obj" => Self::Obj,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Gltf => "glTF",
            Self::Glb => "glTF (binary)",
            Self::Fbx => "FBX",
            Self::Obj => "OBJ",
        }
    }

    /// Whether the engine can load the format as it is, given nothing to decode.
    pub fn is_gltf(self) -> bool {
        matches!(self, Self::Gltf | Self::Glb)
    }
}

/// Whether `path` is a model an import can read.
pub fn is_importable(path: &Path) -> bool {
    SourceFormat::of(path).is_some()
}

/// Why an import failed.
#[derive(Debug)]
pub enum ImportError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The file is not a format an import reads, or uses something the importer does not.
    Unsupported { path: PathBuf, reason: String },
    /// The source could not be read as what it claims to be.
    Source { path: PathBuf, message: String },
    /// The import would overwrite a file it did not write.
    Exists { path: PathBuf },
    /// A model with no import recorded, or whose source has gone.
    NoSource { model: PathBuf, reason: String },
}

impl ImportError {
    pub(crate) fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_owned(),
            source,
        }
    }

    pub(crate) fn source(path: &Path, message: impl Into<String>) -> Self {
        Self::Source {
            path: path.to_owned(),
            message: message.into(),
        }
    }

    pub(crate) fn unsupported(path: &Path, reason: impl Into<String>) -> Self {
        Self::Unsupported {
            path: path.to_owned(),
            reason: reason.into(),
        }
    }
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "`{}`: {source}", path.display()),
            Self::Unsupported { path, reason } => write!(f, "`{}`: {reason}", path.display()),
            Self::Source { path, message } => write!(f, "`{}`: {message}", path.display()),
            Self::Exists { path } => write!(
                f,
                "`{}` already exists and was not imported from this source; \
                 pick another name or delete it first",
                path.display()
            ),
            Self::NoSource { model, reason } => {
                write!(f, "`{}` cannot be reimported: {reason}", model.display())
            }
        }
    }
}

impl std::error::Error for ImportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// A collider an import found in the source by name (`UCX_`, `UBX_`, `USP_`) or made from
/// the settings, written as its own glTF beside the model where it needs one.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedCollider {
    pub shape: ackee_scene::format::ShapeDesc,
    /// Where the shape sits in the model's frame.
    pub transform: [[f32; 4]; 4],
}

/// A source read into memory, with the settings applied, before anything is written.
#[derive(Debug, Clone)]
pub struct SourceModel {
    pub format: SourceFormat,
    pub model: ModelData,
    /// Coarser levels the source carried by name (`_LOD1` onwards), finest first.
    pub lods: Vec<ModelData>,
    /// Meshes the source named as collision, taken out of the model.
    pub collision: Vec<(ColliderKind, ModelData)>,
    /// Everything worth telling the user that did not stop the import.
    pub warnings: Vec<String>,
    /// Whether the source is a glTF the engine can load as it is: nothing to decode and
    /// nothing in the settings that changes it, so it is copied rather than rewritten.
    pub copy_as_is: bool,
}

/// Which of Unreal's collision prefixes a mesh carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColliderKind {
    /// `UCX_`: a convex hull.
    Convex,
    /// `UBX_`: a box.
    Box,
    /// `USP_`: a sphere.
    Sphere,
}

/// Reads a source file and applies `settings` to it, without writing anything.
pub fn read_source(path: &Path, settings: &ImportSettings) -> Result<SourceModel, ImportError> {
    let format = SourceFormat::of(path).ok_or_else(|| {
        ImportError::unsupported(
            path,
            format!(
                "not a model an import reads (it takes {})",
                SourceFormat::EXTENSIONS
                    .iter()
                    .map(|e| format!(".{e}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
    })?;
    if !path.is_file() {
        return Err(ImportError::io(
            path,
            std::io::Error::new(std::io::ErrorKind::NotFound, "no such file"),
        ));
    }
    let mut source = match format {
        SourceFormat::Gltf | SourceFormat::Glb => gltf_source::read(path, settings)?,
        SourceFormat::Fbx => fbx::read(path, settings)?,
        SourceFormat::Obj => obj::read(path, settings)?,
    };
    source.format = format;
    transform::apply_settings(&mut source, settings);
    Ok(source)
}

/// What to import, and where.
#[derive(Debug, Clone)]
pub struct ImportRequest {
    pub source: PathBuf,
    /// The directory the model is written into.
    pub into: PathBuf,
    /// The model's file name without its extension; the source's stem when `None`.
    pub name: Option<String>,
    pub settings: ImportSettings,
    /// Overwrite a model at the destination even when it was not imported from this source.
    pub overwrite: bool,
}

impl ImportRequest {
    pub fn new(source: impl Into<PathBuf>, into: impl Into<PathBuf>) -> Self {
        Self {
            source: source.into(),
            into: into.into(),
            name: None,
            settings: ImportSettings::default(),
            overwrite: false,
        }
    }
}

/// A finished import.
#[derive(Debug, Clone)]
pub struct Imported {
    /// The model the engine loads: the `.glb` written, or the glTF copied.
    pub model_path: PathBuf,
    /// The `<model>.model.ron` beside it.
    pub settings_path: PathBuf,
    /// Every file written, the model and its settings included, in the order written. An
    /// editor's undo deletes these.
    pub written: Vec<PathBuf>,
    /// Whether the source was copied as it was rather than rewritten.
    pub copied: bool,
    pub warnings: Vec<String>,
    /// What was imported, for a report.
    pub model: ModelData,
}

/// Imports a model: reads the source, applies the settings, and writes the model and its
/// settings file into `request.into`.
pub fn import(request: &ImportRequest) -> Result<Imported, ImportError> {
    let source_path = &request.source;
    let mut settings = request.settings.clone();
    let source = read_source(source_path, &settings)?;
    let format = source.format;

    std::fs::create_dir_all(&request.into).map_err(|e| ImportError::io(&request.into, e))?;
    let stem = match &request.name {
        Some(name) => name.clone(),
        None => source_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "model".into()),
    };
    let copied = source.copy_as_is;
    let extension = match (copied, format) {
        (true, SourceFormat::Gltf) => "gltf",
        _ => "glb",
    };
    let model_path = request.into.join(format!("{stem}.{extension}"));
    let settings_path = ModelSettings::path_for(&model_path);

    // Only overwrite what an earlier import of the same source wrote.
    let existing = read_settings(&settings_path);
    if model_path.exists() && !request.overwrite {
        let same_source = existing
            .as_ref()
            .and_then(|s| s.import.as_ref())
            .is_some_and(|i| resolve_source(&model_path, &i.source) == canonical(source_path));
        let same_file = canonical(&model_path) == canonical(source_path);
        if !same_source && !same_file {
            return Err(ImportError::Exists { path: model_path });
        }
    }
    if canonical(&model_path) == canonical(source_path) {
        return Err(ImportError::unsupported(
            source_path,
            "the source is already where the import would write it",
        ));
    }

    let bytes = std::fs::read(source_path).map_err(|e| ImportError::io(source_path, e))?;
    settings.source = source_reference(&model_path, source_path);
    settings.source_hash = hash_bytes(&bytes);

    let mut written = Vec::new();
    if copied {
        written.extend(gltf_source::copy(source_path, &model_path, format)?);
    } else {
        let glb = ackee_asset::export_glb(&source.model);
        write(&model_path, &glb)?;
        written.push(model_path.clone());
    }

    let mut model_settings = existing.unwrap_or_default();
    model_settings.import = Some(settings);
    write(&settings_path, model_settings.to_ron().as_bytes())?;
    written.push(settings_path.clone());

    Ok(Imported {
        model_path,
        settings_path,
        written,
        copied,
        warnings: source.warnings,
        model: source.model,
    })
}

/// Imports a model again from the source its settings file names, with the settings it
/// records, over the files the first import wrote.
pub fn reimport(model: &Path) -> Result<Imported, ImportError> {
    let (settings, source) = recorded_source(model)?;
    let into = model.parent().unwrap_or(Path::new(".")).to_owned();
    let name = model.file_stem().map(|s| s.to_string_lossy().into_owned());
    import(&ImportRequest {
        source,
        into,
        name,
        settings,
        overwrite: true,
    })
}

/// Whether a model's source has changed since it was imported: `None` for a model with no
/// import recorded or whose source cannot be read.
pub fn source_changed(model: &Path) -> Option<bool> {
    let (settings, source) = recorded_source(model).ok()?;
    let hash = hash_file(&source).ok()?;
    Some(hash != settings.source_hash)
}

/// The import a model's settings file records, and where its source is.
pub fn recorded_source(model: &Path) -> Result<(ImportSettings, PathBuf), ImportError> {
    let no_source = |reason: &str| ImportError::NoSource {
        model: model.to_owned(),
        reason: reason.into(),
    };
    let settings = read_settings(&ModelSettings::path_for(model))
        .and_then(|s| s.import)
        .ok_or_else(|| no_source("its settings file records no import"))?;
    let source = resolve_source(model, &settings.source);
    if !source.is_file() {
        return Err(no_source(&format!(
            "its source `{}` is not there",
            source.display()
        )));
    }
    Ok((settings, source))
}

fn read_settings(path: &Path) -> Option<ModelSettings> {
    let text = std::fs::read_to_string(path).ok()?;
    ModelSettings::parse(&text, path).ok()
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), ImportError> {
    std::fs::write(path, bytes).map_err(|e| ImportError::io(path, e))
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// How a model's settings name its source: relative to the model's directory where the
/// relative path stays inside the nearest project (a directory with an `ackee.toml`), so the
/// project can move; absolute otherwise.
pub fn source_reference(model: &Path, source: &Path) -> String {
    let source = canonical(source);
    let dir = canonical(model.parent().unwrap_or(Path::new(".")));
    if let Some(project) = project_root(&dir)
        && source.starts_with(&project)
        && let Some(relative) = relative_path(&dir, &source)
    {
        return relative.replace('\\', "/");
    }
    source.to_string_lossy().replace('\\', "/")
}

/// Where a model's recorded source is.
pub fn resolve_source(model: &Path, reference: &str) -> PathBuf {
    let path = Path::new(reference);
    let joined = if path.is_absolute() {
        path.to_owned()
    } else {
        model.parent().unwrap_or(Path::new(".")).join(path)
    };
    canonical(&joined)
}

fn project_root(dir: &Path) -> Option<PathBuf> {
    let mut dir = dir.to_owned();
    loop {
        if dir.join("ackee.toml").is_file() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// `to` relative to the directory `from`, both absolute.
fn relative_path(from: &Path, to: &Path) -> Option<String> {
    use std::path::Component;
    let from: Vec<Component> = from.components().collect();
    let to: Vec<Component> = to.components().collect();
    if from.first() != to.first() {
        return None;
    }
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from.len() {
        parts.push("..".into());
    }
    for part in &to[common..] {
        parts.push(part.as_os_str().to_string_lossy().into_owned());
    }
    Some(parts.join("/"))
}
