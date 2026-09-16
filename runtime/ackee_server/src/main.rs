//! The dedicated server: runs a scene-based game headless and serves it to clients over UDP.
//!
//! ```text
//! ackee_server --module game.dll --scene level.ron [--input input.ron] [--pack game.ackpak]
//!              [--graph name=dir]... [--project ackee.toml] [--listen 0.0.0.0:7777]
//!              [--listen-web 0.0.0.0:7778] [--frames N]
//!              [--report report.json] [--save-dir dir] [--quiet]
//!
//! ackee_server [--config server.toml]   (a packaged server; with no arguments it reads
//!                                        `server.toml` next to its executable)
//! ```
//!
//! `--listen-web` additionally accepts browser clients over WebSocket, into the same session:
//! a page cannot open a UDP socket, so a web build of the game connects there instead. Both
//! kinds of client see the same tick and the same snapshots.
//!
//! There is no window, renderer or audio: gameplay modules, physics and networking run in a
//! real-time loop at the project's `[net] tick_rate`, one fixed step per frame. It runs until
//! it is stopped, or for `--frames` frames. Once a minute (and when clients come and go) it
//! prints who is connected.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use ackee_engine::game::{GameAssets, GamePlugin, GameReport};
use ackee_engine::net::{NetConfig, NetRole, PeerId};
use ackee_engine::netplay::{ServerSession, host, stop};
use ackee_engine::prelude::*;
use ackee_engine::vfs;
use ackee_project::launcher::{LauncherConfig, SERVER_LAUNCHER_FILE};

const USAGE: &str = "usage: ackee_server --module <path>... [--graph name=dir]... --scene level.ron [--input input.ron] [--pack game.ackpak] \
                     [--project ackee.toml] [--listen addr:port] [--listen-web addr:port] [--frames N] [--report r.json] [--save-dir dir] [--quiet]
       ackee_server [--config server.toml]   (packaged server; default: server.toml next to the server)";

/// How often the status line is printed while nothing changes.
const STATUS_INTERVAL: Duration = Duration::from_secs(60);
/// Falling further behind than this skips ahead instead of running frames back to back.
const MAX_LAG: Duration = Duration::from_millis(250);

#[derive(Debug, Default)]
struct Args {
    modules: Vec<PathBuf>,
    /// Graph modules by name, with their directories.
    graphs: Vec<(String, PathBuf)>,
    scene: Option<PathBuf>,
    input: Option<PathBuf>,
    pack: Option<PathBuf>,
    config: Option<PathBuf>,
    listen: Option<SocketAddr>,
    /// Where browser clients connect, over WebSocket.
    listen_web: Option<SocketAddr>,
    frames: Option<u64>,
    report: Option<PathBuf>,
    save_dir: Option<PathBuf>,
    quiet: bool,
    physics_layers: ackee_project::PhysicsLayersSection,
    net: Option<ackee_project::NetSection>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--module" => args.modules.push(value("--module")?.into()),
            "--graph" => args
                .graphs
                .push(ackee_project::launcher::parse_graph_argument(&value(
                    "--graph",
                )?)?),
            "--scene" => args.scene = Some(value("--scene")?.into()),
            "--input" => args.input = Some(value("--input")?.into()),
            "--pack" => args.pack = Some(value("--pack")?.into()),
            "--config" => args.config = Some(value("--config")?.into()),
            "--listen-web" => {
                let text = value("--listen-web")?;
                args.listen_web = Some(text.parse().map_err(|_| {
                    format!("--listen-web expects an address like 0.0.0.0:7778, got `{text}`")
                })?);
            }
            "--listen" => {
                let text = value("--listen")?;
                args.listen = Some(text.parse().map_err(|_| {
                    format!("--listen expects an address like 0.0.0.0:7777, got `{text}`")
                })?);
            }
            "--frames" => {
                args.frames = Some(
                    value("--frames")?
                        .parse()
                        .map_err(|_| "--frames needs a number".to_string())?,
                );
            }
            "--report" => args.report = Some(value("--report")?.into()),
            "--save-dir" => args.save_dir = Some(value("--save-dir")?.into()),
            "--quiet" => args.quiet = true,
            "--project" => {
                let path = value("--project")?;
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("cannot read `{path}`: {e}"))?;
                let manifest = ackee_project::Manifest::parse(&text)
                    .map_err(|e| format!("invalid `{path}`: {e}"))?;
                args.physics_layers = manifest.physics.layers;
                args.net = Some(manifest.net);
            }
            "--help" | "-h" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument `{other}`\n{USAGE}")),
        }
    }
    Ok(args)
}

/// `--config`, or `server.toml` beside the server when no modules or scene are given.
fn config_path(args: &Args) -> Option<PathBuf> {
    if let Some(path) = &args.config {
        return Some(path.clone());
    }
    if !args.modules.is_empty() || !args.graphs.is_empty() || args.scene.is_some() {
        return None;
    }
    let beside = std::env::current_exe()
        .ok()?
        .with_file_name(SERVER_LAUNCHER_FILE);
    beside.is_file().then_some(beside)
}

/// Fills in what the command line didn't set from a packaged server's `server.toml`.
fn apply_config(args: &mut Args, path: &Path) -> Result<(), String> {
    let config = LauncherConfig::load(path)?;
    let base = path.parent().unwrap_or(Path::new("."));
    if args.modules.is_empty() && args.graphs.is_empty() {
        args.modules = config.game.modules.iter().map(|m| base.join(m)).collect();
        args.graphs = config
            .game
            .graphs
            .iter()
            .map(|graph| (graph.name.clone(), base.join(&graph.dir)))
            .collect();
    }
    if args.pack.is_none() {
        args.pack = config.game.pack.as_ref().map(|pack| base.join(pack));
    }
    let resolve = |name: &str| match args.pack {
        Some(_) => PathBuf::from(name),
        None => base.join(name),
    };
    if args.scene.is_none() {
        args.scene = Some(resolve(&config.game.scene));
        if args.input.is_none() {
            args.input = config.game.input.as_deref().map(resolve);
        }
    }
    if args.physics_layers.is_empty() {
        args.physics_layers = config.physics.layers.clone();
    }
    args.net.get_or_insert(config.net.clone());
    if args.listen.is_none()
        && let Some(server) = &config.server
    {
        args.listen = Some(
            server
                .listen
                .parse()
                .map_err(|_| format!("invalid `server.listen` in `{}`", path.display()))?,
        );
    }
    if args.save_dir.is_none() {
        args.save_dir = Some(base.join("saves"));
    }
    Ok(())
}

fn net_config(section: &ackee_project::NetSection) -> NetConfig {
    NetConfig {
        tick_rate: section.tick_rate,
        snapshot_rate: section.snapshot_rate,
        port: section.port,
        max_clients: section.max_clients,
    }
}

fn normalize(path: &Path) -> Result<PathBuf, String> {
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("`{}`: {e}", path.display()))?;
    Ok(
        match canonical.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
            Some(stripped) => PathBuf::from(stripped),
            None => canonical,
        },
    )
}

/// Mounts a content pack at a directory named after it and returns that directory.
fn mount_pack(path: &Path) -> Result<PathBuf, String> {
    let path = normalize(path)?;
    let pack = vfs::Pack::open(&path)
        .map_err(|e| format!("cannot open pack `{}`: {e}", path.display()))?;
    let root = path.with_extension("");
    vfs::mount(&root, pack);
    Ok(root)
}

fn run() -> Result<(), String> {
    let mut args = parse_args()?;
    if let Some(path) = config_path(&args) {
        apply_config(&mut args, &path)?;
    }
    let Some(scene) = args.scene.clone() else {
        return Err(format!("no scene given\n{USAGE}"));
    };
    let net = net_config(&args.net.clone().unwrap_or_default());
    let listen = args
        .listen
        .unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], net.port)));

    let mut app = App::new();
    for module in &args.modules {
        app.load_module(module).map_err(|e| e.to_string())?;
    }
    for (name, dir) in &args.graphs {
        app.load_graph_module(name, dir)
            .map_err(|e| e.to_string())?;
    }
    if let Some(host) = app.world().resource::<ScriptHost>() {
        for (_, info) in host.modules() {
            println!(
                "loaded {} ({}, {})",
                info.name,
                info.language_label(),
                info.toolchain
            );
        }
    }
    let content = args.pack.as_deref().map(mount_pack).transpose()?;
    let in_content = |root: &Path, path: &Path| vfs::lexical_normalize(&root.join(path));
    let scene = match &content {
        Some(root) => in_content(root, &scene),
        None => normalize(&scene)?,
    };
    if !vfs::is_file(&scene) {
        return Err(format!("scene `{}` not found", scene.display()));
    }
    let input_map = args.input.as_deref().map(|input| match &content {
        Some(root) => in_content(root, input),
        None => input.to_owned(),
    });
    let root = scene.parent().map(PathBuf::from).unwrap_or_default();
    let save_dir = args.save_dir.clone().unwrap_or_else(|| root.join("saves"));
    let layers = &args.physics_layers;
    let physics_layers = ackee_engine::physics::CollisionLayers::new(&layers.names, &layers.ignore)
        .map_err(|e| format!("invalid [physics.layers]: {e}"))?;
    let step = net.tick_step();
    app.set_fixed_delta(Some(step)).add_plugin(GamePlugin {
        assets: GameAssets {
            root,
            scene: scene.clone(),
            save_dir,
        },
        input_map,
        audio_output: false,
        hot_reload: false,
        physics_layers,
        net: net.clone(),
    });
    let mut simulation = app.into_simulation().map_err(|e| e.to_string())?;
    let addresses = host(
        simulation.world_mut(),
        listen,
        args.listen_web,
        NetRole::DedicatedServer,
    )?;
    println!(
        "listening on {} ({} ticks a second, up to {} clients)",
        addresses.udp, net.tick_rate, net.max_clients
    );
    if let Some(websocket) = addresses.websocket {
        println!("browser clients: ws://{websocket}");
    }

    let started = Instant::now();
    let mut next = started;
    let mut last_status = started;
    let mut clients: Vec<PeerId> = Vec::new();
    let mut frame = 0u64;
    while args.frames.is_none_or(|frames| frame < frames) {
        simulation.step().map_err(|e| e.to_string())?;
        frame += 1;
        if simulation.world().resource::<AppExit>().is_some() {
            break;
        }

        let now_clients = simulation
            .world()
            .resource::<ServerSession>()
            .map(|session| session.session.clients())
            .unwrap_or_default();
        let changed = now_clients != clients;
        if !args.quiet {
            for peer in now_clients.iter().filter(|p| !clients.contains(p)) {
                println!("client {} joined", peer.0);
            }
            for peer in clients.iter().filter(|p| !now_clients.contains(p)) {
                println!("client {} left", peer.0);
            }
            if changed || last_status.elapsed() >= STATUS_INTERVAL {
                let tick = simulation
                    .world()
                    .resource::<ServerSession>()
                    .map_or(0, |session| session.session.tick());
                println!(
                    "{} client{} connected, tick {tick}, up {:.0} s",
                    now_clients.len(),
                    if now_clients.len() == 1 { "" } else { "s" },
                    started.elapsed().as_secs_f64()
                );
                last_status = Instant::now();
            }
        }
        clients = now_clients;

        // Real time: one frame per tick, sleeping until the next one is due.
        next += step;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > MAX_LAG {
            next = now;
        }
    }

    let world = simulation.world_mut();
    stop(world);
    if let Some(path) = &args.report {
        std::fs::write(path, GameReport::capture(world).to_json())
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        println!("wrote report {}", path.display());
    }
    simulation.finish();
    println!("stopped after {frame} frames");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
