//! The Phase 73 half of `assets.*`: the asset database. Searching the registry, what an asset
//! uses and what uses it, the size map, unused assets, the validation rules, moving assets
//! with redirects, fixing redirects and editing many assets at once.
//!
//! Every change goes through the editor core -- the content browser's own functions -- so an
//! assistant's move or bulk edit is one step in the same history as a person's and
//! `scene.undo` takes it back.

use std::path::PathBuf;

use ackee_editor_core::asset_db::{BulkEdit, RefNode};
use ackee_engine::assetdb::{AssetRecord, Query, SizeNode};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, failed, page};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const PATH: Param = Param::required(
    "path",
    ParamType::Path,
    "The asset, under the asset root, as other assets write it",
);

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "assets.find",
        title: "Find assets",
        summary: "Searches the asset registry by words, type, tag, licence and folder.",
        details: "The registry indexes every file under the asset root: its id, type, tags, \
                  licence, size and what it refers to. Every word must be in the path; any of \
                  the types matches (`Texture`, `Material`, `Model`, `Scene`, ... as \
                  `assets.list` labels them); every tag must be present; any of the licences \
                  matches, and `none` matches an asset without one.",
        permission: Permission::Read,
        params: &[
            Param::optional("text", ParamType::Text, "Words that must be in the path"),
            Param::optional("types", ParamType::Array(&ParamType::Text), "Asset types"),
            Param::optional(
                "tags",
                ParamType::Array(&ParamType::Text),
                "Tags, all needed",
            ),
            Param::optional(
                "licences",
                ParamType::Array(&ParamType::Text),
                "SPDX licences, or `none`",
            ),
            Param::optional("folder", ParamType::Path, "Only under this folder"),
            Param::optional("offset", ParamType::COUNT, "Skip this many"),
            Param::optional("limit", ParamType::COUNT, "Return at most this many"),
        ],
        result: "each asset's path, id (and whether it is written down), type, tags, licence, \
                 bytes on disk and its references, with the total and the offset to go on \
                 from.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.references",
        title: "What an asset uses",
        summary: "Lists the assets an asset refers to: hard ones it loads with, soft ones it loads on demand.",
        details: "With `depth` above 1, what those refer to as well, as a tree; each asset \
                  appears once, where it is first met.",
        permission: Permission::Read,
        params: &[
            PATH,
            Param::optional(
                "depth",
                ParamType::Int {
                    min: Some(1),
                    max: Some(16),
                },
                "How many steps to follow (1 when left out)",
            ),
        ],
        result: "the asset and a tree of what it uses: each node's path, type, whether the \
                 reference is hard, and its own references down to the depth.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.dependents",
        title: "What uses an asset",
        summary: "Lists the assets that refer to an asset, so you can see what a change to it reaches.",
        details: "With `depth` above 1, what refers to those as well, up to the scenes. `all` \
                  gives the whole set at once, flat, instead of a tree.",
        permission: Permission::Read,
        params: &[
            PATH,
            Param::optional(
                "depth",
                ParamType::Int {
                    min: Some(1),
                    max: Some(16),
                },
                "How many steps to follow (1 when left out)",
            ),
            Param::optional("all", ParamType::Bool, "Everything that reaches it, flat"),
        ],
        result: "the asset and a tree (or with `all`, a list) of what refers to it, each with \
                 its type and whether the reference is hard.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.size",
        title: "Size map",
        summary: "What an asset or a level costs: cooked bytes and video memory, with everything it brings in.",
        details: "Measured by the last cook where there was one, estimated from the sources \
                  otherwise (`measured` says which). Each asset is counted once, under the \
                  first asset that needs it, and children come largest first.",
        permission: Permission::Read,
        params: &[
            PATH,
            Param::optional(
                "depth",
                ParamType::Int {
                    min: Some(1),
                    max: Some(16),
                },
                "How deep the tree goes (3 when left out); the totals always cover all of it",
            ),
        ],
        result: "a tree of nodes, each with its path, type, own and total cooked bytes and \
                 video memory, whether they were measured, and its children.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.unused",
        title: "Find unused assets",
        summary: "Lists the assets nothing reaches.",
        details: "Reached means from a scene, the project's [game] files, an input map or \
                  recording, a graph, a document, the project's strings and tags, a path the \
                  project's code names, or a redirect.",
        permission: Permission::Read,
        params: &[],
        result: "the unused assets' paths.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.validate",
        title: "Validate assets",
        summary: "Runs the reference checks and the project's [assets] rules.",
        details: "References that cannot be followed (a missing id, a moved asset, a redirected \
                  path) are errors that fail the cook; texture sizes, levels of detail, \
                  licences and naming are warnings unless `[assets] validation_errors` is set. \
                  Every finding names the asset, the line where it has one, and the fix.",
        permission: Permission::Read,
        params: &[Param::optional(
            "path",
            ParamType::Path,
            "Only this asset; every asset when left out",
        )],
        result: "each finding's asset, line, rule, message, fix and whether it is an error.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "assets.move",
        title: "Move or rename an asset",
        summary: "Moves or renames an asset or a folder as one undo step, rewriting every reference and leaving a redirect.",
        details: "Side-cars (`.meta.ron`, `.texture.ron`, `.model.ron`) go with the asset; every \
                  file that refers to it is rewritten, a glTF's relative paths and the open \
                  scene in memory included; the asset's id is written down where it was only \
                  derived; and `<old>.redirect.ron` is left at the old path for references the \
                  rename could not reach, until `assets.fix_redirects`. The open scene itself \
                  cannot be moved.",
        permission: Permission::Edit,
        params: &[
            PATH,
            Param::required("to", ParamType::Path, "The new path under the asset root"),
        ],
        result: "where it went, the files rewritten, the redirects left and the open scene's \
                 entities changed.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "assets.fix_redirects",
        title: "Fix redirects",
        summary: "Rewrites every reference to a redirected path and removes the redirects, as one undo step.",
        details: "Covers the asset directory; `ackee assets fix-redirects` covers the project's \
                  code too.",
        permission: Permission::Edit,
        params: &[],
        result: "how many redirects were removed.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "assets.edit_many",
        title: "Edit many assets",
        summary: "Sets one property on many assets as one undo step: a tag, a licence, or a texture or model setting.",
        details: "`add_tag` and `remove_tag` and `licence` work on any asset (written into its \
                  header or `.meta.ron`); `texture_setting` sets a field of each texture's \
                  `.texture.ron` (`max_size` = {\"full\": 2048}, `compression` = \"Bc7\"); \
                  `model_setting` a field of each model's `.model.ron` (`virtual` = true). \
                  Give exactly one.",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "paths",
                ParamType::Array(&ParamType::Text),
                "The assets, under the asset root",
            ),
            Param::optional("add_tag", ParamType::Text, "A tag to add"),
            Param::optional("remove_tag", ParamType::Text, "A tag to remove"),
            Param::optional(
                "licence",
                ParamType::Text,
                "An SPDX licence; an empty string removes it",
            ),
            Param::optional(
                "texture_setting",
                ParamType::Text,
                "A texture settings field",
            ),
            Param::optional("model_setting", ParamType::Text, "A model settings field"),
            Param::optional("value", ParamType::Any, "The setting's value, as JSON"),
        ],
        result: "how many files changed and the undo step's label.",
        read_only: false,
        long_running: false,
    },
];

fn node_json(node: &RefNode) -> Value {
    json!({
        "path": node.path,
        "kind": node.kind,
        "hard": node.hard,
        "children": node.children.iter().map(node_json).collect::<Vec<_>>(),
    })
}

fn record_json(record: &AssetRecord) -> Value {
    json!({
        "path": record.path,
        "id": record.id.to_hex(),
        "idStored": record.id_stored,
        "kind": record.kind,
        "tags": record.tags,
        "licence": record.licence,
        "bytes": record.disk_size,
        "hard": record.hard,
        "soft": record.soft,
    })
}

fn size_json(node: &SizeNode, depth: usize) -> Value {
    let children: Vec<Value> = match depth > 1 {
        true => node
            .children
            .iter()
            .map(|c| size_json(c, depth - 1))
            .collect(),
        false => Vec::new(),
    };
    compact([
        ("path", json!(node.path)),
        ("kind", json!(node.kind)),
        ("cookedBytes", json!(node.cooked_bytes)),
        ("videoMemory", json!(node.video_memory)),
        ("totalCookedBytes", json!(node.total_cooked_bytes)),
        ("totalVideoMemory", json!(node.total_video_memory)),
        ("measured", json!(node.measured)),
        ("children", json!(children)),
        (
            "more",
            match depth > 1 || node.children.is_empty() {
                true => Value::Null,
                false => json!(node.children.len()),
            },
        ),
    ])
}

fn strings(args: &Args, name: &str) -> Result<Vec<String>, ToolError> {
    Ok(args
        .opt_array(name)?
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect())
}

fn find(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let query = Query {
        text: args.opt_text("text")?.unwrap_or_default().to_owned(),
        kinds: strings(args, "types")?,
        tags: strings(args, "tags")?,
        licences: strings(args, "licences")?,
        folder: args.opt_text("folder")?.map(str::to_owned),
    };
    let found = failed(session.editor_mut().find_assets(&query))?;
    let rows: Vec<Value> = found.iter().map(record_json).collect();
    let (shown, next) = page(
        &rows,
        args.opt_int("offset")?.unwrap_or(0),
        args.opt_int("limit")?,
    );
    Ok(ToolOutput::json(compact([
        ("assets", json!(shown)),
        ("total", json!(rows.len())),
        ("nextOffset", next),
    ])))
}

fn depth(args: &Args) -> Result<usize, ToolError> {
    Ok(args.opt_int("depth")?.unwrap_or(1).max(1) as usize)
}

fn references(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = session.asset_path(args.text("path")?)?;
    let graph = failed(session.editor_mut().reference_graph(&path, depth(args)?))?;
    Ok(ToolOutput::json(json!({
        "asset": graph.asset,
        "references": graph.dependencies.iter().map(node_json).collect::<Vec<_>>(),
    })))
}

fn dependents(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = session.asset_path(args.text("path")?)?;
    if args.bool("all", false)? {
        let name = session.asset_name(&path);
        let registry = failed(session.editor_mut().asset_registry())?;
        if registry.get(&name).is_none() {
            return Err(ToolError::new(format!("`{name}` is not an asset")));
        }
        let all: Vec<Value> = registry
            .dependents_closure(&name)
            .iter()
            .map(|p| {
                json!({
                    "path": p,
                    "kind": registry.get(p).map(|r| r.kind.clone()),
                })
            })
            .collect();
        return Ok(ToolOutput::json(json!({ "asset": name, "all": all })));
    }
    let graph = failed(session.editor_mut().reference_graph(&path, depth(args)?))?;
    Ok(ToolOutput::json(json!({
        "asset": graph.asset,
        "dependents": graph.referencers.iter().map(node_json).collect::<Vec<_>>(),
    })))
}

fn size(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = session.asset_path(args.text("path")?)?;
    let map = failed(session.editor_mut().asset_size_map(&path))?;
    let depth = args.opt_int("depth")?.unwrap_or(3).max(1) as usize;
    Ok(ToolOutput::json(size_json(&map, depth)))
}

fn unused(session: &mut Session, _args: &Args) -> Result<ToolOutput, ToolError> {
    let unused = failed(session.editor_mut().unused_assets())?;
    Ok(ToolOutput::json(json!({ "unused": unused })))
}

fn validate(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let problems = match args.opt_text("path")? {
        Some(path) => {
            let path = session.asset_path(path)?;
            failed(session.editor_mut().validate_asset(&path))?
        }
        None => {
            failed(session.editor_mut().refresh_asset_db())?;
            session.editor_mut().asset_problems()
        }
    };
    let errors = problems.iter().filter(|p| p.error).count();
    Ok(ToolOutput::json(json!({
        "problems": problems,
        "errors": errors,
    })))
}

fn move_asset(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let from = session.asset_path(args.text("path")?)?;
    let to = session.asset_path(args.text("to")?)?;
    let moved = failed(session.editor_mut().move_asset(&from, &to))?;
    let updated: Vec<String> = moved
        .updated
        .iter()
        .map(|p| session.asset_name(p))
        .collect();
    Ok(ToolOutput::json(json!({
        "path": session.asset_name(&moved.path),
        "updated": updated,
        "redirects": moved.redirects,
        "entities": moved.entities,
        "undo": session.editor().history().undo_label(),
    })))
}

fn fix_redirects(session: &mut Session, _args: &Args) -> Result<ToolOutput, ToolError> {
    let removed = failed(session.editor_mut().fix_redirects())?;
    Ok(ToolOutput::json(json!({ "removed": removed })))
}

fn edit_many(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let paths: Vec<PathBuf> = strings(args, "paths")?
        .iter()
        .map(|p| session.asset_path(p))
        .collect::<Result<_, _>>()?;
    if paths.is_empty() {
        return Err(ToolError::new("`paths` names no assets"));
    }
    let value = || -> Result<Value, ToolError> {
        args.value("value")?
            .cloned()
            .ok_or_else(|| ToolError::new("a setting needs `value`"))
    };
    let mut edits = Vec::new();
    if let Some(tag) = args.opt_text("add_tag")? {
        edits.push(BulkEdit::AddTag(tag.to_owned()));
    }
    if let Some(tag) = args.opt_text("remove_tag")? {
        edits.push(BulkEdit::RemoveTag(tag.to_owned()));
    }
    if let Some(licence) = args.opt_text("licence")? {
        edits.push(BulkEdit::SetLicence(
            Some(licence.trim().to_owned()).filter(|l| !l.is_empty()),
        ));
    }
    if let Some(field) = args.opt_text("texture_setting")? {
        edits.push(BulkEdit::TextureSetting {
            field: field.to_owned(),
            value: value()?,
        });
    }
    if let Some(field) = args.opt_text("model_setting")? {
        edits.push(BulkEdit::ModelSetting {
            field: field.to_owned(),
            value: value()?,
        });
    }
    let [edit] = edits.as_slice() else {
        return Err(ToolError::new(
            "give exactly one of `add_tag`, `remove_tag`, `licence`, `texture_setting` and \
             `model_setting`",
        ));
    };
    let changed = failed(session.editor_mut().edit_assets(&paths, edit))?;
    Ok(ToolOutput::json(json!({
        "changed": changed,
        "undo": session.editor().history().undo_label(),
    })))
}

/// The asset database's `assets.*` tools (Phase 73), beside the Phase 14 and 24 ones.
#[derive(Debug)]
pub struct AssetDbTools {
    session: Shared,
}

impl AssetDbTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for AssetDbTools {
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
        let session = &mut self.session.borrow_mut();
        match desc.name {
            "assets.find" => find(session, args),
            "assets.references" => references(session, args),
            "assets.dependents" => dependents(session, args),
            "assets.size" => size(session, args),
            "assets.unused" => unused(session, args),
            "assets.validate" => validate(session, args),
            "assets.move" => move_asset(session, args),
            "assets.fix_redirects" => fix_redirects(session, args),
            "assets.edit_many" => edit_many(session, args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}
