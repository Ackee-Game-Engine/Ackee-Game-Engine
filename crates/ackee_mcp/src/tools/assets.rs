//! `assets.*`: the content browser's view of the project, and reading and writing its files.
//!
//! An asset is written only after the type it is classified as has parsed it, so a bad
//! material or scene is refused with the parser's own message instead of landing on disk.

use std::path::Path;

use ackee_editor_core::assets::{AssetKind, classify, classify_ron, list_directory};
use serde_json::{Value, json};

use crate::base64;
use crate::desc::{Args, Param, ParamType, Permission, ResourceTemplateDesc, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, maybe, page};
use crate::toolset::{ResourceContents, ResourceEntry, ToolError, ToolOutput, ToolSet};

/// How much of a file `assets.read` returns when the call does not say.
const DEFAULT_BYTES: i64 = 128 * 1024;
/// The most one read can return, so a big model cannot fill the answer.
const MAX_BYTES: i64 = 4 * 1024 * 1024;
/// The largest asset a client may write.
const MAX_WRITE: usize = 16 * 1024 * 1024;

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "assets.list",
        title: "List assets",
        summary: "Lists a directory under the asset root, folders first.",
        details: "Paths are relative to `project.info`'s `assetRoot` and use forward slashes. \
                  With `recursive` the whole subtree is listed instead of one directory.",
        permission: Permission::Read,
        params: &[
            Param::optional(
                "path",
                ParamType::Path,
                "The directory to list; the asset root when left out",
            ),
            Param::optional("recursive", ParamType::Bool, "List the whole subtree"),
            Param::optional("kind", ParamType::Text, "Only entries of this kind"),
            Param::optional("offset", ParamType::COUNT, "Skip this many entries"),
            Param::optional("limit", ParamType::COUNT, "Return at most this many"),
        ],
        result: "one entry per asset with its path, name, kind, size and whether it can be \
                 placed in a scene, plus the offset to continue from.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.read",
        title: "Read an asset",
        summary: "Returns an asset's contents: text where it is text, base64 otherwise.",
        details: "",
        permission: Permission::Read,
        params: &[
            Param::required("path", ParamType::Path, "The asset, under the asset root"),
            Param::optional(
                "max_bytes",
                ParamType::COUNT,
                "Return at most this many bytes; the rest is marked truncated",
            ),
        ],
        result: "the file's kind, size, encoding and contents.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.write",
        title: "Write an asset",
        summary: "Writes a text asset, after the type it is classified as has parsed it.",
        details: "Scenes, prefabs, materials, physics materials, ragdolls, foliage, terrain \
                  manifests, graphs, input maps and recordings are parsed first, so a file \
                  that would not load is refused with the parser's message. Missing \
                  directories are created. To edit the open scene use `scene.*` instead, so \
                  the change is one undo step.",
        permission: Permission::Edit,
        params: &[
            Param::required("path", ParamType::Path, "The asset, under the asset root"),
            Param::required("text", ParamType::Text, "The whole file"),
            Param::optional(
                "kind",
                ParamType::Text,
                "Parse it as this kind instead of the one its name and contents suggest",
            ),
        ],
        result: "the path written, its kind and its size.",
        read_only: false,
        long_running: false,
    },
];

const TEMPLATES: &[ResourceTemplateDesc] = &[ResourceTemplateDesc {
    uri_template: "ackee://assets/{path}",
    name: "asset",
    title: "Asset",
    summary: "Any file under the project's asset root, by its relative path.",
    mime_type: "text/plain",
}];

/// The `assets.*` tools.
#[derive(Debug)]
pub struct AssetTools {
    session: Shared,
}

impl AssetTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for AssetTools {
    fn area(&self) -> &'static str {
        "assets"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        _ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        match desc.name {
            "assets.list" => list(&self.session.borrow(), args),
            "assets.read" => read(&self.session.borrow(), args),
            "assets.write" => write(&self.session.borrow(), args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }

    fn resource_templates(&self) -> &'static [ResourceTemplateDesc] {
        TEMPLATES
    }

    /// The scene, prefabs and other text assets of the open scene's directory, so a client
    /// that browses resources sees what the content browser shows.
    fn resources(&mut self) -> Vec<ResourceEntry> {
        let session = self.session.borrow();
        let Ok(entries) = list_directory(session.asset_root()) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter(|entry| entry.kind != AssetKind::Folder && is_text(&entry.path))
            .map(|entry| {
                let name = session.asset_name(&entry.path);
                ResourceEntry::new(format!("ackee://assets/{name}"), name, mime_of(&entry.path))
                    .with_summary(entry.kind.label())
            })
            .collect()
    }

    fn read_resource(&mut self, uri: &str) -> Option<Result<Vec<ResourceContents>, ToolError>> {
        let name = uri.strip_prefix("ackee://assets/")?;
        let session = self.session.borrow();
        Some((|| {
            let path = session.asset_path(name)?;
            let bytes = std::fs::read(&path)
                .map_err(|error| ToolError::new(format!("cannot read `{name}`: {error}")))?;
            Ok(vec![match String::from_utf8(bytes) {
                Ok(text) => ResourceContents::text(uri, mime_of(&path), text),
                Err(error) => ResourceContents::blob(uri, mime_of(&path), error.into_bytes()),
            }])
        })())
    }
}

fn list(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let relative = args.opt_text("path")?.unwrap_or_default();
    let dir = session.asset_path(relative)?;
    if !dir.is_dir() {
        return Err(ToolError::new(format!("`{relative}` is not a directory")));
    }
    let wanted = args.opt_text("kind")?.map(str::to_ascii_lowercase);
    let mut entries = Vec::new();
    collect(session, &dir, args.bool("recursive", false)?, &mut entries)?;
    if let Some(wanted) = &wanted {
        entries.retain(|entry| {
            entry["kind"]
                .as_str()
                .is_some_and(|kind| kind.to_ascii_lowercase() == *wanted)
        });
    }
    let total = entries.len();
    let (shown, next) = page(
        &entries,
        args.opt_int("offset")?.unwrap_or(0),
        args.opt_int("limit")?,
    );
    Ok(ToolOutput::json(compact([
        ("root", json!(session.asset_root().to_string_lossy())),
        ("path", json!(session.asset_name(&dir))),
        ("entries", json!(shown)),
        ("total", json!(total)),
        ("nextOffset", next),
    ])))
}

/// One directory, or the whole subtree, as JSON entries.
fn collect(
    session: &Session,
    dir: &Path,
    recursive: bool,
    into: &mut Vec<Value>,
) -> Result<(), ToolError> {
    let entries = list_directory(dir)
        .map_err(|error| ToolError::new(format!("cannot list `{}`: {error}", dir.display())))?;
    for entry in entries {
        let folder = entry.kind == AssetKind::Folder;
        into.push(json!({
            "path": session.asset_name(&entry.path),
            "name": entry.name,
            "kind": entry.kind.label(),
            "bytes": maybe(entry.path.metadata().ok().map(|data| data.len())),
            "placeable": entry.kind.is_placeable(),
        }));
        if folder && recursive {
            collect(session, &entry.path, true, into)?;
        }
    }
    Ok(())
}

fn read(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let relative = args.text("path")?;
    let path = session.asset_path(relative)?;
    let budget = args
        .opt_int("max_bytes")?
        .unwrap_or(DEFAULT_BYTES)
        .clamp(1, MAX_BYTES) as usize;
    let bytes = std::fs::read(&path)
        .map_err(|error| ToolError::new(format!("cannot read `{relative}`: {error}")))?;
    let truncated = bytes.len() > budget;
    let shown = &bytes[..bytes.len().min(budget)];
    let kind = classify(&path);
    let body = match std::str::from_utf8(shown) {
        Ok(text) => json!({ "encoding": "text", "text": text }),
        // Either a binary file or a text file cut mid-character; both come back as bytes.
        Err(_) => json!({ "encoding": "base64", "data": base64::encode(shown) }),
    };
    Ok(ToolOutput::json(compact([
        ("path", json!(session.asset_name(&path))),
        ("kind", json!(kind.label())),
        ("bytes", json!(bytes.len())),
        ("returned", json!(shown.len())),
        ("truncated", json!(truncated)),
        ("encoding", body["encoding"].clone()),
        ("text", body.get("text").cloned().unwrap_or(Value::Null)),
        ("data", body.get("data").cloned().unwrap_or(Value::Null)),
    ])))
}

fn write(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let relative = args.text("path")?;
    let text = args.text("text")?;
    if text.len() > MAX_WRITE {
        return Err(ToolError::new(format!(
            "`{relative}` is {} bytes; at most {MAX_WRITE} can be written in one call",
            text.len()
        )));
    }
    let path = session.asset_path(relative)?;
    if path.is_dir() {
        return Err(ToolError::new(format!("`{relative}` is a directory")));
    }
    let kind = match args.opt_text("kind")? {
        Some(name) => kind_named(name)?,
        // A file that does not exist yet has nothing on disk to classify, so its name
        // decides first and the text being written second.
        None => match classify(&path) {
            AssetKind::Other if is_ron(&path) => classify_ron(text),
            kind => kind,
        },
    };
    check(kind, text, &path)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| ToolError::new(format!("cannot create `{relative}`: {error}")))?;
    }
    std::fs::write(&path, text)
        .map_err(|error| ToolError::new(format!("cannot write `{relative}`: {error}")))?;
    Ok(ToolOutput::json(json!({
        "path": session.asset_name(&path),
        "kind": kind.label(),
        "bytes": text.len(),
    })))
}

/// The kind a client named, by the label `assets.list` reports.
fn kind_named(name: &str) -> Result<AssetKind, ToolError> {
    const KINDS: &[AssetKind] = &[
        AssetKind::Scene,
        AssetKind::Prefab,
        AssetKind::Material,
        AssetKind::PhysicsMaterial,
        AssetKind::Ragdoll,
        AssetKind::Foliage,
        AssetKind::Terrain,
        AssetKind::InputMap,
        AssetKind::InputRecording,
        AssetKind::Graph,
        AssetKind::Other,
    ];
    KINDS
        .iter()
        .copied()
        .find(|kind| kind.label().eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            let labels: Vec<&str> = KINDS.iter().map(|kind| kind.label()).collect();
            ToolError::new(format!(
                "`{name}` is not an asset kind; `kind` takes {}",
                labels.join(", ")
            ))
        })
}

/// Parses `text` as the asset it claims to be, so nothing unloadable is written.
fn check(kind: AssetKind, text: &str, path: &Path) -> Result<(), ToolError> {
    use ackee_engine::scene::format::{MaterialDesc, PhysicsMaterialDesc, SceneFile};
    let refuse = |error: String| Err(ToolError::new(error));
    match kind {
        AssetKind::Scene => SceneFile::parse(text, path)
            .map(drop)
            .or_else(|e| refuse(e.to_string())),
        AssetKind::Prefab => ron::from_str::<ackee_engine::scene::format::EntityDesc>(text)
            .map(drop)
            .or_else(|e| refuse(format!("invalid prefab: {e}"))),
        AssetKind::Material => MaterialDesc::parse(text, path)
            .map(drop)
            .or_else(|e| refuse(e.to_string())),
        AssetKind::PhysicsMaterial => PhysicsMaterialDesc::parse(text, path)
            .map(drop)
            .or_else(|e| refuse(e.to_string())),
        AssetKind::Character => ackee_engine::scene::character::CharacterAsset::parse(text, path)
            .map(drop)
            .or_else(|e| refuse(e.to_string())),
        AssetKind::Ragdoll => ackee_engine::ragdoll::RagdollAsset::parse(text, path)
            .map(drop)
            .or_else(|e| refuse(e.to_string())),
        AssetKind::Foliage => ackee_engine::terrain::foliage::FoliageLayer::parse(text, path)
            .map(drop)
            .or_else(|e| refuse(e.to_string())),
        AssetKind::Terrain => ackee_engine::terrain::TerrainManifest::parse(text, path)
            .map(drop)
            .or_else(|e| refuse(e.to_string())),
        AssetKind::Graph | AssetKind::AnimationGraph => {
            ackee_engine::graph::GraphAsset::parse(text, path)
                .map(drop)
                .or_else(|e| refuse(e.to_string()))
        }
        AssetKind::Rig => ackee_engine::anim::RigAsset::parse(text, path)
            .map(drop)
            .or_else(refuse),
        AssetKind::Retarget => ackee_engine::anim::RetargetProfile::parse(text, path)
            .map(drop)
            .or_else(refuse),
        AssetKind::FaceCapture => ackee_engine::anim::face::FacePerformance::parse(text, path)
            .map(drop)
            .or_else(refuse),
        AssetKind::FaceMap => ackee_engine::anim::face::FaceMap::parse(text, path)
            .map(drop)
            .or_else(refuse),
        AssetKind::InputMap => ron::from_str::<ackee_engine::platform::InputMap>(text)
            .map(drop)
            .or_else(|e| refuse(format!("invalid input map: {e}"))),
        AssetKind::InputRecording => ron::from_str::<ackee_engine::platform::InputRecording>(text)
            .map(drop)
            .or_else(|e| refuse(format!("invalid input recording: {e}"))),
        AssetKind::ModelSettings => ackee_engine::scene::format::ModelSettings::parse(text, path)
            .map(drop)
            .or_else(|e| refuse(e.to_string())),
        // A model, texture or sound is not text, and `Other` has no format to check. A virtual
        // mesh is a model with a settings file beside it, so it is not text either.
        AssetKind::Model
        | AssetKind::VirtualMesh
        | AssetKind::Texture
        | AssetKind::Sound
        | AssetKind::Groom => {
            Err(ToolError::new(format!(
                "`{}` is a {} and is not written as text",
                path.display(),
                kind.label().to_lowercase()
            )))
        }
        // A `.ron` file of no particular type still has to be RON, or nothing will read it.
        AssetKind::Other if is_ron(path) => ron::from_str::<ron::Value>(text)
            .map(drop)
            .or_else(|e| refuse(format!("invalid RON: {e}"))),
        // A recipe is the character creator's own file; it is RON, and its shape is the
        // creator's business rather than this tool's.
        AssetKind::CharacterRecipe => ron::from_str::<ron::Value>(text)
            .map(drop)
            .or_else(|e| refuse(format!("invalid RON: {e}"))),
        AssetKind::Folder | AssetKind::Other => Ok(()),
    }
}

fn is_ron(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ron"))
}

/// Whether a file is worth returning as text.
fn is_text(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("ron" | "toml" | "json" | "txt" | "md" | "wgsl" | "rs" | "cpp" | "h" | "hpp")
    )
}

fn mime_of(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("ron") => "text/x-ron",
        Some("toml") => "text/toml",
        Some("json") => "application/json",
        Some("md") => "text/markdown",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("wav") => "audio/wav",
        Some("gltf") => "model/gltf+json",
        Some("glb") => "model/gltf-binary",
        _ if is_text(path) => "text/plain",
        _ => "application/octet-stream",
    }
}
