//! `assets.*`: the content browser's view of the project, and reading and writing its files.
//!
//! An asset is written only after the type it is classified as has parsed it, so a bad
//! material or scene is refused with the parser's own message instead of landing on disk.
//!
//! Phase 24 adds importing (`importing`): files from anywhere brought in through the
//! editor's import pipeline, their settings side-cars read and changed, reports and presets,
//! and the free asset libraries behind the `network` permission.

pub mod database;
mod importing;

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
    // ----- Importing (Phase 24) --------------------------------------------------------------
    ToolDesc {
        name: "assets.import",
        title: "Import files",
        summary: "Imports models and images into a folder under the asset root, as one undo step.",
        details: "Models (glTF, GLB, FBX, OBJ, BVH) are written as the glTF the engine loads with a \
                  `<model>.model.ron` recording the source and settings; images are copied, \
                  and two or more maps named as one texture set (`rock_diff.png`, \
                  `rock_nor_gl.png`) become a material. A source is relative to the project, \
                  or an absolute path anywhere on disk; one outside the project has to be a \
                  model or an image that reads as one. A file that fails is named with why \
                  and the rest go on. `scene.undo` takes back the files, the `LICENSES.md` \
                  line and any entity placed, together.",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "sources",
                ParamType::Array(&ParamType::Text),
                "The files to import: relative to the project, or absolute",
            ),
            Param::optional(
                "into",
                ParamType::Path,
                "The folder under the asset root; `imported` when there is one, the asset \
                 root otherwise",
            ),
            Param::optional(
                "name",
                ParamType::Text,
                "The name the file gets, without an extension; only for one source",
            ),
            Param::optional(
                "preset",
                ParamType::Text,
                "An import preset's key from `assets.presets`, which the settings start from",
            ),
            Param::optional(
                "settings",
                ParamType::Object(SETTINGS),
                "Import settings over the preset's or the defaults",
            ),
            Param::optional(
                "licence",
                ParamType::Object(LICENCE),
                "Who made the files and on what terms, written as a `LICENSES.md` line",
            ),
            Param::optional(
                "place_at",
                VEC3,
                "Place the models imported here in the open scene, side by side, as [x, y, z]",
            ),
            Param::optional(
                "overwrite",
                ParamType::Bool,
                "Write over a file at the destination that another source made",
            ),
        ],
        result: "one entry per source with the asset it became, every file written, whether \
                 it was copied as it was and its warnings, or why it failed; the materials made \
                 from texture sets, the `LICENSES.md` written, the ids of the entities placed \
                 and the undo step's label.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "assets.reimport",
        title: "Reimport",
        summary: "Imports a model again from the source and settings its settings file records.",
        details: "The model keeps its path, so every entity drawing it stays where it is. With \
                  `all_changed` every model whose source changed since it was imported is \
                  reimported, as one undo step.",
        permission: Permission::Edit,
        params: &[
            Param::optional("model", ParamType::Path, "The model, under the asset root"),
            Param::optional(
                "all_changed",
                ParamType::Bool,
                "Reimport every model whose source changed, instead of one model",
            ),
        ],
        result: "one entry per model with its source, the files written and its warnings, or \
                 why it failed, and the undo step's label.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "assets.settings_get",
        title: "Asset settings",
        summary: "Returns a model's or a texture's settings side-car as JSON.",
        details: "A model's is its `<model>.model.ron` (`ModelSettings`), with the `import` \
                  section that records its source and how it was imported; a texture's is its \
                  `<texture>.texture.ron` (`TextureSettings`). A file with no side-car has the \
                  defaults. The path may also name the side-car itself.",
        permission: Permission::Read,
        params: &[Param::required(
            "path",
            ParamType::Path,
            "The model or texture, under the asset root",
        )],
        result: "the kind (`model` or `texture`), the side-car's path and whether it exists, \
                 and the settings; for an imported model also its source and whether that \
                 changed since.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.settings_set",
        title: "Change asset settings",
        summary: "Changes a model's or a texture's settings side-car, as one undo step.",
        details: "`settings` is merged into the current settings as `assets.settings_get` \
                  returns them: an object merges key by key, anything else replaces, and null \
                  puts a field back to its default. The result is checked by the same parser \
                  the cook uses before it is written. When a model's `import` section changes, \
                  the model is imported again with it, in the same undo step.",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "path",
                ParamType::Path,
                "The model or texture, under the asset root",
            ),
            Param::required(
                "settings",
                ParamType::Any,
                "The fields to change, shaped as `assets.settings_get` returns them",
            ),
        ],
        result: "the settings as written, whether the model was imported again, and the undo \
                 step's label.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "assets.report",
        title: "Import report",
        summary: "Reports on a model, a texture or a source file, with what it costs.",
        details: "For a model under the asset root, the report `ackee import --json` prints \
                  with the asset inspector's figures: its cooked size, its levels of detail \
                  and their triangles, and its texture memory on each tier. For a source file \
                  not yet imported, the report on what an import with `preset` and `settings` \
                  would bring in, without writing anything. For a texture, its size, format \
                  and block-compressed cost on each tier. Give `path` or `source`, not both.",
        permission: Permission::Read,
        params: &[
            Param::optional(
                "path",
                ParamType::Path,
                "A model or texture under the asset root",
            ),
            Param::optional(
                "source",
                ParamType::Text,
                "A source file: relative to the project, or absolute",
            ),
            Param::optional(
                "preset",
                ParamType::Text,
                "For a source, the import preset to read it with",
            ),
            Param::optional(
                "settings",
                ParamType::Object(SETTINGS),
                "For a source, import settings over the preset's or the defaults",
            ),
        ],
        result: "the import report (primitives, materials, morphs, animations, textures, \
                 licence and warnings) and the costs: cooked bytes, texture bytes on the Full \
                 and Downlevel tiers and each level of detail's triangles; for a texture its \
                 size, format and cost on each tier.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.texture_levels",
        title: "Texture levels",
        summary: "Cooks a texture as the cook would and lists its block format and mip levels.",
        details: "The texture viewer's figures (Phase 75f): the texture with its settings file \
                  applied and block-compressed as `ackee cook` stores it, what each mip level \
                  is and takes, and how close the top level comes to the uncompressed picture. \
                  A texture larger than `max_size` (1024 when not given) is cooked from the \
                  level that fits, so a 16K map answers in seconds.",
        permission: Permission::Read,
        params: &[
            Param::required("path", ParamType::Path, "The texture, under the asset root"),
            Param::optional(
                "max_size",
                ParamType::Int {
                    min: Some(4),
                    max: Some(16384),
                },
                "The largest side to cook from, 4 to 16384; 1024 by default",
            ),
        ],
        result: "the encoding, the texture's size, its total bytes, each level's size and \
                 bytes, and the top level's PSNR in dB against the uncompressed cook (`null` \
                 when they are the same).",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.presets",
        title: "Import presets",
        summary: "Lists the import presets: the engine's, one per tool, and the project's own.",
        details: "A project adds or replaces presets with `*.importpreset.ron` files in an \
                  `import_presets` folder beside `ackee.toml` or in the asset root.",
        permission: Permission::Read,
        params: &[Param::optional(
            "format",
            ParamType::Text,
            "Only presets meant for this kind of file, by extension (`fbx`, `obj`)",
        )],
        result: "each preset's key, name, description, formats, settings, normal-map \
                 convention and file, and the preset files that do not parse.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.library_search",
        title: "Search the asset libraries",
        summary: "Searches Poly Haven and ambientCG for CC0 models, texture sets and skies.",
        details: "Reaches the internet, so it needs `network` in `[mcp] allow`, which only the \
                  person running the server can give. Without words it lists the most \
                  popular. Everything both libraries publish is CC0-1.0.",
        permission: Permission::Network,
        params: &[
            Param::required(
                "kind",
                ParamType::Enum(LIBRARY_KINDS),
                "Models, texture sets or HDRI skies",
            ),
            Param::optional(
                "text",
                ParamType::Text,
                "Words to look for; the most popular when left out",
            ),
            Param::optional(
                "source",
                ParamType::Enum(LIBRARY_SOURCES),
                "One library; both when left out",
            ),
            Param::optional(
                "limit",
                ParamType::Int {
                    min: Some(1),
                    max: Some(100),
                },
                "Return at most this many from each library (20 when left out)",
            ),
        ],
        result: "each asset's source, id, name, kind, authors, page, thumbnail and the \
                 resolutions it comes in, which `assets.library_download` takes, and any \
                 library that could not be reached.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.library_download",
        title: "Download from an asset library",
        summary: "Downloads a library asset and imports it into the project, as one undo step.",
        details: "Needs `network` beside `edit`. The import is the editor Library tab's own. \
                  The files are cached per user, so a second download of the same asset reads \
                  the cache. A model is imported through the pipeline, a texture set becomes \
                  a material and a sky is copied as its `.hdr`, each named after the asset's \
                  id, with a `LICENSES.md` line giving the author, the library, the page and \
                  CC0-1.0. Downloading an asset again replaces what the last download wrote. \
                  `scene.undo` takes it all back, a placed model or a new sky included.",
        permission: Permission::Network,
        params: &[
            Param::required(
                "source",
                ParamType::Enum(LIBRARY_SOURCES),
                "The library the asset is in",
            ),
            Param::required(
                "kind",
                ParamType::Enum(LIBRARY_KINDS),
                "What the asset is, as it was searched for",
            ),
            Param::required(
                "id",
                ParamType::Text,
                "The asset's id, as `assets.library_search` gave it",
            ),
            Param::optional(
                "resolution",
                ParamType::Text,
                "One of the asset's resolutions (`1k`, `2K-JPG`); the smallest when left out",
            ),
            Param::optional(
                "into",
                ParamType::Path,
                "The folder under the asset root; `imported` when there is one, the asset \
                 root otherwise",
            ),
            Param::optional(
                "place_at",
                VEC3,
                "Place a model in the open scene here, as [x, y, z]",
            ),
            Param::optional(
                "set_sky",
                ParamType::Bool,
                "Make an HDRI the open scene's sky",
            ),
        ],
        result: "the asset and the resolution downloaded, and what the import did: the file \
                 a scene uses (the model, the material or the sky), every file written, the \
                 credit, the `LICENSES.md` written, any entity placed, whether the sky changed \
                 and the undo step's label.",
        read_only: false,
        long_running: true,
    },
];

/// `[x, y, z]`.
const VEC3: ParamType = ParamType::Array(&ParamType::Number);

const LIBRARY_SOURCES: &[&str] = &["polyhaven", "ambientcg"];
const LIBRARY_KINDS: &[&str] = &["model", "texture", "hdri"];

const LODS: &[Param] = &[
    Param::optional(
        "count",
        ParamType::Int {
            min: Some(0),
            max: Some(8),
        },
        "How many coarser levels to make; 0 makes none",
    ),
    Param::optional(
        "ratio",
        ParamType::Number,
        "The share of the triangles each level keeps, between 0 and 1",
    ),
];

/// The import settings a call can change, by the names `ImportSettings` gives them.
const SETTINGS: &[Param] = &[
    Param::optional(
        "scale",
        ParamType::Number,
        "A multiplier on the source's own units, which are converted to metres",
    ),
    Param::optional(
        "up_axis",
        ParamType::Enum(&["auto", "y", "z"]),
        "Which way is up in the source; `auto` trusts the file",
    ),
    Param::optional(
        "merge_meshes",
        ParamType::Bool,
        "Merge the static primitives that share a material",
    ),
    Param::optional(
        "tangents",
        ParamType::Enum(&["keep", "regenerate"]),
        "Keep the source's tangents where it has them, or always rebuild them",
    ),
    Param::optional(
        "collider",
        ParamType::Enum(&["none", "convention", "box", "convex", "mesh", "decompose"]),
        "What becomes the model's collider when it is placed",
    ),
    Param::optional(
        "lods",
        ParamType::Object(LODS),
        "Coarser levels of detail to generate with the simplifier",
    ),
];

const LICENCE: &[Param] = &[
    Param::optional("author", ParamType::Text, "Who made it"),
    Param::optional(
        "licence",
        ParamType::Text,
        "An SPDX licence identifier or expression, such as CC0-1.0 or CC-BY-4.0",
    ),
    Param::optional(
        "url",
        ParamType::Text,
        "Where it came from, when it came from the web",
    ),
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
        ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        match desc.name {
            "assets.list" => list(&self.session.borrow(), args),
            "assets.read" => read(&self.session.borrow(), args),
            "assets.write" => write(&self.session.borrow(), args),
            "assets.import" => importing::import(&mut self.session.borrow_mut(), args),
            "assets.reimport" => importing::reimport(&mut self.session.borrow_mut(), args),
            "assets.settings_get" => importing::settings_get(&self.session.borrow(), args),
            "assets.settings_set" => importing::settings_set(&mut self.session.borrow_mut(), args),
            "assets.report" => importing::report(&self.session.borrow(), args),
            "assets.presets" => importing::presets(&self.session.borrow(), args),
            "assets.texture_levels" => importing::texture_levels(&self.session.borrow(), args),
            "assets.library_search" => {
                importing::library_search(&mut self.session.borrow_mut(), args)
            }
            "assets.library_download" => {
                importing::library_download(&mut self.session.borrow_mut(), args, ctx)
            }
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
        AssetKind::Particles => ron::from_str::<ackee_engine::scene::format::ParticlesDesc>(text)
            .map(drop)
            .or_else(|e| refuse(format!("invalid particles: {e}"))),
        AssetKind::Effect => ackee_engine::fx::EffectDesc::parse(text)
            .map(drop)
            .or_else(|e| refuse(format!("invalid effect: {e}"))),
        AssetKind::Sequence => ron::from_str::<ackee_engine::scene::format::SequenceDesc>(text)
            .map(drop)
            .or_else(|e| refuse(format!("invalid sequence: {e}"))),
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
        AssetKind::Graph
        | AssetKind::AnimationGraph
        | AssetKind::SynthGraph
        | AssetKind::MaterialGraph => ackee_engine::graph::GraphAsset::parse(text, path)
            .map(drop)
            .or_else(|e| refuse(e.to_string())),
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
        | AssetKind::Groom => Err(ToolError::new(format!(
            "`{}` is a {} and is not written as text",
            path.display(),
            kind.label().to_lowercase()
        ))),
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
