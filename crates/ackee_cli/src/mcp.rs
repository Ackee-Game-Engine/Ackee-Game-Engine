//! `ackee mcp`: the Model Context Protocol server over stdio.
//!
//! Stdout carries the protocol, so the logger installed here prints to stderr and keeps the
//! lines in a buffer the server turns into log notifications.

use std::io::BufReader;
use std::path::Path;

use ackee_engine::core::log;
use ackee_mcp::desc::Permission;
use ackee_mcp::session::{Session, SessionOptions};
use ackee_mcp::tools::{
    assets::AssetTools, code::CodeTools, graph::GraphTools, project::ProjectTools, run::RunTools,
    scene::SceneTools, terrain::TerrainTools,
};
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

/// Opens the project in a headless editor and builds the server that works on it.
pub fn server(
    dir: &Path,
    scene: Option<&str>,
    allow: Vec<Permission>,
    outbox: Outbox,
    logs: Option<ackee_engine::core::log::LogBuffer>,
) -> Result<Server, String> {
    let project = Project::load(dir)?;
    let session = Session::open(SessionOptions {
        project: project.dir.clone(),
        scene: scene.map(str::to_string),
        modules: Vec::new(),
    })?;
    let open_scene = session.editor().scene_path().map(Path::to_path_buf);
    let session = session.shared();

    let mut server = Server::new(
        ServerInfo {
            instructions: instructions(&project, open_scene.as_deref()),
            ..ServerInfo::default()
        },
        outbox,
        std::sync::Arc::new(Cancellations::default()),
    );
    server
        .add(Box::new(ProjectTools::new(session.clone())))
        .add(Box::new(AssetTools::new(session.clone())))
        .add(Box::new(SceneTools::new(session.clone())))
        .add(Box::new(TerrainTools::new(session.clone())))
        .add(Box::new(CodeTools::new(session.clone())))
        .add(Box::new(GraphTools::new(session.clone())))
        .add(Box::new(RunTools::new(session).with_logs(logs.clone())))
        .set_allowed(allow)
        .set_log_pump(ackee_mcp::logging::LogPump::new(logs));
    // Phase 14g adds the live editor and game tools.
    Ok(server)
}

/// Serves the protocol on stdin and stdout until the client closes its end.
pub fn run(dir: &Path, scene: Option<&str>, allow: Option<&str>) -> Result<(), String> {
    let allow = match allow {
        Some(list) => parse_allow(list)?,
        None => Permission::DEFAULT.to_vec(),
    };
    // Anything printed to stdout from here on would be read as a protocol message.
    let logs = log::init_with_capture_to_stderr(LOG_LINES);
    let outbox = Outbox::new(Box::new(std::io::stdout()));
    let mut server = server(dir, scene, allow, outbox, logs)?;
    serve(&mut server, Box::new(BufReader::new(std::io::stdin())));
    Ok(())
}
