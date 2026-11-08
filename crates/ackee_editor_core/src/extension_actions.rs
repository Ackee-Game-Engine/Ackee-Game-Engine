//! The actions an editor extension runs through the table's `run_action` (Phase 84c, ADR
//! 0085): the pipeline's batch actions, source control's status and checkout, and undo
//! groups, with the arguments the MCP tools of the same names take and their results, as JSON.
//!
//! - `batch.rename`, `batch.resize`, `batch.reimport` ([`crate::pipeline`]): the assets by
//!   `paths` or a search (`text`, `types`, `tags`, `folder`), `dry_run`, and each action's rule
//!   (`find`, `replace`, `case`, `prefix`, `suffix`, `number_from`, `number_digits`,
//!   `number_separator`; `max_size`, `scale`, `downlevel`). The result is `{dryRun, changes,
//!   failed, skipped, undo}`.
//! - `vcs.status` (`paths`, the asset root when left out; `offset` and `limit`, 200 a page
//!   when left out and at most 2000) gives `{provider, root, checkoutOnEdit, files: [{path,
//!   state, lockable, lock}], total, nextOffset}`, `nextOffset` only when more files follow;
//!   `vcs.locks` (`paths`, the asset root when left out) asks the server and gives `{locks:
//!   [{path, owner, mine, id}]}`; `vcs.lock` (`paths`) gives the locks taken as `{locks}`;
//!   `vcs.unlock` (`paths`, `force` to break someone else's) gives `{unlocked}`;
//!   `vcs.checkout` (`paths`) gives `{done}` ([`crate::source_control`]).
//! - `history.begin_group` gives `{open: true}`; `history.end_group` (`label`) gives `{steps,
//!   undo}`. One group is open at a time, for every extension in the editor.
//!
//! Paths are relative to the asset root, with forward slashes, and stay inside it. A refusal
//! is `{"error": why}`.

use std::path::{Component, Path, PathBuf};

use ackee_engine::assetdb::Query;
use serde_json::{Value, json};

use crate::editor::Editor;
use crate::pipeline::{BatchOutcome, Case, Numbering, RenameRule, ResizeRule, Selection};
use crate::source_control::{Lock, SourceControl};

/// The actions [`run_action`] knows, in the order the table's documentation lists them.
pub const ACTIONS: &[&str] = &[
    "batch.rename",
    "batch.resize",
    "batch.reimport",
    "vcs.status",
    "vcs.locks",
    "vcs.lock",
    "vcs.unlock",
    "vcs.checkout",
    "history.begin_group",
    "history.end_group",
];

/// Runs `action` with `args` (a JSON object, or null for none) on `editor`; `group` is where
/// the open undo group starts. The result, or `{"error": why}`.
pub fn run_action(
    editor: &mut Editor,
    group: &mut Option<u64>,
    action: &str,
    args: &Value,
) -> Value {
    let args = match args {
        Value::Null => &Value::Object(Default::default()),
        Value::Object(_) => args,
        _ => return error("the arguments are not a JSON object"),
    };
    let result = match action {
        "batch.rename" => rename(editor, args),
        "batch.resize" => resize(editor, args),
        "batch.reimport" => reimport(editor, args),
        "vcs.status" => vcs_status(editor, args),
        "vcs.locks" => vcs_locks(editor, args),
        "vcs.lock" => vcs_lock(editor, args),
        "vcs.unlock" => vcs_unlock(editor, args),
        "vcs.checkout" => vcs_checkout(editor, args),
        "history.begin_group" => match group {
            Some(_) => Err("an undo group is already open; `history.end_group` it first".into()),
            None => {
                *group = Some(editor.begin_undo_group());
                Ok(json!({ "open": true }))
            }
        },
        "history.end_group" => end_group(editor, group, args),
        other => Err(format!(
            "`{other}` is not an action; the actions are {}",
            ACTIONS.join(", ")
        )),
    };
    result.unwrap_or_else(|why| error(&why))
}

fn error(why: &str) -> Value {
    json!({ "error": why })
}

fn text<'a>(args: &'a Value, name: &str) -> Result<Option<&'a str>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("`{name}` is not text")),
    }
}

fn integer(args: &Value, name: &str, min: i64, max: i64) -> Result<Option<i64>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_i64() {
            Some(n) if (min..=max).contains(&n) => Ok(Some(n)),
            _ => Err(format!(
                "`{name}` is not a whole number from {min} to {max}"
            )),
        },
    }
}

fn number(args: &Value, name: &str) -> Result<Option<f64>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .map(Some)
            .ok_or_else(|| format!("`{name}` is not a number")),
    }
}

fn flag(args: &Value, name: &str) -> Result<bool, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(on)) => Ok(*on),
        Some(_) => Err(format!("`{name}` is not true or false")),
    }
}

fn strings(args: &Value, name: &str) -> Result<Vec<String>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("`{name}` holds something that is not text"))
            })
            .collect(),
        Some(_) => Err(format!("`{name}` is not a list")),
    }
}

/// A path under the asset root: relative, and never above it.
fn resolve(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let relative = relative.trim();
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir => return Err(format!("`{relative}` goes up a directory")),
            Component::Prefix(_) | Component::RootDir => {
                return Err(format!("`{relative}` is absolute"));
            }
        }
    }
    Ok(root.join(relative))
}

/// A path as the asset registry names it: relative to the root, forward slashes.
fn asset_name(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// The assets a call names: its `paths`, and a search when any search word is given.
fn selection(editor: &Editor, args: &Value) -> Result<Selection, String> {
    let root = editor.asset_root().to_path_buf();
    let mut paths = Vec::new();
    for path in strings(args, "paths")? {
        paths.push(asset_name(&root, &resolve(&root, &path)?));
    }
    let query = Query {
        text: text(args, "text")?.unwrap_or_default().to_owned(),
        kinds: strings(args, "types")?,
        tags: strings(args, "tags")?,
        licences: Vec::new(),
        folder: match text(args, "folder")? {
            Some(folder) => Some(asset_name(&root, &resolve(&root, folder)?)),
            None => None,
        },
    };
    let searched = !query.text.is_empty()
        || !query.kinds.is_empty()
        || !query.tags.is_empty()
        || query.folder.is_some();
    if paths.is_empty() && !searched {
        return Err(
            "name the assets: `paths`, or a search with `text`, `types`, `tags` or `folder`".into(),
        );
    }
    Ok(Selection {
        paths,
        query: searched.then_some(query),
    })
}

fn outcome(outcome: &BatchOutcome, dry_run: bool) -> Value {
    json!({
        "dryRun": dry_run,
        "changes": outcome.changes,
        "failed": outcome.failed,
        "skipped": outcome.skipped,
        "undo": outcome.undo,
    })
}

fn rename(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let selection = selection(editor, args)?;
    let dry_run = flag(args, "dry_run")?;
    let digits = integer(args, "number_digits", 1, 9)?;
    let separator = text(args, "number_separator")?;
    let number = integer(args, "number_from", 0, i64::from(u32::MAX))?.map(|start| Numbering {
        start: start as u32,
        digits: digits.unwrap_or(2) as u32,
        separator: separator.unwrap_or("_").to_owned(),
    });
    let case = match text(args, "case")? {
        Some(case) => Some(
            Case::parse(case)
                .ok_or_else(|| format!("`case` is `lower`, `upper` or `snake`, not `{case}`"))?,
        ),
        None => None,
    };
    let rule = RenameRule {
        find: text(args, "find")?.unwrap_or_default().to_owned(),
        replace: text(args, "replace")?.unwrap_or_default().to_owned(),
        case,
        prefix: text(args, "prefix")?.unwrap_or_default().to_owned(),
        suffix: text(args, "suffix")?.unwrap_or_default().to_owned(),
        number,
    };
    let done = editor.rename_by_rule(&selection, &rule, dry_run)?;
    Ok(outcome(&done, dry_run))
}

fn resize(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let selection = selection(editor, args)?;
    let dry_run = flag(args, "dry_run")?;
    let size = |name: &str| Ok::<_, String>(integer(args, name, 1, 16384)?.map(|n| n as u32));
    let rule = ResizeRule {
        max_size: size("max_size")?,
        scale: number(args, "scale")?.map(|scale| scale as f32),
        downlevel: size("downlevel")?,
    };
    let done = editor.resize_textures(&selection, &rule, dry_run)?;
    Ok(outcome(&done, dry_run))
}

fn reimport(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let selection = selection(editor, args)?;
    let dry_run = flag(args, "dry_run")?;
    let done = editor.reimport_selection(&selection, dry_run)?;
    Ok(outcome(&done, dry_run))
}

/// The project's source control, or why there is none.
fn provider(editor: &mut Editor) -> Result<SourceControl, String> {
    if let Some(provider) = editor.source_control() {
        return Ok(provider.clone());
    }
    Err(match editor.source_control_error() {
        Some(error) => format!("source control is off: {error}"),
        None => "the project is under neither Git nor Perforce (or `[source_control] provider \
                 = \"none\"` in ackee.toml)"
            .to_owned(),
    })
}

fn vcs_paths(editor: &Editor, args: &Value) -> Result<Vec<PathBuf>, String> {
    let root = editor.asset_root();
    strings(args, "paths")?
        .iter()
        .map(|path| resolve(root, path))
        .collect()
}

/// How many files a `vcs.status` page holds when the call does not say, and the most it can
/// ask for: the MCP tool's numbers.
pub const STATUS_PAGE: usize = 200;
pub const STATUS_PAGE_MAX: usize = 2000;

/// A workspace path as the extension names files: relative to the asset root when inside it.
fn client_path(root: &Path, provider: &SourceControl, path: &str) -> String {
    let full = provider.root().join(path);
    crate::source_control::relative(root, &full).unwrap_or_else(|| path.to_owned())
}

fn lock_json(root: &Path, provider: &SourceControl, lock: &Lock) -> Value {
    json!({
        "path": client_path(root, provider, &lock.path),
        "owner": lock.owner,
        "mine": lock.mine,
        "id": lock.id,
    })
}

fn vcs_status(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let mut paths = vcs_paths(editor, args)?;
    let offset = integer(args, "offset", 0, i64::MAX)?.unwrap_or(0) as usize;
    let limit =
        integer(args, "limit", 1, STATUS_PAGE_MAX as i64)?.map_or(STATUS_PAGE, |n| n as usize);
    let provider = provider(editor)?;
    let root = editor.asset_root().to_path_buf();
    if paths.is_empty() {
        paths.push(root.clone());
    }
    let all = provider.status(&paths)?;
    let start = offset.min(all.len());
    let end = (start + limit).min(all.len());
    let files: Vec<Value> = all[start..end]
        .iter()
        .map(|status| {
            json!({
                "path": client_path(&root, &provider, &status.path),
                "state": status.state.name(),
                "lockable": status.lockable,
                "lock": status.lock.as_ref().map(|lock| json!({
                    "owner": lock.owner,
                    "mine": lock.mine,
                })),
            })
        })
        .collect();
    let mut answer = json!({
        "provider": provider.kind().name(),
        "root": provider.root().display().to_string(),
        "checkoutOnEdit": editor.checkout_on_edit(),
        "files": files,
        "total": all.len(),
    });
    if end < all.len() {
        answer["nextOffset"] = json!(end);
    }
    Ok(answer)
}

fn vcs_locks(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let mut paths = vcs_paths(editor, args)?;
    let provider = provider(editor)?;
    let root = editor.asset_root().to_path_buf();
    if paths.is_empty() {
        paths.push(root.clone());
    }
    let locks: Vec<Value> = provider
        .locks(&paths)?
        .iter()
        .map(|lock| lock_json(&root, &provider, lock))
        .collect();
    Ok(json!({ "locks": locks }))
}

/// The files a call that changes the server must name.
fn named_files(editor: &Editor, args: &Value) -> Result<Vec<PathBuf>, String> {
    let paths = vcs_paths(editor, args)?;
    if paths.is_empty() {
        return Err("name the files: `paths`".into());
    }
    Ok(paths)
}

fn vcs_lock(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let paths = named_files(editor, args)?;
    let provider = provider(editor)?;
    let root = editor.asset_root().to_path_buf();
    let locks: Vec<Value> = provider
        .lock(&paths)?
        .iter()
        .map(|lock| lock_json(&root, &provider, lock))
        .collect();
    editor.refresh_source_status();
    Ok(json!({ "locks": locks }))
}

fn vcs_unlock(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let paths = named_files(editor, args)?;
    let force = flag(args, "force")?;
    let provider = provider(editor)?;
    provider.unlock(&paths, force)?;
    let root = editor.asset_root().to_path_buf();
    let names: Vec<String> = paths.iter().map(|path| asset_name(&root, path)).collect();
    editor.refresh_source_status();
    Ok(json!({ "unlocked": names }))
}

fn vcs_checkout(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let paths = named_files(editor, args)?;
    let provider = provider(editor)?;
    let done = provider.check_out(&paths)?;
    editor.refresh_source_status();
    Ok(json!({ "done": done }))
}

fn end_group(editor: &mut Editor, group: &mut Option<u64>, args: &Value) -> Result<Value, String> {
    let label = text(args, "label")?.unwrap_or("Script").trim();
    let label = if label.is_empty() { "Script" } else { label };
    let first = group
        .take()
        .ok_or("no undo group is open; `history.begin_group` starts one")?;
    let steps = editor.end_undo_group(first, label);
    Ok(json!({
        "steps": steps,
        "undo": editor.history().undo_label(),
    }))
}
