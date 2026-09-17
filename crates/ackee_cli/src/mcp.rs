//! `ackee mcp`: the Model Context Protocol server over stdio.
//!
//! Stdout carries the protocol, so the logger installed here prints to stderr and keeps the
//! lines in a buffer the server turns into log notifications.

use std::io::BufReader;
use std::path::{Path, PathBuf};

use ackee_engine::core::log;
use ackee_mcp::desc::Permission;
use ackee_mcp::{Cancellations, Outbox, Server, ServerInfo, serve};
use ackee_project::Project;

/// How many log lines the server keeps for `logging/setLevel` and `logs.read`.
const LOG_LINES: usize = 2048;

/// Reads `--allow read,edit,...`, naming the first word that is not a permission.
pub fn parse_allow(list: &str) -> Result<Vec<Permission>, String> {
    let mut allowed = Vec::new();
    for word in list
        .split(',')
        .map(str::trim)
        .filter(|word| !word.is_empty())
    {
        let permission = Permission::parse(word).ok_or_else(|| {
            let names: Vec<&str> = Permission::ALL.iter().map(|p| p.as_str()).collect();
            format!(
                "`{word}` is not a permission; --allow takes {}",
                names.join(", ")
            )
        })?;
        if !allowed.contains(&permission) {
            allowed.push(permission);
        }
    }
    Ok(allowed)
}

/// What the client is told about the project it is connected to.
fn instructions(project: &Project, scene: Option<&Path>) -> String {
    let mut text = format!(
        "This server works on the Ackee project `{}` ({}) at `{}`.\n",
        project.manifest.project.name,
        project.manifest.project.language.display_name(),
        project.dir.display(),
    );
    if let Some(scene) = scene {
        text.push_str(&format!("The open scene is `{}`.\n", scene.display()));
    }
    text.push_str(
        "Paths in arguments are relative to the project directory and cannot leave it. Tools \
         that build, run or package stream progress and can be cancelled.",
    );
    text
}

/// Serves the protocol on stdin and stdout until the client closes its end.
pub fn run(dir: &Path, scene: Option<&str>, allow: Option<&str>) -> Result<(), String> {
    let project = Project::load(dir)?;
    let scene: Option<PathBuf> = match scene {
        Some(scene) => Some(project.dir.join(scene)),
        None => project.scene_path(),
    };
    let allow = match allow {
        Some(list) => parse_allow(list)?,
        None => Permission::DEFAULT.to_vec(),
    };

    // Anything printed to stdout from here on would be read as a protocol message.
    let logs = log::init_with_capture_to_stderr(LOG_LINES);
    let cancellations = std::sync::Arc::new(Cancellations::default());
    let mut server = Server::new(
        ServerInfo {
            instructions: instructions(&project, scene.as_deref()),
            ..ServerInfo::default()
        },
        Outbox::new(Box::new(std::io::stdout())),
        cancellations,
    );
    server
        .set_allowed(allow)
        .set_log_pump(ackee_mcp::logging::LogPump::new(logs));
    // Phase 14b onwards registers the project, scene, code, graph, run and live tool sets.
    serve(&mut server, Box::new(BufReader::new(std::io::stdin())));
    Ok(())
}
