//! `launcher.*`: the Ackee Launcher's lists of projects and engines (Phase 93a).
//!
//! Both tools only read. The lists are the developer's own, kept in the per-user settings
//! folder and written by the launcher, `ackee new`, `ackee edit` and the editor; an assistant
//! that should change them asks the developer to run `ackee projects` or `ackee engines`.
//! `ackee projects list --json` and `ackee engines list --json` print what these return.

use std::path::Path;

use ackee_launcher_core::{EngineList, ProjectEntry, ProjectState, Registry, inspect, stored_path};
use serde_json::{Value, json};

use crate::desc::{Args, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::tools::failed;
use crate::toolset::{ToolError, ToolOutput, ToolSet};

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "launcher.projects",
        title: "Projects on this machine",
        summary: "Lists the projects the Ackee Launcher knows, the most recently opened first.",
        details: "The list is the developer's, not this project's: `ackee new` and `ackee edit` \
                  add to it, and it lives in the per-user settings folder. Each project is read \
                  from its own `ackee.toml` as it is now, so one whose folder has gone is \
                  reported as `missing` and is still listed. Nothing is changed.",
        permission: Permission::Read,
        params: &[],
        result: "`projects`: for each, its `path`, `state` (`ok`, `missing` or `unreadable`, \
                 with `error` saying why), `name`, `title`, `description`, `language`, \
                 `engine_version` (the engine that last saved it), `engine_root` (the checkout \
                 it builds against) and `engine` (that checkout's id on the engines list, or \
                 null), `thumbnail`, `space` (`2d`, `3d` or null), `last_opened` (seconds since 1970) and \
                 `pinned`.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "launcher.engines",
        title: "Engines on this machine",
        summary: "Lists the engines the Ackee Launcher knows, and which one new projects use.",
        details: "An engine is a source checkout and the folder its programs were built in. \
                  Its `state` is read from those folders without running anything: `ready`, \
                  `not_built` when `ackee` is not in the program folder, or `missing` when \
                  the checkout has gone. Nothing is changed.",
        permission: Permission::Read,
        params: &[],
        result: "`default` (an engine's id, or null) and `engines`: for each, its `id`, \
                 `label`, `root` (the checkout), `bin` (the program folder), `state` and \
                 whether it is the `default`.",
        read_only: true,
        long_running: false,
    },
];

/// The `launcher.*` tools.
#[derive(Debug, Default)]
pub struct LauncherTools;

impl ToolSet for LauncherTools {
    fn area(&self) -> &'static str {
        "launcher"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        _args: &Args,
        _ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        let registry = failed(Registry::open())?;
        match desc.name {
            "launcher.projects" => Ok(ToolOutput::json(failed(projects_json(&registry))?)),
            "launcher.engines" => Ok(ToolOutput::json(failed(engines_json(&registry))?)),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

/// What `launcher.projects` and `ackee projects list --json` report.
pub fn projects_json(registry: &Registry) -> Result<Value, String> {
    let list = registry.projects()?;
    // A project is listed whether or not the engines file can be read.
    let engines = registry.engines().unwrap_or_default();
    let rows: Vec<Value> = list
        .sorted()
        .into_iter()
        .map(|entry| project_row(entry, &engines))
        .collect();
    Ok(json!({ "projects": rows }))
}

/// One project: where the list says it is, and what its own files say it is.
fn project_row(entry: &ProjectEntry, engines: &EngineList) -> Value {
    let info = inspect(Path::new(&entry.path));
    let engine_root = info.engine_root.as_deref().map(stored_path);
    let engine = engine_root
        .as_deref()
        .and_then(|root| engines.find_by_root(root))
        .map(|engine| engine.id.clone());
    let mut row = json!({
        "path": entry.path,
        "state": info.state.name(),
        "name": info.name,
        "title": info.title,
        "description": info.description,
        "language": info.language,
        "engine_version": info.engine_version,
        "engine_root": engine_root,
        "engine": engine,
        "thumbnail": info.thumbnail.as_deref().map(stored_path),
        "space": info.space.map(ackee_launcher_core::Space::name),
        "last_opened": entry.last_opened,
        "pinned": entry.pinned,
    });
    if let ProjectState::Unreadable(why) = &info.state {
        row["error"] = json!(why);
    }
    row
}

/// What `launcher.engines` and `ackee engines list --json` report.
pub fn engines_json(registry: &Registry) -> Result<Value, String> {
    let list = registry.engines()?;
    let default = list.default_engine().map(|engine| engine.id.clone());
    let rows: Vec<Value> = list
        .engines
        .iter()
        .map(|engine| {
            json!({
                "id": engine.id,
                "label": engine.label,
                "root": engine.root,
                "bin": engine.bin,
                "state": engine.state().name(),
                "default": Some(&engine.id) == default.as_ref(),
            })
        })
        .collect();
    Ok(json!({ "default": default, "engines": rows }))
}
