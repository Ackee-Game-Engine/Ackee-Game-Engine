//! The Phase 24 half of `assets.*`: importing, reimporting, settings side-cars, reports,
//! presets and the free asset libraries.
//!
//! Everything that changes the project goes through the editor core, the same functions the
//! import dialog, the asset inspector and the library tab call, so an assistant's import is
//! one step in the same history as a person's and `scene.undo` takes it back.

use std::path::{Path, PathBuf};

use ackee_editor_core::asset_inspector::{
    ModelAsset, TextureInfo, TierCost, encoding_label, inspect_model_file, inspect_texture,
};
use ackee_editor_core::import::{
    BatchOutcome, ImportBatch, ImportItem, ImportedFile, Licence, SourceKind,
};
use ackee_editor_core::library::LibraryImportOptions;
use ackee_engine::core::math::Vec3;
use ackee_engine::import_report::ImportReport;
use ackee_engine::scene::format::ModelSettings;
use ackee_engine::scene::texture_settings::TextureSettings;
use ackee_import::library::{self, AssetKind, LibraryAsset, Query, Source};
use ackee_import::{ColliderImport, ImportSettings, TangentImport, UpAxis};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::desc::Args;
use crate::paths;
use crate::progress::CallCtx;
use crate::session::Session;
use crate::tools::{compact, failed, maybe};
use crate::toolset::{ToolError, ToolOutput};

// ----- Importing ---------------------------------------------------------------------------

pub(super) fn import(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let sources = args.array("sources")?;
    if sources.is_empty() {
        return Err(ToolError::new("`sources` names no files"));
    }
    let sources = sources
        .iter()
        .map(|source| source_path(session, source.as_str().unwrap_or_default()))
        .collect::<Result<Vec<_>, _>>()?;
    let name = args
        .opt_text("name")?
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    if name.is_some() && sources.len() > 1 {
        return Err(ToolError::new(
            "`name` names one file; import several without it and each keeps its own",
        ));
    }
    let into = into_folder(session, args)?;
    let settings = import_settings(session, args)?;
    let licence = licence(args)?;
    let place_at = vec3(args, "place_at")?;
    let overwrite = args.bool("overwrite", false)?;
    let batch = ImportBatch {
        items: sources
            .into_iter()
            .map(|source| ImportItem {
                source,
                name: name.clone(),
                settings: settings.clone(),
                licence: licence.clone(),
                overwrite,
            })
            .collect(),
        into,
        place_at,
    };
    Ok(ToolOutput::json(run_batch(session, &batch)?))
}

/// Runs a batch through the editor and says what it did.
fn run_batch(session: &mut Session, batch: &ImportBatch) -> Result<Value, ToolError> {
    let outcome = failed(session.editor_mut().import_batch(batch))?;
    Ok(outcome_json(session, &outcome))
}

fn outcome_json(session: &Session, outcome: &BatchOutcome) -> Value {
    let files: Vec<Value> = outcome
        .files
        .iter()
        .map(|file| match &file.result {
            Ok(imported) => imported_json(session, imported),
            Err(error) => json!({
                "source": source_name(session, &file.source),
                "error": error,
            }),
        })
        .collect();
    let editor = session.editor();
    // An entity placed and then rebuilt with the world is found again by its scene id; one
    // that has none by now was not kept, and is left out rather than reported wrongly.
    let placed: Vec<u64> = outcome
        .placed
        .iter()
        .filter_map(|entity| editor.scene_id(*entity))
        .collect();
    compact([
        ("summary", json!(outcome.summary())),
        ("files", json!(files)),
        (
            "materials",
            json!(
                outcome
                    .materials
                    .iter()
                    .map(|material| session.asset_name(material))
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "licenceFile",
            maybe(
                outcome
                    .licence_file
                    .as_deref()
                    .map(|file| session.asset_name(file)),
            ),
        ),
        ("placed", json!(placed)),
        (
            "undo",
            maybe(editor.history().undo_label().map(str::to_owned)),
        ),
    ])
}

fn imported_json(session: &Session, file: &ImportedFile) -> Value {
    json!({
        "source": source_name(session, &file.source),
        "kind": file.kind.label(),
        "asset": session.asset_name(&file.asset),
        "written": file
            .written
            .iter()
            .map(|path| session.asset_name(path))
            .collect::<Vec<_>>(),
        "copied": file.copied,
        "warnings": file.warnings,
    })
}

pub(super) fn reimport(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let model = args.opt_text("model")?;
    let all_changed = args.bool("all_changed", false)?;
    let results = match (model, all_changed) {
        (Some(model), false) => {
            let path = session.asset_path(model)?;
            if !path.is_file() {
                return Err(ToolError::new(format!("`{model}` is not a file")));
            }
            let result = session.editor_mut().reimport_model(&path);
            vec![(path, result)]
        }
        (None, true) => session.editor_mut().reimport_changed(),
        _ => {
            return Err(ToolError::new(
                "pass `model`, or `all_changed: true`, but not both",
            ));
        }
    };
    // One model that could not be reimported is the call failing; with `all_changed`, the
    // failures are reported beside the models that did reimport.
    if let [(_, Err(error))] = results.as_slice()
        && !all_changed
    {
        return Err(ToolError::new(error.clone()));
    }
    let models: Vec<Value> = results
        .iter()
        .map(|(model, result)| match result {
            Ok(file) => {
                let mut entry = imported_json(session, file);
                entry["model"] = json!(session.asset_name(model));
                entry
            }
            Err(error) => json!({ "model": session.asset_name(model), "error": error }),
        })
        .collect();
    let reimported = results.iter().filter(|(_, result)| result.is_ok()).count();
    Ok(ToolOutput::json(compact([
        ("reimported", json!(reimported)),
        ("models", json!(models)),
        (
            "undo",
            match reimported {
                0 => Value::Null,
                _ => maybe(session.editor().history().undo_label().map(str::to_owned)),
            },
        ),
    ])))
}

/// A source file a client named: relative to the project, or absolute anywhere.
///
/// A file outside the project is only taken when it is what its name says: a model the
/// importer reads (which parses it) or an image whose header reads as one. That keeps an
/// import from being a way to copy any file on the machine into the project, where the
/// other tools could read it back.
fn source_path(session: &Session, text: &str) -> Result<PathBuf, ToolError> {
    let text = text.trim();
    let candidate = Path::new(text);
    let path = match candidate.is_absolute() {
        true => candidate.to_path_buf(),
        false => session.project_path(text)?,
    };
    if !path.is_file() {
        return Err(ToolError::new(format!("`{text}` is not a file")));
    }
    let kind = SourceKind::of(&path).ok_or_else(|| {
        ToolError::new(format!(
            "`{text}` is neither a model (glTF, GLB, FBX, OBJ, BVH) nor an image"
        ))
    })?;
    let inside = session
        .roots()
        .iter()
        .any(|root| paths::ensure_inside(root, &path).is_ok());
    if !inside && kind == SourceKind::Image {
        inspect_texture(&path).map_err(|error| {
            ToolError::new(format!("`{text}` does not read as an image: {error}"))
        })?;
    }
    Ok(path)
}

/// A source as a client reads it: relative to the project inside it, absolute outside.
fn source_name(session: &Session, path: &Path) -> String {
    match paths::ensure_inside(session.root(), path) {
        Ok(()) => paths::relative(session.root(), path),
        Err(_) => {
            // A path read back from a settings file may be canonical, which on Windows puts
            // the verbatim prefix in front; the client named it without one.
            let text = path.display().to_string();
            let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
            text.replace('\\', "/")
        }
    }
}

/// The folder a call imports into, under the asset root.
fn into_folder(session: &Session, args: &Args) -> Result<PathBuf, ToolError> {
    match args.opt_text("into")? {
        Some(into) => session.asset_path(into),
        None => Ok(session.editor().default_import_folder()),
    }
}

/// The settings a call imports with: the preset's, or the defaults, with `settings` on top.
fn import_settings(session: &Session, args: &Args) -> Result<ImportSettings, ToolError> {
    let mut settings = match args.opt_text("preset")? {
        None => ImportSettings::default(),
        Some(key) => {
            let project = Some(session.root());
            let asset_root = Some(session.asset_root());
            let found = ackee_import::presets::find(key, project, asset_root).ok_or_else(|| {
                let (all, _) = ackee_import::presets::list(project, asset_root);
                let keys: Vec<String> = all.into_iter().map(|preset| preset.key).collect();
                ToolError::new(format!(
                    "there is no import preset `{key}`; there are {}",
                    keys.join(", ")
                ))
            })?;
            found.preset.import_settings(&found.key)
        }
    };
    if let Some(overrides) = args.object("settings")? {
        apply_overrides(&mut settings, overrides)?;
    }
    Ok(settings)
}

/// Applies the `settings` object a call gave. The table has already checked the names and
/// the enums; what is left is the ranges.
fn apply_overrides(
    settings: &mut ImportSettings,
    overrides: &Map<String, Value>,
) -> Result<(), ToolError> {
    let text = |name: &str| overrides.get(name).and_then(Value::as_str);
    if let Some(scale) = overrides.get("scale").and_then(Value::as_f64) {
        if !(scale.is_finite() && scale > 0.0) {
            return Err(ToolError::new("`settings.scale` must be above zero"));
        }
        settings.scale = scale as f32;
    }
    match text("up_axis") {
        Some("y") => settings.up_axis = UpAxis::Y,
        Some("z") => settings.up_axis = UpAxis::Z,
        Some(_) => settings.up_axis = UpAxis::Auto,
        None => {}
    }
    if let Some(merge) = overrides.get("merge_meshes").and_then(Value::as_bool) {
        settings.merge_meshes = merge;
    }
    match text("tangents") {
        Some("regenerate") => settings.tangents = TangentImport::Regenerate,
        Some(_) => settings.tangents = TangentImport::Keep,
        None => {}
    }
    if let Some(collider) = text("collider") {
        settings.collider = match collider {
            "none" => ColliderImport::None,
            "box" => ColliderImport::Box,
            "convex" => ColliderImport::Convex,
            "mesh" => ColliderImport::Mesh,
            "decompose" => ColliderImport::Decompose,
            _ => ColliderImport::Convention,
        };
    }
    if let Some(lods) = overrides.get("lods").and_then(Value::as_object) {
        let mut auto = settings.lods.unwrap_or_default();
        if let Some(count) = lods.get("count").and_then(Value::as_u64) {
            auto.count = count as u32;
        }
        if let Some(ratio) = lods.get("ratio").and_then(Value::as_f64) {
            if !(ratio > 0.0 && ratio < 1.0) {
                return Err(ToolError::new(
                    "`settings.lods.ratio` is a share of the triangles, between 0 and 1",
                ));
            }
            auto.ratio = ratio as f32;
        }
        settings.lods = (auto.count > 0).then_some(auto);
    }
    Ok(())
}

fn licence(args: &Args) -> Result<Licence, ToolError> {
    let Some(fields) = args.object("licence")? else {
        return Ok(Licence::default());
    };
    let text = |name: &str| {
        fields
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let licence = Licence {
        author: text("author"),
        licence: text("licence"),
        source_url: text("url"),
    };
    // Checked once here rather than failing every file of the batch with the same message.
    licence.validate().map_err(ToolError::new)?;
    Ok(licence)
}

fn vec3(args: &Args, name: &str) -> Result<Option<Vec3>, ToolError> {
    let Some(values) = args.opt_array(name)? else {
        return Ok(None);
    };
    let numbers: Vec<f32> = values
        .iter()
        .filter_map(Value::as_f64)
        .map(|value| value as f32)
        .collect();
    match numbers.as_slice() {
        [x, y, z] => Ok(Some(Vec3::new(*x, *y, *z))),
        _ => Err(ToolError::new(format!("`{name}` needs three numbers"))),
    }
}

// ----- Settings side-cars ------------------------------------------------------------------

/// What a settings call is about: a model or a texture, found from its own path or from its
/// side-car's.
enum Target {
    Model(PathBuf),
    Texture(PathBuf),
}

fn target(session: &Session, relative: &str) -> Result<Target, ToolError> {
    let path = session.asset_path(relative)?;
    let text = path.to_string_lossy().into_owned();
    let path = match text
        .strip_suffix(ackee_engine::scene::format::MODEL_SETTINGS_SUFFIX)
        .or_else(|| {
            text.strip_suffix(ackee_engine::scene::texture_settings::TEXTURE_SETTINGS_SUFFIX)
        }) {
        Some(asset) => PathBuf::from(asset),
        None => path,
    };
    if !path.is_file() {
        return Err(ToolError::new(format!("`{relative}` is not a file")));
    }
    match SourceKind::of(&path) {
        Some(SourceKind::Model(format)) if format.is_gltf() => Ok(Target::Model(path)),
        Some(SourceKind::Image) => Ok(Target::Texture(path)),
        _ => Err(ToolError::new(format!(
            "`{relative}` is neither a glTF model nor a texture, which are what have settings"
        ))),
    }
}

pub(super) fn settings_get(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let target = target(session, args.text("path")?)?;
    Ok(ToolOutput::json(settings_json(session, &target)?))
}

fn settings_json(session: &Session, target: &Target) -> Result<Value, ToolError> {
    Ok(match target {
        Target::Model(model) => {
            let side_car = ModelSettings::path_for(model);
            let settings = ModelSettings::load_for(model).map_err(|e| e.to_string())?;
            let source = settings
                .import
                .as_ref()
                .map(|import| ackee_import::resolve_source(model, &import.source));
            compact([
                ("path", json!(session.asset_name(model))),
                ("kind", json!("model")),
                ("sideCar", json!(session.asset_name(&side_car))),
                ("exists", json!(side_car.is_file())),
                ("settings", to_json(&settings)),
                (
                    "source",
                    maybe(source.as_deref().map(|s| source_name(session, s))),
                ),
                (
                    "sourceChanged",
                    maybe(
                        settings
                            .import
                            .as_ref()
                            .and_then(|_| ackee_import::source_changed(model)),
                    ),
                ),
            ])
        }
        Target::Texture(texture) => {
            let side_car = TextureSettings::path_for(texture);
            let settings = TextureSettings::load_for(texture).map_err(|e| e.to_string())?;
            json!({
                "path": session.asset_name(texture),
                "kind": "texture",
                "sideCar": session.asset_name(&side_car),
                "exists": side_car.is_file(),
                "settings": to_json(&settings),
            })
        }
    })
}

pub(super) fn settings_set(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let target = target(session, args.text("path")?)?;
    let patch = args
        .value("settings")?
        .filter(|value| value.is_object())
        .ok_or_else(|| ToolError::new("`settings` must be an object of the fields to change"))?
        .clone();
    let reimported = match &target {
        Target::Model(model) => {
            // The settings file's reader skips fields it does not know, so a misspelt one
            // would be dropped without a word; here it is refused instead. (A texture's
            // settings refuse unknown fields themselves.)
            let mut unknown = unknown_fields::<ModelSettings>(&patch, "");
            if let Some(import) = patch.get("import") {
                unknown.extend(unknown_fields::<ImportSettings>(import, "import."));
            }
            if !unknown.is_empty() {
                return Err(ToolError::new(format!(
                    "a model's settings have no {}; `assets.settings_get` shows the fields",
                    unknown.join(", ")
                )));
            }
            let current = ModelSettings::load_for(model).map_err(|e| e.to_string())?;
            let settings: ModelSettings = merged(&current, &patch)?;
            failed(session.editor_mut().apply_model_settings(model, &settings))?
        }
        Target::Texture(texture) => {
            let current = TextureSettings::load_for(texture).map_err(|e| e.to_string())?;
            let settings: TextureSettings = merged(&current, &patch)?;
            failed(
                session
                    .editor_mut()
                    .set_texture_settings(texture, &settings),
            )?;
            false
        }
    };
    let mut result = settings_json(session, &target)?;
    result["reimported"] = json!(reimported);
    result["undo"] = maybe(session.editor().history().undo_label().map(str::to_owned));
    Ok(ToolOutput::json(result))
}

/// `current` with `patch` merged into it as a JSON merge patch (RFC 7386), read back as the
/// settings type so a field it does not have, or a value of the wrong shape, is refused with
/// the parser's message.
fn merged<T: Serialize + serde::de::DeserializeOwned>(
    current: &T,
    patch: &Value,
) -> Result<T, ToolError> {
    let mut value = to_json(current);
    merge(&mut value, patch);
    serde_json::from_value(value)
        .map_err(|error| ToolError::new(format!("the settings do not read: {error}")))
}

/// The keys of `patch` that `T` has no field for, each written as `prefix` and the key.
fn unknown_fields<T: serde::de::DeserializeOwned>(patch: &Value, prefix: &str) -> Vec<String> {
    let known = field_names::<T>();
    patch
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, _)| key)
        .filter(|key| !known.contains(&key.as_str()))
        .map(|key| format!("`{prefix}{key}`"))
        .collect()
}

/// The names a struct is read by, as its `Deserialize` implementation hands them to the
/// reader: the renamed ones included, and a field added later without a change here.
fn field_names<T: serde::de::DeserializeOwned>() -> &'static [&'static str] {
    use serde::de::{Error, Visitor, value};

    /// A reader that only takes note of the fields it is asked for and reads nothing.
    struct Names(&'static [&'static str]);

    impl<'de> serde::Deserializer<'de> for &mut Names {
        type Error = value::Error;

        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, value::Error> {
            Err(value::Error::custom("only the field names are read"))
        }

        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            _: V,
        ) -> Result<V::Value, value::Error> {
            self.0 = fields;
            Err(value::Error::custom("only the field names are read"))
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
            byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map enum
            identifier ignored_any
        }
    }

    let mut names = Names(&[]);
    // The error is the point: the reader stops as soon as it has the names.
    let _ = T::deserialize(&mut names);
    names.0
}

fn merge(target: &mut Value, patch: &Value) {
    let Value::Object(patch) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let Value::Object(target) = target else {
        return;
    };
    for (key, value) in patch {
        match value {
            Value::Null => {
                target.remove(key);
            }
            _ => merge(target.entry(key.clone()).or_insert(Value::Null), value),
        }
    }
}

/// A value as JSON, with each `f32` written the way it reads (`0.1`, not `0.100000001`):
/// through the text writer, which formats the shortest form, rather than straight to a
/// `Value`, which widens to `f64` first.
fn to_json<T: Serialize>(value: &T) -> Value {
    serde_json::to_string(value)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

// ----- Reports and presets -----------------------------------------------------------------

pub(super) fn report(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = args.opt_text("path")?;
    let source = args.opt_text("source")?;
    let preset = args.opt_text("preset")?;
    let settings = args.object("settings")?;
    match (path, source) {
        (Some(path), None) => {
            if preset.is_some() || settings.is_some() {
                return Err(ToolError::new(
                    "`preset` and `settings` say how a source would import; a model in the \
                     project was imported with its own, which `assets.settings_get` shows",
                ));
            }
            match target(session, path)? {
                Target::Model(model) => {
                    let asset = failed(inspect_model_file(session.asset_root(), &model))?;
                    Ok(ToolOutput::json(model_report(session, &asset)))
                }
                Target::Texture(texture) => {
                    let info = failed(inspect_texture(&texture))?;
                    Ok(ToolOutput::json(texture_report(session, &info)))
                }
            }
        }
        (None, Some(source)) => {
            let file = source_path(session, source)?;
            match SourceKind::of(&file) {
                Some(SourceKind::Image) => {
                    let info = failed(inspect_texture(&file))?;
                    Ok(ToolOutput::json(texture_report(session, &info)))
                }
                _ => {
                    let settings = import_settings(session, args)?;
                    let read =
                        ackee_import::read_source(&file, &settings).map_err(|e| e.to_string())?;
                    let mut report =
                        ImportReport::of_model(&file, Some(session.root()), &read.model);
                    report.file = source_name(session, &file);
                    report.warnings.splice(0..0, read.warnings.iter().cloned());
                    Ok(ToolOutput::json(json!({
                        "kind": "source",
                        "format": read.format.label(),
                        "report": to_json(&report),
                        "costs": { "cookedBytes": report.cooked_bytes },
                        "copyAsIs": read.copy_as_is,
                        "levelsInSource": read.lods.len(),
                        "collisionMeshes": read.collision.len(),
                        "sockets": read.sockets.len(),
                        "settings": to_json(&settings),
                    })))
                }
            }
        }
        _ => Err(ToolError::new("give `path` or `source`, and not both")),
    }
}

fn tiers_json(tiers: &[TierCost]) -> Value {
    json!(
        tiers
            .iter()
            .map(|tier| json!({
                "tier": tier.tier,
                "encoding": encoding_label(tier.encoding),
                "width": tier.width,
                "height": tier.height,
                "bytes": tier.bytes,
            }))
            .collect::<Vec<_>>()
    )
}

fn model_report(session: &Session, asset: &ModelAsset) -> Value {
    let [full, downlevel] = asset.texture_bytes();
    compact([
        ("kind", json!("model")),
        ("path", json!(asset.model)),
        ("report", to_json(&asset.report)),
        (
            "costs",
            json!({
                "cookedBytes": asset.cooked_bytes,
                "textureBytes": { "full": full, "downlevel": downlevel },
                "lods": asset
                    .lods
                    .iter()
                    .map(|lod| compact([
                        ("level", json!(lod.level)),
                        ("model", json!(lod.model)),
                        ("screenSize", to_json(&lod.screen_size)),
                        ("triangles", json!(lod.triangles)),
                        ("vertices", json!(lod.vertices)),
                        ("error", maybe(lod.error.clone())),
                    ]))
                    .collect::<Vec<_>>(),
                "textures": asset
                    .textures
                    .iter()
                    .map(|texture| json!({
                        "label": texture.label,
                        "width": texture.width,
                        "height": texture.height,
                        "tiers": tiers_json(&texture.tiers),
                    }))
                    .collect::<Vec<_>>(),
            }),
        ),
        ("settings", to_json(&asset.settings)),
        (
            "source",
            maybe(asset.source.as_deref().map(|s| source_name(session, s))),
        ),
        ("sourceChanged", maybe(asset.source_changed)),
    ])
}

fn texture_report(session: &Session, info: &TextureInfo) -> Value {
    let inside = session
        .roots()
        .iter()
        .any(|root| paths::ensure_inside(root, &info.path).is_ok());
    let usage = &info.usage;
    json!({
        "kind": "texture",
        "path": match inside {
            true => session.asset_name(&info.path),
            false => source_name(session, &info.path),
        },
        "width": info.width,
        "height": info.height,
        "format": info.format,
        "fileBytes": info.file_bytes,
        "usage": match (usage.normal, usage.data, usage.mask) {
            (true, _, _) => "normal",
            (_, true, _) => "data",
            (_, _, true) => "mask",
            _ => "color",
        },
        "costs": { "tiers": tiers_json(&info.tiers) },
        "warnings": info.warnings,
    })
}

/// `assets.texture_levels` (Phase 75f): a texture cooked as the cook would, level by level.
pub(super) fn texture_levels(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    use ackee_editor_core::asset_inspector as inspector;
    let texture = match target(session, args.text("path")?)? {
        Target::Texture(texture) => texture,
        Target::Model(_) => return Err(ToolError::new("`path` is a model, not a texture")),
    };
    let side = match args.opt_int("max_size")? {
        None => 1024,
        Some(side) if (4..=16384).contains(&side) => side as u32,
        Some(side) => {
            return Err(ToolError::new(format!(
                "`max_size` is {side}; it is a side in texels, 4 to 16384"
            )));
        }
    };
    let settings = match inspector::read_texture_settings(&texture) {
        Some(Ok(settings)) => settings,
        Some(Err(error)) => return Err(ToolError::new(error)),
        None => Default::default(),
    };
    let usage = inspector::usage_by_name(&texture);
    let cooked = failed(inspector::cooked_levels(&texture, &settings, usage, side))?;
    let plain = failed(inspector::cooked_levels(
        &texture,
        &ackee_engine::scene::texture_settings::TextureSettings {
            compression: ackee_engine::scene::texture_settings::TextureCompression::None,
            ..settings.clone()
        },
        usage,
        side,
    ))?;
    let psnr = match cooked.encoding.is_block_compressed() && !cooked.encoding.is_float() {
        true => {
            let decoded = ackee_engine::asset::CookedTexture {
                width: plain.width,
                height: plain.height,
                encoding: plain.encoding,
                levels: plain.levels.clone(),
            };
            Some(cooked.level_psnr(&decoded, 0)).filter(|p| p.is_finite())
        }
        false => None,
    };
    let levels: Vec<Value> = inspector::level_infos(&cooked)
        .iter()
        .map(|level| {
            json!({
                "level": level.level,
                "width": level.width,
                "height": level.height,
                "bytes": level.bytes,
            })
        })
        .collect();
    let total: usize = cooked.levels.iter().map(Vec::len).sum();
    Ok(ToolOutput::json(json!({
        "path": session.asset_name(&texture),
        "encoding": cooked.encoding.label(),
        "width": cooked.width,
        "height": cooked.height,
        "bytes": total,
        "levels": levels,
        "psnr": psnr,
    })))
}

pub(super) fn presets(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let format = args
        .opt_text("format")?
        .map(|format| format.trim().trim_start_matches('.').to_ascii_lowercase());
    let (found, errors) =
        ackee_import::presets::list(Some(session.root()), Some(session.asset_root()));
    let presets: Vec<Value> = found
        .iter()
        .filter(|found| match &format {
            Some(format) => found.preset.suits(Path::new(&format!("source.{format}"))),
            None => true,
        })
        .map(|found| {
            let mut settings = to_json(&found.preset.settings);
            // A preset's settings name no source; the empty field would only confuse.
            if let Some(settings) = settings.as_object_mut() {
                settings.remove("source");
            }
            compact([
                ("key", json!(found.key)),
                ("name", json!(found.preset.name)),
                ("description", json!(found.preset.description)),
                ("formats", json!(found.preset.formats)),
                ("settings", settings),
                ("normalMaps", to_json(&found.preset.normal_maps)),
                (
                    "origin",
                    json!(match found.path {
                        Some(_) => "project",
                        None => "engine",
                    }),
                ),
                (
                    "file",
                    maybe(found.path.as_deref().map(|path| source_name(session, path))),
                ),
            ])
        })
        .collect();
    let errors: Vec<String> = errors.iter().map(ToString::to_string).collect();
    Ok(ToolOutput::json(compact([
        ("presets", json!(presets)),
        (
            "errors",
            match errors.is_empty() {
                true => Value::Null,
                false => json!(errors),
            },
        ),
    ])))
}

// ----- The asset libraries -----------------------------------------------------------------

fn library_source(name: &str) -> Source {
    match name {
        "ambientcg" => Source::AmbientCg,
        _ => Source::PolyHaven,
    }
}

fn library_kind(name: &str) -> AssetKind {
    match name {
        "model" => AssetKind::Model,
        "hdri" => AssetKind::Hdri,
        _ => AssetKind::Texture,
    }
}

fn source_key(source: Source) -> &'static str {
    match source {
        Source::PolyHaven => "polyhaven",
        Source::AmbientCg => "ambientcg",
    }
}

fn kind_key(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Model => "model",
        AssetKind::Texture => "texture",
        AssetKind::Hdri => "hdri",
    }
}

fn library_asset_json(asset: &LibraryAsset) -> Value {
    compact([
        ("source", json!(source_key(asset.source))),
        ("library", json!(asset.source.label())),
        ("id", json!(asset.id)),
        ("name", json!(asset.name)),
        ("kind", json!(kind_key(asset.kind))),
        ("authors", json!(asset.authors)),
        ("page", json!(asset.page)),
        ("thumbnail", maybe(asset.thumbnail.clone())),
        ("resolutions", json!(asset.resolutions)),
        ("licence", json!(LibraryAsset::LICENCE)),
    ])
}

/// The most results a search asks each library for when the call does not say.
const DEFAULT_RESULTS: usize = 20;

pub(super) fn library_search(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let kind = library_kind(args.text("kind")?);
    let text = args.opt_text("text")?.unwrap_or_default().trim().to_owned();
    let limit = args
        .opt_int("limit")?
        .map_or(DEFAULT_RESULTS, |limit| limit.clamp(1, 100) as usize);
    let sources = match args.opt_text("source")? {
        Some(source) => vec![library_source(source)],
        None => Source::ALL.to_vec(),
    };
    let mut found = Vec::new();
    let mut unreachable = Vec::new();
    for source in sources {
        let query = Query {
            source,
            kind,
            text: text.clone(),
            limit,
        };
        match library::search(session.library_mut().fetch(), &query) {
            Ok(assets) => found.extend(assets),
            Err(error) => unreachable.push(json!({
                "source": source_key(source),
                "error": error,
            })),
        }
    }
    if found.is_empty() && !unreachable.is_empty() {
        return Err(ToolError::new("no library could be searched")
            .with_data(json!({ "unreachable": unreachable })));
    }
    session.library_mut().remember(&found);
    Ok(ToolOutput::json(compact([
        (
            "assets",
            json!(found.iter().map(library_asset_json).collect::<Vec<_>>()),
        ),
        (
            "unreachable",
            match unreachable.is_empty() {
                true => Value::Null,
                false => json!(unreachable),
            },
        ),
    ])))
}

/// An asset by its id: the one a search in this session found, or the one a search for its
/// id finds now.
fn find_asset(
    session: &mut Session,
    source: Source,
    kind: AssetKind,
    id: &str,
) -> Result<LibraryAsset, ToolError> {
    if let Some(asset) = session.library().remembered(source, kind, id) {
        return Ok(asset.clone());
    }
    let query = Query {
        source,
        kind,
        text: id.to_owned(),
        limit: 50,
    };
    let found = library::search(session.library_mut().fetch(), &query).map_err(ToolError::new)?;
    session.library_mut().remember(&found);
    found
        .into_iter()
        .find(|asset| asset.id == id)
        .ok_or_else(|| {
            ToolError::new(format!(
                "{} has no {} called `{id}`; `assets.library_search` lists the ids",
                source.label(),
                kind_key(kind)
            ))
        })
}

pub(super) fn library_download(
    session: &mut Session,
    args: &Args,
    ctx: &CallCtx<'_>,
) -> Result<ToolOutput, ToolError> {
    let source = library_source(args.text("source")?);
    let kind = library_kind(args.text("kind")?);
    let id = args.text("id")?.trim();
    let into = into_folder(session, args)?;
    let options = LibraryImportOptions {
        place_at: vec3(args, "place_at")?,
        set_sky: args.bool("set_sky", false)?,
    };

    ctx.progress(0.0, Some(3.0), "finding the asset");
    let asset = find_asset(session, source, kind, id)?;
    let resolution = match args.opt_text("resolution")? {
        Some(resolution) => resolution.trim().to_owned(),
        None => asset.resolutions.first().cloned().ok_or_else(|| {
            ToolError::new(format!(
                "{} lists no resolutions for `{id}`",
                source.label()
            ))
        })?,
    };
    if !asset.resolutions.is_empty() && !asset.resolutions.contains(&resolution) {
        return Err(ToolError::new(format!(
            "`{id}` comes in {}, not `{resolution}`",
            asset.resolutions.join(", ")
        )));
    }

    ctx.check_cancelled()?;
    ctx.progress(1.0, Some(3.0), "downloading");
    let cache = session.library().cache().to_path_buf();
    let downloaded = library::download(session.library_mut().fetch(), &asset, &resolution, &cache)
        .map_err(ToolError::new)?;

    // Cancelled after the download and before the import leaves the files in the cache,
    // where the next download finds them, and nothing in the project.
    ctx.check_cancelled()?;
    ctx.progress(2.0, Some(3.0), "importing");
    // The Library tab's own import, so a download from here is the same undo step, the same
    // files and the same licence line as one a person makes.
    let imported = failed(session.editor_mut().import_library_download(
        &downloaded,
        &into,
        &options,
    ))?;
    ctx.progress(3.0, Some(3.0), "imported");
    let editor = session.editor();
    Ok(ToolOutput::json(compact([
        ("asset", library_asset_json(&asset)),
        ("resolution", json!(resolution)),
        ("primary", json!(session.asset_name(&imported.primary))),
        (
            "written",
            json!(
                imported
                    .written
                    .iter()
                    .map(|path| session.asset_name(path))
                    .collect::<Vec<_>>()
            ),
        ),
        ("warnings", json!(imported.warnings)),
        ("credit", json!(imported.credit)),
        (
            "licenceFile",
            maybe(
                imported
                    .licence_file
                    .as_deref()
                    .map(|file| session.asset_name(file)),
            ),
        ),
        (
            "placed",
            maybe(imported.placed.and_then(|entity| editor.scene_id(entity))),
        ),
        ("sky", json!(imported.sky)),
        (
            "undo",
            maybe(editor.history().undo_label().map(str::to_owned)),
        ),
    ])))
}
