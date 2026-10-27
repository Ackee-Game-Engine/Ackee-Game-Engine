//! `history.*` and `batch.*` (Phase 84a and 84c): a script's edits joined into one undo step,
//! and batch actions across many assets.
//!
//! A pipeline script makes many calls, and a person expects Ctrl+Z to take the whole script
//! back. `history.begin_group` marks where it started and `history.end_group` joins every undo
//! step since into one (the Python package's `with client.undo_group(...)` is these two).
//!
//! The batch actions are the editor core's (`ackee_editor_core::pipeline`): rename by rule,
//! resize textures and reimport models, across assets named by path or found by a search of
//! the asset registry, each one undo step, each able to say what it would do first.

use ackee_editor_core::pipeline::{
    BatchOutcome, Case, Numbering, RenameRule, ResizeRule, Selection,
};
use ackee_engine::assetdb::Query;
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::failed;
use crate::toolset::{ToolError, ToolOutput, ToolSet};

/// The parameters that pick a batch action's assets, the same words `assets.find` takes.
macro_rules! selection_params {
    ($($rest:expr),* $(,)?) => {
        &[
            Param::optional(
                "paths",
                ParamType::Array(&ParamType::Path),
                "Assets by path, under the asset root",
            ),
            Param::optional("text", ParamType::Text, "Or a search: words that must be in the path"),
            Param::optional("types", ParamType::Array(&ParamType::Text), "Asset types, any of them"),
            Param::optional("tags", ParamType::Array(&ParamType::Text), "Tags, all needed"),
            Param::optional("folder", ParamType::Path, "Only under this folder"),
            $($rest,)*
            Param::optional(
                "dry_run",
                ParamType::Bool,
                "Say what would change and change nothing",
            ),
        ]
    };
}

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "history.begin_group",
        title: "Begin an undo group",
        summary: "Starts joining edits into one undo step, until `history.end_group`.",
        details: "Every edit made after this, by any tool, goes into the group: scene, asset \
                  and batch edits alike. A script calls it first and `history.end_group` last, \
                  so a person takes the whole script back with one undo. The step before is \
                  sealed, so the script's first edit never merges into a person's. One group \
                  is open at a time.",
        permission: Permission::Edit,
        params: &[],
        result: "that a group is open.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "history.end_group",
        title: "End an undo group",
        summary: "Joins every undo step made since `history.begin_group` into one.",
        details: "Steps undone inside the group are not in it; one step is only renamed. \
                  Ending a group that was never begun is refused.",
        permission: Permission::Edit,
        params: &[Param::optional(
            "label",
            ParamType::Text,
            "The undo step's name (\"Script\" when left out)",
        )],
        result: "how many steps were joined and the undo step's label.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "batch.rename",
        title: "Rename by rule",
        summary: "Renames many assets by a rule, as one undo step, references and redirects included.",
        details: "Only the name changes: the folder stays, and so does everything from the first \
                  `.` on (`gold.material.ron` keeps `.material.ron`). The rule runs find and \
                  replace, then case, then prefix and suffix, then a number in path order. \
                  Each asset moves as `assets.move` moves it: every reference is rewritten and \
                  a redirect left. A rule that would give two assets one name, a name another \
                  file has, or a name with `/\\:*?\"<>|.` is refused before anything moves.",
        permission: Permission::Edit,
        params: selection_params![
            Param::optional("find", ParamType::Text, "Text to find in each name"),
            Param::optional(
                "replace",
                ParamType::Text,
                "What replaces it (nothing when left out)"
            ),
            Param::optional(
                "case",
                ParamType::Enum(&["lower", "upper", "snake"]),
                "Change the name's case",
            ),
            Param::optional("prefix", ParamType::Text, "Put before each name"),
            Param::optional("suffix", ParamType::Text, "Put after each name"),
            Param::optional(
                "number_from",
                ParamType::COUNT,
                "Number the assets in path order from this",
            ),
            Param::optional(
                "number_digits",
                ParamType::Int {
                    min: Some(1),
                    max: Some(9),
                },
                "Pad the number to this many digits (2 when left out)",
            ),
            Param::optional(
                "number_separator",
                ParamType::Text,
                "Between the name and its number (`_` when left out)",
            ),
        ],
        result: "changes: [{path, to}], failed: [{path, to: why}], skipped (names the rule \
                 leaves alone), and the undo step's label.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "batch.resize",
        title: "Resize textures",
        summary: "Sets the largest cooked size of many textures, as one undo step.",
        details: "Writes each texture's `max_size` in its `<texture>.texture.ron`; the source \
                  image is never changed, so taking the setting away gives the full size back. \
                  `scale` takes a fraction of each source's largest side, rounded down to a \
                  power of two. Assets that are not textures are skipped.",
        permission: Permission::Edit,
        params: selection_params![
            Param::optional(
                "max_size",
                ParamType::Int {
                    min: Some(1),
                    max: Some(16384),
                },
                "The largest side in pixels",
            ),
            Param::optional(
                "scale",
                ParamType::Number,
                "Or a fraction of the source's largest side (0 to 1)",
            ),
            Param::optional(
                "downlevel",
                ParamType::Int {
                    min: Some(1),
                    max: Some(16384),
                },
                "The largest side on Downlevel cards",
            ),
        ],
        result: "changes: [{path, to: the new size}], failed, skipped, and the undo step's \
                 label.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "batch.reimport",
        title: "Reimport models",
        summary: "Imports many models again from their recorded sources, as one undo step.",
        details: "Each model keeps its path, so every entity drawing it stays where it is. \
                  Assets that are not imported models are skipped; a model that fails is \
                  reported with why and the rest go on.",
        permission: Permission::Edit,
        params: selection_params![],
        result: "changes: [{path, to: its source}], failed, skipped, and the undo step's label.",
        read_only: false,
        long_running: false,
    },
];

fn strings(args: &Args, name: &str) -> Result<Vec<String>, ToolError> {
    Ok(args
        .opt_array(name)?
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect())
}

/// The assets a call names: its `paths`, and a search when any search word is given.
fn selection(session: &Session, args: &Args) -> Result<Selection, ToolError> {
    let mut paths = Vec::new();
    for path in strings(args, "paths")? {
        let full = session.asset_path(&path)?;
        paths.push(session.asset_name(&full));
    }
    let query = Query {
        text: args.opt_text("text")?.unwrap_or_default().to_owned(),
        kinds: strings(args, "types")?,
        tags: strings(args, "tags")?,
        licences: Vec::new(),
        folder: match args.opt_text("folder")? {
            Some(folder) => {
                let full = session.asset_path(folder)?;
                Some(session.asset_name(&full))
            }
            None => None,
        },
    };
    let searched = !query.text.is_empty()
        || !query.kinds.is_empty()
        || !query.tags.is_empty()
        || query.folder.is_some();
    if paths.is_empty() && !searched {
        return Err(ToolError::new(
            "name the assets: `paths`, or a search with `text`, `types`, `tags` or `folder`",
        ));
    }
    Ok(Selection {
        paths,
        query: searched.then_some(query),
    })
}

fn outcome_json(outcome: &BatchOutcome, dry_run: bool) -> Value {
    json!({
        "dryRun": dry_run,
        "changes": outcome.changes,
        "failed": outcome.failed,
        "skipped": outcome.skipped,
        "undo": outcome.undo,
    })
}

fn rename(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let selection = selection(session, args)?;
    let dry_run = args.bool("dry_run", false)?;
    let number = match args.opt_int("number_from")? {
        Some(start) => Some(Numbering {
            start: u32::try_from(start).map_err(|_| ToolError::new("`number_from` is too big"))?,
            digits: args.opt_int("number_digits")?.unwrap_or(2) as u32,
            separator: args.opt_text("number_separator")?.unwrap_or("_").to_owned(),
        }),
        None => {
            args.opt_int("number_digits")?;
            args.opt_text("number_separator")?;
            None
        }
    };
    let rule = RenameRule {
        find: args.opt_text("find")?.unwrap_or_default().to_owned(),
        replace: args.opt_text("replace")?.unwrap_or_default().to_owned(),
        case: args.opt_text("case")?.and_then(Case::parse),
        prefix: args.opt_text("prefix")?.unwrap_or_default().to_owned(),
        suffix: args.opt_text("suffix")?.unwrap_or_default().to_owned(),
        number,
    };
    let outcome = failed(
        session
            .editor_mut()
            .rename_by_rule(&selection, &rule, dry_run),
    )?;
    Ok(ToolOutput::json(outcome_json(&outcome, dry_run)))
}

fn resize(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let selection = selection(session, args)?;
    let dry_run = args.bool("dry_run", false)?;
    let size = |name: &str| -> Result<Option<u32>, ToolError> {
        Ok(args.opt_int(name)?.map(|value| value as u32))
    };
    let rule = ResizeRule {
        max_size: size("max_size")?,
        scale: args.opt_number("scale")?.map(|scale| scale as f32),
        downlevel: size("downlevel")?,
    };
    let outcome = failed(
        session
            .editor_mut()
            .resize_textures(&selection, &rule, dry_run),
    )?;
    Ok(ToolOutput::json(outcome_json(&outcome, dry_run)))
}

fn reimport(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let selection = selection(session, args)?;
    let dry_run = args.bool("dry_run", false)?;
    let outcome = failed(session.editor_mut().reimport_selection(&selection, dry_run))?;
    Ok(ToolOutput::json(outcome_json(&outcome, dry_run)))
}

/// `history.*` and `batch.*`.
#[derive(Debug)]
pub struct PipelineTools {
    session: Shared,
    /// Where the open undo group starts, from `Editor::begin_undo_group`.
    group: Option<u64>,
}

impl PipelineTools {
    pub fn new(session: Shared) -> Self {
        Self {
            session,
            group: None,
        }
    }
}

impl ToolSet for PipelineTools {
    fn area(&self) -> &'static str {
        "pipeline"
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
            "history.begin_group" => {
                if self.group.is_some() {
                    return Err(ToolError::new(
                        "an undo group is already open; `history.end_group` it first",
                    ));
                }
                self.group = Some(session.editor_mut().begin_undo_group());
                Ok(ToolOutput::json(json!({ "open": true })))
            }
            "history.end_group" => {
                let label = args.opt_text("label")?.unwrap_or("Script").trim();
                let label = if label.is_empty() { "Script" } else { label };
                let first = self.group.take().ok_or_else(|| {
                    ToolError::new("no undo group is open; `history.begin_group` starts one")
                })?;
                let steps = session.editor_mut().end_undo_group(first, label);
                Ok(ToolOutput::json(json!({
                    "steps": steps,
                    "undo": session.editor().history().undo_label(),
                })))
            }
            "batch.rename" => rename(session, args),
            "batch.resize" => resize(session, args),
            "batch.reimport" => reimport(session, args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}
