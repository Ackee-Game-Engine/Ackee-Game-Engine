//! `vcs.*` (Phase 84b): the project's source control, Git with LFS or Perforce, through the
//! editor core's providers (`ackee_editor_core::source_control`).
//!
//! The provider is the one the editor uses, from `ackee.toml`'s `[source_control]`, so an
//! assistant sees the status the content browser shows and its locks are the person's.
//! Status and `vcs.locks` only read; locking, unlocking and checking out change what the
//! team's server records, and need `edit`.

use std::path::PathBuf;

use ackee_editor_core::source_control::{FileStatus, Lock, SourceControl};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, page};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const PATHS: Param = Param::optional(
    "paths",
    ParamType::Array(&ParamType::Path),
    "Files or folders under the asset root (the whole asset root when left out)",
);

const FILES: Param = Param::required(
    "paths",
    ParamType::Array(&ParamType::Path),
    "Files under the asset root",
);

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "vcs.status",
        title: "Source control status",
        summary: "What Git or Perforce says about the project's files: changed, new, locked.",
        details: "Lists every file under the paths that is not unchanged (modified, added, \
                  deleted, renamed, untracked, conflicted, opened for edit, out of date), \
                  every one that takes a lock (Git LFS `lockable`, Perforce `+l`) and every \
                  file named directly. Locks are the ones the workspace knows of without the \
                  server: Git LFS's cache of this workspace's own, Perforce's fstat. The \
                  provider is `[source_control]` in ackee.toml (`auto` finds `.git` or a \
                  P4CONFIG file).",
        permission: Permission::Read,
        params: &[
            PATHS,
            Param::optional("offset", ParamType::COUNT, "Skip this many"),
            Param::optional("limit", ParamType::COUNT, "Return at most this many"),
        ],
        result: "the provider (`git` or `perforce`), the workspace root, whether files are \
                 checked out on edit, and files: [{path, state, lockable, lock: {owner, \
                 mine}}] with paths relative to the asset root.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "vcs.locks",
        title: "Locks",
        summary: "Every lock the server holds under the paths, and whose it is.",
        details: "Git LFS asks its server (`git lfs locks --verify`); Perforce reads fstat's \
                  `ourLock` and `otherLock`.",
        permission: Permission::Read,
        params: &[PATHS],
        result: "locks: [{path, owner, mine, id}].",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "vcs.lock",
        title: "Lock files",
        summary: "Locks files so no one else on the team changes them.",
        details: "Git LFS: `git lfs lock`. Perforce: the file is opened for edit if it is not \
                  yet, then `p4 lock`. A file someone else holds is refused, naming them.",
        permission: Permission::Edit,
        params: &[FILES],
        result: "the locks taken: [{path, owner, mine, id}].",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "vcs.unlock",
        title: "Unlock files",
        summary: "Gives locks back, so others on the team can change the files.",
        details: "`force` takes someone else's lock away (Git LFS `--force`, Perforce \
                  `unlock -f`, which needs an admin).",
        permission: Permission::Edit,
        params: &[
            FILES,
            Param::optional("force", ParamType::Bool, "Break someone else's lock"),
        ],
        result: "the files unlocked.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "vcs.checkout",
        title: "Check out files",
        summary: "Readies files for a change: locks a lockable Git LFS file, opens a Perforce file for edit.",
        details: "What the editor does before it writes a file when `[source_control] \
                  checkout_on_edit` is on. A Git file that takes no lock needs nothing; a \
                  new Perforce file is marked for add. A file someone else holds is refused, \
                  naming them.",
        permission: Permission::Edit,
        params: &[FILES],
        result: "what was done, one line a file that needed something.",
        read_only: false,
        long_running: false,
    },
];

fn paths(session: &Session, args: &Args) -> Result<Vec<PathBuf>, ToolError> {
    args.opt_array("paths")?
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .map(|path| session.asset_path(path))
        .collect()
}

fn provider(session: &mut Session) -> Result<SourceControl, ToolError> {
    let editor = session.editor_mut();
    if let Some(provider) = editor.source_control() {
        return Ok(provider.clone());
    }
    Err(ToolError::new(match editor.source_control_error() {
        Some(error) => format!("source control is off: {error}"),
        None => "the project is under neither Git nor Perforce (or `[source_control] provider \
                 = \"none\"` in ackee.toml)"
            .to_owned(),
    }))
}

/// A workspace path as the client names files: relative to the asset root when inside it.
fn client_path(session: &Session, provider: &SourceControl, path: &str) -> String {
    let full = provider.root().join(path);
    match ackee_editor_core::source_control::relative(session.asset_root(), &full) {
        Some(relative) => relative,
        None => path.to_owned(),
    }
}

fn lock_json(session: &Session, provider: &SourceControl, lock: &Lock) -> Value {
    json!({
        "path": client_path(session, provider, &lock.path),
        "owner": lock.owner,
        "mine": lock.mine,
        "id": lock.id,
    })
}

fn status_json(session: &Session, provider: &SourceControl, status: &FileStatus) -> Value {
    compact([
        ("path", json!(client_path(session, provider, &status.path))),
        ("state", json!(status.state.name())),
        ("lockable", json!(status.lockable)),
        (
            "lock",
            status.lock.as_ref().map_or(
                Value::Null,
                |lock| json!({ "owner": lock.owner, "mine": lock.mine }),
            ),
        ),
    ])
}

fn failed<T>(result: Result<T, String>) -> Result<T, ToolError> {
    result.map_err(ToolError::new)
}

/// `vcs.*`.
#[derive(Debug)]
pub struct VcsTools {
    session: Shared,
}

impl VcsTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for VcsTools {
    fn area(&self) -> &'static str {
        "vcs"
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
        let mut paths = paths(session, args)?;
        let provider = provider(session)?;
        match desc.name {
            "vcs.status" => {
                if paths.is_empty() {
                    paths.push(session.asset_root().to_path_buf());
                }
                let files = failed(provider.status(&paths))?;
                let rows: Vec<Value> = files
                    .iter()
                    .map(|status| status_json(session, &provider, status))
                    .collect();
                let (shown, next) = page(
                    &rows,
                    args.opt_int("offset")?.unwrap_or(0),
                    args.opt_int("limit")?,
                );
                Ok(ToolOutput::json(compact([
                    ("provider", json!(provider.kind().name())),
                    ("root", json!(provider.root().display().to_string())),
                    ("checkoutOnEdit", json!(session.editor().checkout_on_edit())),
                    ("files", json!(shown)),
                    ("total", json!(rows.len())),
                    ("nextOffset", next),
                ])))
            }
            "vcs.locks" => {
                if paths.is_empty() {
                    paths.push(session.asset_root().to_path_buf());
                }
                let locks = failed(provider.locks(&paths))?;
                let locks: Vec<Value> = locks
                    .iter()
                    .map(|lock| lock_json(session, &provider, lock))
                    .collect();
                Ok(ToolOutput::json(json!({ "locks": locks })))
            }
            "vcs.lock" => {
                let locks = failed(provider.lock(&paths))?;
                let locks: Vec<Value> = locks
                    .iter()
                    .map(|lock| lock_json(session, &provider, lock))
                    .collect();
                Ok(ToolOutput::json(json!({ "locks": locks })))
            }
            "vcs.unlock" => {
                failed(provider.unlock(&paths, args.bool("force", false)?))?;
                let names: Vec<String> = paths.iter().map(|p| session.asset_name(p)).collect();
                Ok(ToolOutput::json(json!({ "unlocked": names })))
            }
            "vcs.checkout" => {
                let done = failed(provider.check_out(&paths))?;
                Ok(ToolOutput::json(json!({ "done": done })))
            }
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}
