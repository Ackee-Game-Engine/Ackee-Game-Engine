//! `ackee projects` and `ackee engines`: the Ackee Launcher's lists from the command line
//! (Phase 93a).
//!
//! The lists are the developer's own, kept in the per-user settings folder
//! (`ackee_launcher_core`). `ackee new` and `ackee edit` add the project they touch through
//! [`record`]; everything else here is asked for by name.

use std::path::{Path, PathBuf};

use ackee_launcher_core::{ProjectState, Registry, engines, inspect, scan, stored_path};
use serde_json::{Value, json};

use crate::paths;

pub const PROJECTS_USAGE: &str = "\
ackee projects <action> ...
    list [--json]
        The projects the launcher knows, pinned first and then the most recently opened:
        each one's title, language, folder and engine, and whether it is still there.
    add <project-dir>
        Put a project on the list.
    remove <project-dir>
        Take a project off the list. Its files are not touched.
    scan <dir> [--depth N]
        Add every project under a folder, no more than N folders down (default 3).";

pub const ENGINES_USAGE: &str = "\
ackee engines <action> ...
    list [--json]
        The engines the launcher knows: each one's id, checkout and program folder, whether
        it is built, and which is the default for new projects.
    add [checkout-dir] [--bin <dir>] [--label <text>]
        Put an engine on the list. Without a folder, the engine this `ackee` belongs to.
        --bin is where its programs were built; without it, `target/release` or
        `target/debug` in the checkout, whichever has them.
    remove <id>
        Take an engine off the list. Its files are not touched.
    default [id]
        Make an engine the one new projects use, or print which one is.";

/// Notes that the project in `dir` was made or opened. A failure only warns: the lists are a
/// convenience, and no command fails for want of one.
pub fn record(dir: &Path) {
    let recorded = Registry::open().and_then(|registry| {
        registry.update_projects(|list| list.record(&stored_path(dir), ackee_launcher_core::now()))
    });
    if let Err(e) = recorded {
        eprintln!("warning: the launcher's project list was not updated: {e}");
    }
}

/// `ackee projects <action> ...`.
pub fn cmd_projects(args: &[String]) -> Result<(), String> {
    let Some((action, rest)) = args.split_first() else {
        println!("{PROJECTS_USAGE}");
        return Ok(());
    };
    let parsed = crate::parse(rest, &["--json"], &["--depth"])?;
    let registry = Registry::open()?;
    let one_dir = || match parsed.positional.as_slice() {
        [dir] => Ok(PathBuf::from(dir)),
        _ => Err(format!(
            "`ackee projects {action}` needs one folder\n\n{PROJECTS_USAGE}"
        )),
    };
    match action.as_str() {
        "list" => {
            let report = ackee_mcp::tools::launcher::projects_json(&registry)?;
            let rows = report["projects"].as_array().cloned().unwrap_or_default();
            if parsed.has("--json") {
                println!("{}", pretty(&report));
            } else if rows.is_empty() {
                println!("no projects yet: `ackee new` makes one, `ackee projects add` lists one");
            } else {
                for row in &rows {
                    print_project(row);
                }
            }
            Ok(())
        }
        "add" => {
            let dir = one_dir()?;
            let info = inspect(&dir);
            match &info.state {
                ProjectState::Ok => {}
                ProjectState::Missing => {
                    return Err(format!(
                        "`{}` has no `ackee.toml`: it is not an Ackee project",
                        dir.display()
                    ));
                }
                ProjectState::Unreadable(why) => return Err(why.clone()),
            }
            let path = stored_path(&dir);
            let added = registry.update_projects(|list| list.add(&path))?;
            println!(
                "{} `{}` ({path})",
                if added { "added" } else { "already listed:" },
                info.title
            );
            Ok(())
        }
        "remove" => {
            let path = stored_path(&one_dir()?);
            if registry.update_projects(|list| list.remove(&path))? {
                println!("removed {path} from the list (its files are untouched)");
                Ok(())
            } else {
                Err(format!("`{path}` is not on the list"))
            }
        }
        "scan" => {
            let dir = one_dir()?;
            if !dir.is_dir() {
                return Err(format!("`{}` is not a folder", dir.display()));
            }
            let depth = match parsed.value("--depth") {
                Some(text) => text
                    .parse()
                    .map_err(|_| format!("--depth expects a whole number, got `{text}`"))?,
                None => 3,
            };
            let found: Vec<String> = scan(&dir, depth)
                .iter()
                .map(|path| stored_path(path))
                .collect();
            let added = registry.update_projects(|list| {
                found
                    .iter()
                    .map(|path| (path.as_str(), list.add(path)))
                    .collect::<Vec<_>>()
            })?;
            for (path, added) in &added {
                println!("{} {path}", if *added { "added  " } else { "listed " });
            }
            println!(
                "{} project(s) found, {} new",
                added.len(),
                added.iter().filter(|(_, added)| *added).count()
            );
            Ok(())
        }
        other => Err(format!("unknown action `{other}`\n\n{PROJECTS_USAGE}")),
    }
}

fn print_project(row: &Value) {
    let text = |key: &str| row[key].as_str().unwrap_or_default();
    let mut notes = Vec::new();
    if row["pinned"] == json!(true) {
        notes.push("pinned".to_owned());
    }
    match text("state") {
        "ok" => {}
        "missing" => notes.push("MISSING".to_owned()),
        _ => notes.push(format!("UNREADABLE: {}", text("error"))),
    }
    let notes = if notes.is_empty() {
        String::new()
    } else {
        format!("  [{}]", notes.join(", "))
    };
    println!("{}{notes}", text("title"));
    println!("    {}", text("path"));
    let mut facts = Vec::new();
    if !text("language").is_empty() {
        facts.push(text("language").to_owned());
    }
    match (row["engine"].as_str(), row["engine_root"].as_str()) {
        (Some(id), _) => facts.push(format!("engine {id}")),
        (None, Some(root)) => facts.push(format!("engine at {root} (not on the engines list)")),
        (None, None) => {}
    }
    if !text("engine_version").is_empty() {
        facts.push(format!("saved by {}", text("engine_version")));
    }
    if !facts.is_empty() {
        println!("    {}", facts.join(", "));
    }
}

/// `ackee engines <action> ...`.
pub fn cmd_engines(args: &[String]) -> Result<(), String> {
    let Some((action, rest)) = args.split_first() else {
        println!("{ENGINES_USAGE}");
        return Ok(());
    };
    let parsed = crate::parse(rest, &["--json"], &["--bin", "--label"])?;
    let registry = Registry::open()?;
    let one_id = || match parsed.positional.as_slice() {
        [id] => Ok(id.as_str()),
        _ => Err(format!(
            "`ackee engines {action}` needs an engine's id\n\n{ENGINES_USAGE}"
        )),
    };
    match action.as_str() {
        "list" => {
            let list = registry.engines()?;
            let default = list.default_engine().map(|engine| engine.id.clone());
            if parsed.has("--json") {
                println!(
                    "{}",
                    pretty(&ackee_mcp::tools::launcher::engines_json(&registry)?)
                );
            } else if list.engines.is_empty() {
                println!("no engines yet: `ackee engines add` lists the one this `ackee` is from");
            } else {
                for engine in &list.engines {
                    let is_default = Some(&engine.id) == default.as_ref();
                    println!(
                        "{}{}  [{}]",
                        engine.title(),
                        if is_default { " (default)" } else { "" },
                        engine.state().name().replace('_', " ")
                    );
                    println!("    id       {}", engine.id);
                    println!("    checkout {}", engine.root);
                    println!("    programs {}", engine.bin);
                }
            }
            Ok(())
        }
        "add" => {
            let (root, bin) = match parsed.positional.as_slice() {
                [] => (paths::engine_root()?, own_bin_dir()),
                [dir] => {
                    let root = paths::normalize(Path::new(dir))
                        .map_err(|e| format!("engine folder `{dir}`: {e}"))?;
                    if !engines::is_engine_checkout(&root) {
                        return Err(format!(
                            "`{}` is not an Ackee engine checkout (it has no `sdk/rust/ackee` \
                             and `sdk/cpp`)",
                            root.display()
                        ));
                    }
                    (root, None)
                }
                _ => {
                    return Err(format!(
                        "expected at most one engine folder\n\n{ENGINES_USAGE}"
                    ));
                }
            };
            let bin = match parsed.value("--bin") {
                Some(dir) => PathBuf::from(dir),
                // Not built yet: the folder a debug build will fill.
                None => bin
                    .or_else(|| engines::find_bin(&root))
                    .unwrap_or_else(|| root.join("target/debug")),
            };
            let label = parsed.value("--label").unwrap_or_default();
            let (root, bin) = (stored_path(&root), stored_path(&bin));
            let (id, state, is_default) = registry.update_engines(|list| {
                let id = list.add(&root, &bin, label);
                let state = list.find(&id).map(|engine| engine.state());
                let is_default = list.default.as_deref() == Some(id.as_str());
                (id, state, is_default)
            })?;
            println!(
                "engine `{id}`{}: {root}",
                if is_default { " (default)" } else { "" }
            );
            println!("    programs {bin}");
            if state == Some(engines::EngineState::NotBuilt) {
                println!(
                    "    not built yet: cargo build -p ackee_cli -p ackee_player -p ackee_editor"
                );
            }
            Ok(())
        }
        "remove" => {
            let id = one_id()?;
            if registry.update_engines(|list| list.remove(id))? {
                println!("removed engine `{id}` from the list (its files are untouched)");
                Ok(())
            } else {
                Err(format!("no engine `{id}` on the list"))
            }
        }
        "default" => {
            if parsed.positional.is_empty() {
                match registry.engines()?.default_engine() {
                    Some(engine) => println!("{}", engine.id),
                    None => println!("no engines yet"),
                }
                return Ok(());
            }
            let id = one_id()?;
            registry.update_engines(|list| list.set_default(id))??;
            println!("new projects use engine `{id}`");
            Ok(())
        }
        other => Err(format!("unknown action `{other}`\n\n{ENGINES_USAGE}")),
    }
}

/// The folder this `ackee` is in, when the engine it belongs to is the one it was built from:
/// then its siblings are that engine's programs.
fn own_bin_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).expect("JSON values serialize")
}

pub const RETARGET_USAGE: &str = "\
ackee retarget [project-dir] [--engine <checkout-dir>]
    Point a project at an engine: this `ackee`'s, or the checkout --engine names. The one
    SDK path in the project's `Cargo.toml` or `CMakeLists.txt` is rewritten, and `[project]
    engine` in `ackee.toml`; nothing else in them moves. A file whose path cannot be
    recognised is left alone, with the line to change by hand.";

/// `ackee retarget [project-dir] [--engine <checkout-dir>]` (Phase 93f).
pub fn cmd_retarget(args: &[String]) -> Result<(), String> {
    let parsed = crate::parse(args, &[], &["--engine"])?;
    if parsed.positional.len() > 1 {
        return Err(format!(
            "expected at most one project folder\n\n{RETARGET_USAGE}"
        ));
    }
    let dir = parsed.project_dir()?;
    let own = paths::engine_root();
    let (root, version) = match parsed.value("--engine") {
        None => (own?, Some(ackee_project::ENGINE_VERSION.to_owned())),
        Some(engine) => {
            let root = paths::normalize(Path::new(engine))
                .map_err(|e| format!("engine folder `{engine}`: {e}"))?;
            if !engines::is_engine_checkout(&root) {
                return Err(format!(
                    "`{}` is not an Ackee engine checkout (it has no `sdk/rust/ackee` and \
                     `sdk/cpp`)",
                    root.display()
                ));
            }
            // Another engine's version is that engine's to say.
            let version = if own.as_ref().is_ok_and(|own| *own == root) {
                Some(ackee_project::ENGINE_VERSION.to_owned())
            } else {
                engines::find_bin(&root)
                    .and_then(|bin| {
                        ackee_launcher_core::EngineInfo::ask(
                            &bin.join(engines::program_name("ackee")),
                        )
                        .ok()
                    })
                    .map(|info| info.version)
            };
            (root, version)
        }
    };
    let done = ackee_launcher_core::retarget::retarget(&dir, &root, version.as_deref())?;
    if done.changed.is_empty() {
        println!("already on the engine at {}", stored_path(&root));
    } else {
        println!(
            "now on the engine at {} (rewrote {})",
            stored_path(&root),
            done.changed.join(", ")
        );
    }
    if version.is_none() {
        println!(
            "note: that engine is not built, so its version is not known and `[project] \
             engine` was left as it was"
        );
    }
    let launch_files = [
        ".vscode/launch.json",
        ".vscode/tasks.json",
        ".vs/launch.vs.json",
    ];
    if !done.changed.is_empty() && launch_files.iter().any(|file| dir.join(file).is_file()) {
        println!(
            "note: the debugger's launch files ({}) still name the programs they were written \
             for; delete them and `ackee edit` writes new ones",
            launch_files.join(", ")
        );
    }
    Ok(())
}

/// `ackee launcher [--page <name>]`: opens the Ackee Launcher, and does not wait for it.
pub fn cmd_launcher(args: &[String]) -> Result<(), String> {
    let parsed = crate::parse(args, &[], &["--page"])?;
    if !parsed.positional.is_empty() {
        return Err("`ackee launcher` takes no folder: it lists every project".to_owned());
    }
    // `ACKEE_LAUNCHER` names another, as it does for the editor; else the one beside `ackee`.
    let launcher = match std::env::var_os("ACKEE_LAUNCHER").filter(|value| !value.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => paths::sibling_executable("ackee_launcher")?,
    };
    let mut command = std::process::Command::new(&launcher);
    if let Some(page) = parsed.value("--page") {
        command.args(["--page", page]);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| format!("failed to start {}: {e}", launcher.display()))
}
