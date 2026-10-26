//! Importing assets from other tools (Phase 24).
//!
//! The engine loads one model format, glTF 2.0, and this crate is how everything else becomes
//! it. An import reads a source file — an FBX, an OBJ, a BVH, a glTF that needs decoding, or a
//! glTF that needs nothing — into [`ModelData`], applies the [`ImportSettings`], and writes the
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
    AutoLods, ColliderImport, ImportSettings, LodDesc, ModelCollider, ModelSettings, ModelSocket,
    ShapeDesc, TangentImport, UpAxis,
};
use glam::Mat4;

pub mod baked_maps;
pub mod bvh;
pub mod channel_pack;
mod colliders;
pub mod conventions;
mod fbx;
mod gltf_ext;
mod gltf_source;
mod hash;
pub mod library;
pub mod lods;
mod material_maps;
mod obj;
pub mod presets;
mod space;
pub mod texture_set;
mod transform;

pub use gltf_source::external_files;
pub use hash::{hash_bytes, hash_file, hash_source};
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
    /// Biovision hierarchy: motion capture, a skeleton and a clip with no mesh.
    Bvh,
}

impl SourceFormat {
    /// Every extension an import accepts, lower case, without the dot.
    pub const EXTENSIONS: &'static [&'static str] = &["gltf", "glb", "fbx", "obj", "bvh"];

    /// The format of a file, by its extension.
    pub fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match extension.as_str() {
            "gltf" => Self::Gltf,
            "glb" => Self::Glb,
            "fbx" => Self::Fbx,
            "obj" => Self::Obj,
            "bvh" => Self::Bvh,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Gltf => "glTF",
            Self::Glb => "glTF (binary)",
            Self::Fbx => "FBX",
            Self::Obj => "OBJ",
            Self::Bvh => "BVH",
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

/// An attachment point a source named `SOCKET_…` where the model has no skeleton to carry
/// it (below a bone it is a joint instead).
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedSocket {
    /// The node's name without its prefix.
    pub name: String,
    /// Where it is in the model's frame.
    pub transform: [[f32; 4]; 4],
}

/// A source read into memory, with the settings applied, before anything is written.
#[derive(Debug, Clone)]
pub struct SourceModel {
    pub format: SourceFormat,
    pub model: ModelData,
    /// Coarser levels the source carried by name (`_LOD1` onwards), finest first.
    pub lods: Vec<ModelData>,
    /// Meshes the source named as collision, taken out of the model, each baked into the
    /// model's frame as plain triangles.
    pub collision: Vec<(ColliderKind, ModelData)>,
    /// `SOCKET_` nodes that are not joints of the model's skeleton.
    pub sockets: Vec<ImportedSocket>,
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
///
/// The naming conventions ([`conventions`]) are applied first, to every format: collision
/// meshes and coarser levels come out of the model, and sockets off the skeleton are listed,
/// and then the settings' scale and up axis move all of it together.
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
        SourceFormat::Bvh => bvh::read(path, settings)?,
    };
    source.format = format;
    if format.is_gltf() {
        conventions::gltf_sockets(path, &mut source);
    }
    conventions::apply(&mut source);
    transform::apply_settings(&mut source, settings);
    let frame = transform::frame_of(settings);
    for socket in &mut source.sockets {
        socket.transform = (frame * Mat4::from_cols_array_2d(&socket.transform)).to_cols_array_2d();
    }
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
    /// The directory the paths in the model's settings are relative to (levels of detail and
    /// collision meshes), as a scene's paths are: the folder of the project's startup scene.
    /// Found from the nearest `ackee.toml` when `None`, and the model's own folder outside a
    /// project or outside that scene's folder.
    pub asset_root: Option<PathBuf>,
    /// Where the settings' mesh maps are baked (Phase 57h): `auto` keeps the CPU, the
    /// reference; the GPU's maps are held to it within a tolerance and come about twenty times
    /// faster.
    pub tool_device: ackee_gpu_jobs::ToolDevice,
}

impl ImportRequest {
    pub fn new(source: impl Into<PathBuf>, into: impl Into<PathBuf>) -> Self {
        Self {
            source: source.into(),
            into: into.into(),
            name: None,
            settings: ImportSettings::default(),
            overwrite: false,
            asset_root: None,
            tool_device: ackee_gpu_jobs::ToolDevice::Auto,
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
    /// Files that were there before and that the import wrote over or removed, with what
    /// they held, in the order they were first touched. An editor's undo writes these back
    /// after deleting [`Imported::written`], so undoing a reimport restores the model it
    /// replaced rather than leaving nothing.
    pub replaced: Vec<(PathBuf, Vec<u8>)>,
    pub warnings: Vec<String>,
    /// What was imported, for a report.
    pub model: ModelData,
}

/// Imports a model: reads the source, applies the settings, and writes the model and its
/// settings file into `request.into`.
pub fn import(request: &ImportRequest) -> Result<Imported, ImportError> {
    let source_path = &request.source;
    let mut settings = request.settings.clone();
    let mut source = read_source(source_path, &settings)?;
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
    let asset_root = match &request.asset_root {
        Some(root) => canonical(root),
        None => default_asset_root(&request.into),
    };
    let mut model_settings = existing.unwrap_or_default();

    // Everything written beside the model: levels of detail, then collision meshes.
    let extras = beside_the_model(&mut source, &settings, &stem);
    let files: Vec<(PathBuf, Vec<u8>)> = extras
        .files
        .iter()
        .map(|(suffix, model)| {
            (
                request.into.join(format!("{stem}{suffix}.glb")),
                ackee_asset::export_glb(model),
            )
        })
        .collect();

    // What an earlier import wrote beside the model, which this one may replace. Anything
    // else in the way is somebody's own file.
    let owned = owned_files(&model_settings, &asset_root, &model_path);
    if !request.overwrite {
        for (path, _) in &files {
            if path.exists() && !owned.contains(&canonical(path)) {
                return Err(ImportError::Exists { path: path.clone() });
            }
        }
    }

    // Maps baked from a high-poly mesh (Phase 57h), before anything is written, so a bake
    // that cannot run leaves the disk as it was. An earlier import's maps may be replaced.
    let baked = match settings.mesh_maps.clone() {
        Some(maps) => {
            let had_maps = model_settings
                .import
                .as_ref()
                .is_some_and(|import| import.mesh_maps.is_some());
            let baked = baked_maps::bake(
                &source.model,
                &maps,
                &settings,
                &model_path,
                &request.into,
                &stem,
                &asset_root,
                request.tool_device,
            )?;
            if !request.overwrite && !had_maps {
                for (path, bytes) in &baked.files {
                    if path.exists() && std::fs::read(path).ok().as_deref() != Some(bytes) {
                        return Err(ImportError::Exists { path: path.clone() });
                    }
                }
            }
            settings.mesh_maps = Some(baked.recorded.clone());
            Some(baked)
        }
        None => None,
    };

    settings.source = source_reference(&model_path, source_path);
    settings.source_hash = hash_source(source_path, &bytes);

    let mut written = Vec::new();
    let mut replaced = Vec::new();
    if copied {
        written.extend(gltf_source::copy(
            source_path,
            &model_path,
            format,
            &mut replaced,
        )?);
    } else {
        let glb = ackee_asset::export_glb(&source.model);
        remember(&mut replaced, &model_path);
        write(&model_path, &glb)?;
        written.push(model_path.clone());
    }
    for (path, bytes) in &files {
        remember(&mut replaced, path);
        write(path, bytes)?;
        written.push(path.clone());
    }
    if let Some(baked) = &baked {
        for (path, bytes) in &baked.files {
            remember(&mut replaced, path);
            write(path, bytes)?;
            written.push(path.clone());
        }
    }
    // Files an earlier import wrote that this one did not, such as a level the source no
    // longer has.
    for stale in &owned {
        if stale.is_file() && !written.iter().any(|w| canonical(w) == *stale) {
            remember(&mut replaced, stale);
            let _ = std::fs::remove_file(stale);
        }
    }

    let reference = |path: &Path| asset_reference(&asset_root, path);
    let file_of = |suffix: &str| reference(&request.into.join(format!("{stem}{suffix}.glb")));

    // Levels: the hand-written ones stay where they are, and this import's follow them.
    model_settings.lods.retain(|level| !level.imported);
    if !extras.levels.is_empty() {
        let first = match model_settings.lods.last() {
            Some(last) => last.screen_size,
            None => lods::FIRST_SCREEN_SIZE,
        };
        if first <= 0.0 {
            source.warnings.push(
                "the levels written by hand end at screen size 0, so the imported levels after \
                 them are never drawn"
                    .into(),
            );
        }
        let sizes = lods::screen_sizes(first, &extras.fractions);
        if model_settings.lods.is_empty() {
            model_settings.lods.push(LodDesc {
                model: None,
                screen_size: sizes[0],
                imported: true,
                ..Default::default()
            });
        }
        for (suffix, size) in extras.levels.iter().zip(&sizes[1..]) {
            model_settings.lods.push(LodDesc {
                model: Some(file_of(suffix)),
                screen_size: *size,
                imported: true,
                ..Default::default()
            });
        }
    }

    model_settings.colliders = extras
        .colliders
        .into_iter()
        .map(|planned| {
            let mut shape = planned.collider.shape;
            let named = match (&planned.mesh, planned.uses_model) {
                (Some((suffix, _)), _) => Some(file_of(suffix)),
                (None, true) => Some(reference(&model_path)),
                (None, false) => None,
            };
            if let Some(named) = named
                && let ShapeDesc::ConvexHull { mesh } | ShapeDesc::TriMesh { mesh } = &mut shape
            {
                *mesh = named;
            }
            let (translation, rotation) = placement(planned.collider.transform);
            ModelCollider {
                shape,
                translation,
                rotation,
            }
        })
        .collect();
    model_settings.sockets = source
        .sockets
        .iter()
        .map(|socket| {
            let (translation, rotation) = placement(socket.transform);
            ModelSocket {
                name: socket.name.clone(),
                translation,
                rotation,
            }
        })
        .collect();

    let mut warnings = source.warnings;
    warnings.extend(extras.warnings);
    if let Some(baked) = baked {
        warnings.extend(baked.notes);
    }
    model_settings.import = Some(settings);
    remember(&mut replaced, &settings_path);
    write(&settings_path, model_settings.to_ron().as_bytes())?;
    written.push(settings_path.clone());

    Ok(Imported {
        model_path,
        settings_path,
        written,
        copied,
        replaced,
        warnings,
        model: source.model,
    })
}

/// What an import writes beside the model, before it is named on disk.
struct Extras {
    /// Files by the suffix after the model's stem, in the order they are written.
    files: Vec<(String, ModelData)>,
    /// The suffixes of the level files listed in the settings, finest first, and each
    /// level's share of the model's triangles.
    levels: Vec<String>,
    fractions: Vec<f32>,
    colliders: Vec<colliders::Planned>,
    warnings: Vec<String>,
}

/// The levels and colliders an import writes: the source's own levels, or generated ones for
/// a static model that has none, and the colliders `settings.collider` asks for.
fn beside_the_model(source: &mut SourceModel, settings: &ImportSettings, stem: &str) -> Extras {
    let skinned = source.model.primitives.iter().any(|p| p.mesh.is_skinned());
    let mut extras = Extras {
        files: Vec::new(),
        levels: Vec::new(),
        fractions: Vec::new(),
        colliders: Vec::new(),
        warnings: Vec::new(),
    };
    let mut levels = std::mem::take(&mut source.lods);
    if let Some(auto) = settings.lods.filter(|auto| auto.count > 0) {
        if skinned {
            extras.warnings.push(
                "the model is skinned, and the simplifier keeps no skin weights, so no levels \
                 of detail are generated"
                    .into(),
            );
        } else if !levels.is_empty() {
            extras.warnings.push(
                "the source carries its own levels of detail (`_LOD1` onwards), so none are \
                 generated"
                    .into(),
            );
        } else {
            levels = lods::generate(&source.model, auto);
        }
    }
    if skinned && !levels.is_empty() {
        extras.warnings.push(format!(
            "the skinned model's levels are written beside it ({stem}_LOD1.glb onwards) but \
             not listed in its settings, which only static models draw from; name them in the \
             character's levels file"
        ));
    }
    let base = space::triangles(&source.model).max(1) as f32;
    for (index, level) in levels.into_iter().enumerate() {
        let suffix = format!("_LOD{}", index + 1);
        if !skinned {
            extras.levels.push(suffix.clone());
            extras
                .fractions
                .push(space::triangles(&level) as f32 / base);
        }
        extras.files.push((suffix, level));
    }

    extras.colliders = colliders::plan(settings.collider, &source.model, &source.collision);
    for planned in &mut extras.colliders {
        if let Some((suffix, model)) = planned.mesh.take() {
            extras.files.push((suffix.clone(), model));
            planned.mesh = Some((suffix, ModelData::default()));
        }
    }
    extras
}

/// The files beside the model that an earlier import wrote, as its settings record them.
fn owned_files(settings: &ModelSettings, asset_root: &Path, model: &Path) -> Vec<PathBuf> {
    let model = canonical(model);
    let levels = settings
        .lods
        .iter()
        .filter(|level| level.imported)
        .filter_map(|level| level.model.as_deref());
    let meshes = settings
        .colliders
        .iter()
        .filter_map(|collider| match &collider.shape {
            ShapeDesc::ConvexHull { mesh } | ShapeDesc::TriMesh { mesh } => Some(mesh.as_str()),
            _ => None,
        });
    levels
        .chain(meshes)
        .map(|path| canonical(&asset_root.join(path)))
        .filter(|path| *path != model)
        .collect()
}

/// A transform's translation and rotation (`[x, y, z, w]`), for the settings file.
fn placement(transform: [[f32; 4]; 4]) -> ([f32; 3], [f32; 4]) {
    let (_, rotation, translation) =
        Mat4::from_cols_array_2d(&transform).to_scale_rotation_translation();
    // Rounded to what a text file should say, so a rotation that is none reads as none.
    let clean = |v: f32| {
        let rounded = (v * 1e6).round() / 1e6;
        if rounded == 0.0 { 0.0 } else { rounded }
    };
    let mut rotation = rotation.normalize().to_array().map(clean);
    if rotation[3] < 0.0 {
        rotation = rotation.map(|v| clean(-v));
    }
    (translation.to_array().map(clean), rotation)
}

/// The asset root when the request names none: the folder of the project's startup scene,
/// where the model is below it, and the model's own folder otherwise.
fn default_asset_root(into: &Path) -> PathBuf {
    let into = canonical(into);
    if let Some(project) = project_root(&into)
        && let Ok(manifest) = ackee_project::Project::load(&project)
        && let Some(scene) = manifest.scene_path()
        && let Some(dir) = scene.parent()
    {
        let dir = canonical(dir);
        if into.starts_with(&dir) {
            return dir;
        }
    }
    into
}

/// How the model's settings name a file beside it: relative to the asset root with forward
/// slashes, as a scene names a model.
fn asset_reference(asset_root: &Path, file: &Path) -> String {
    let file = canonical(file);
    relative_path(asset_root, &file)
        .filter(|relative| !relative.starts_with(".."))
        .unwrap_or_else(|| {
            file.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .replace('\\', "/")
}

/// Imports a model again from the source its settings file names, with the settings it
/// records, over the files the first import wrote.
pub fn reimport(model: &Path) -> Result<Imported, ImportError> {
    reimport_with_root(model, None)
}

/// [`reimport`], with the asset root the settings' paths are relative to named rather than
/// found: what a model in a folder shared by several projects, inside none of them, needs (a
/// sample's `samples/<name>_assets/models`).
pub fn reimport_with_root(
    model: &Path,
    asset_root: Option<PathBuf>,
) -> Result<Imported, ImportError> {
    let (settings, source) = recorded_source(model)?;
    let into = model.parent().unwrap_or(Path::new(".")).to_owned();
    let name = model.file_stem().map(|s| s.to_string_lossy().into_owned());
    import(&ImportRequest {
        source,
        into,
        name,
        settings,
        overwrite: true,
        asset_root,
        tool_device: ackee_gpu_jobs::ToolDevice::Auto,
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

/// Keeps what `path` holds, if anything, before the import writes over it: once per path, so
/// the bytes kept are the ones from before the import began.
pub(crate) fn remember(replaced: &mut Vec<(PathBuf, Vec<u8>)>, path: &Path) {
    if replaced.iter().any(|(kept, _)| kept == path) {
        return;
    }
    if let Ok(bytes) = std::fs::read(path) {
        replaced.push((path.to_owned(), bytes));
    }
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), ImportError> {
    std::fs::write(path, bytes).map_err(|e| ImportError::io(path, e))
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// How a model's settings name its source: relative to the model's directory where both are
/// inside the nearest project (a directory with an `ackee.toml`), or failing that the nearest
/// repository, so moving or cloning it keeps the path good; absolute otherwise. A sample's
/// asset folder is shared by two projects and inside neither, and inside the engine's
/// repository.
pub fn source_reference(model: &Path, source: &Path) -> String {
    let source = canonical(source);
    let dir = canonical(model.parent().unwrap_or(Path::new(".")));
    let anchor = project_root(&dir).or_else(|| repository_root(&dir));
    if let Some(anchor) = anchor
        && source.starts_with(&anchor)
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

/// The nearest directory at or above `dir` with a `.git` (a directory, or the file a worktree
/// has).
fn repository_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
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
