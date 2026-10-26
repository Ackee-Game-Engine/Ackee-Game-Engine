//! The dedicated server: runs a scene-based game headless and serves it to clients over UDP.
//!
//! ```text
//! ackee_server --module game.dll --scene level.ron [--input input.ron] [--pack game.ackpak]
//!              [--graph name=dir]... [--project ackee.toml] [--listen 0.0.0.0:7777] [--frames N]
//!              [--report report.json] [--save-dir dir] [--threads N] [--quiet]
//!              [--token-key FILE]... [--audience HEX] | [--insecure]
//!
//! ackee_server [--config server.toml]   (a packaged server; with no arguments it reads
//!                                        `server.toml` next to its executable)
//! ```
//!
//! There is no window, renderer or audio: gameplay modules, physics and networking run in a
//! real-time loop at the project's `[net] tick_rate`, one fixed step per frame. It runs until
//! it is stopped, or for `--frames` frames. Once a minute (and when clients come and go) it
//! prints who is connected.
//!
//! **Who may join (Phase 69c).** Only clients with a connect token signed by a backend with a
//! key given by `--token-key` (`ackee token new-key` makes one, `ackee token issue` signs a
//! token), naming this server's audience (`--audience`, or the random one it prints) or none.
//! `--insecure` lets anyone in, for development on a LAN, and says so in the log.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use ackee_engine::game::{GameAssets, GamePlugin, GameReport};
use ackee_engine::net::{NetConfig, NetRole, PeerId};
use ackee_engine::netplay::{ServerSession, host_udp, stop};
use ackee_engine::prelude::*;
use ackee_engine::vfs;
use ackee_project::launcher::{LauncherConfig, SERVER_LAUNCHER_FILE};

const USAGE: &str = "usage: ackee_server --module <path>... [--graph name=dir]... --scene level.ron [--input input.ron] [--pack game.ackpak] \
                     [--project ackee.toml] [--listen addr:port] [--frames N] [--report r.json] [--save-dir dir] [--threads N] [--quiet]
                     [--token-key FILE]... [--audience HEX] | [--insecure] [--cvar name=value]...
       ackee_server [--config server.toml]   (packaged server; default: server.toml next to the server)";

/// How often the status line is printed while nothing changes.
const STATUS_INTERVAL: Duration = Duration::from_secs(60);
/// Falling further behind than this skips ahead instead of running frames back to back.
const MAX_LAG: Duration = Duration::from_millis(250);

#[derive(Debug, Default)]
struct Args {
    /// The packaged game's name from `server.toml`; a loose run has none.
    game_name: Option<String>,
    /// Started from a packaged game's `server.toml`.
    packaged: bool,
    /// The project's `[crash] dsn`, from `server.toml`.
    crash_dsn: Option<String>,
    modules: Vec<PathBuf>,
    /// Graph modules by name, with their directories.
    graphs: Vec<(String, PathBuf)>,
    scene: Option<PathBuf>,
    input: Option<PathBuf>,
    pack: Option<PathBuf>,
    /// Packs mounted over `pack`, in order (Phase 44a).
    layers: Vec<PathBuf>,
    config: Option<PathBuf>,
    listen: Option<SocketAddr>,
    frames: Option<u64>,
    report: Option<PathBuf>,
    save_dir: Option<PathBuf>,
    quiet: bool,
    /// Worker threads for the engine pool; `None` leaves the pool to size itself.
    threads: Option<usize>,
    physics_layers: ackee_project::PhysicsLayersSection,
    net: Option<ackee_project::NetSection>,
    /// `--token-key`: backends' keys whose connect tokens the server takes (Phase 69c).
    token_keys: Vec<PathBuf>,
    /// `--audience`: what the server is called in tokens.
    audience: Option<u64>,
    /// `--insecure`: anyone may join.
    insecure: bool,
    /// `--cvar name=value`, in order (Phase 85b).
    cvars: Vec<String>,
    /// The project's `[cvars]`, from `--project` or `server.toml`.
    cvars_section: Option<ackee_project::CvarsSection>,
    /// `server.toml`'s `[debug]`: a packaged server is a shipping build unless it says
    /// `development = true`.
    shipped_debug: Option<ackee_project::DebugSection>,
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
            "--threads" => {
                args.threads = Some(
                    value("--threads")?
                        .parse()
                        .map_err(|_| "--threads needs a number".to_string())?,
                );
            }
            "--quiet" => args.quiet = true,
            "--token-key" => args.token_keys.push(value("--token-key")?.into()),
            "--audience" => {
                let text = value("--audience")?;
                args.audience = Some(
                    u64::from_str_radix(text.trim_start_matches("0x"), 16)
                        .ok()
                        .filter(|&n| n != 0)
                        .ok_or_else(|| {
                            format!(
                                "--audience expects a non-zero hexadecimal number, got `{text}`"
                            )
                        })?,
                );
            }
            "--insecure" => args.insecure = true,
            "--cvar" => args.cvars.push(value("--cvar")?),
            "--project" => {
                let path = value("--project")?;
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("cannot read `{path}`: {e}"))?;
                let manifest = ackee_project::Manifest::parse(&text)
                    .map_err(|e| format!("invalid `{path}`: {e}"))?;
                args.physics_layers = manifest.physics.layers;
                args.net = Some(manifest.net);
                args.cvars_section = Some(manifest.cvars);
                if args.threads.is_none() {
                    args.threads = manifest.engine.threads;
                }
            }
            "--help" | "-h" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument `{other}`\n{USAGE}")),
        }
    }
    Ok(args)
}

/// The console variables (Phase 85b): a packaged server is a shipping build unless its
/// `[debug]` says otherwise; then the project's `[cvars]` and `--cvar`.
fn apply_cvars(args: &Args) -> Result<(), String> {
    use ackee_engine::core::cvar;
    cvar::set_shipping(args.shipped_debug.as_ref().is_some_and(|d| !d.development));
    if let Some(section) = &args.cvars_section {
        let pairs = section.assignments(None)?;
        for error in
            cvar::global_mut().apply_profile(pairs.iter().map(|(n, v)| (n.as_str(), v.as_str())))
        {
            eprintln!("warning: [cvars]: {error}");
        }
    }
    cvar::apply_command_line(args.cvars.iter().map(String::as_str))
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
    args.game_name = Some(config.game.name.clone());
    args.packaged = true;
    args.shipped_debug = Some(config.debug.clone());
    if args.cvars_section.is_none() {
        args.cvars_section = Some(config.cvars.clone());
    }
    args.crash_dsn.clone_from(&config.game.crash_dsn);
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
        // In layers (Phase 44a): the game's packs and its DLC (a server takes no player's mods).
        let mods = None::<PathBuf>;
        let layers = ackee_project::layers::content_layers(base, &config.game, mods.as_deref())?;
        for warning in &layers.warnings {
            eprintln!("warning: {warning}");
        }
        let mut packs = layers.layers.into_iter().map(|layer| layer.path);
        args.pack = packs.next();
        args.layers = packs.collect();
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
        rejoin_grace: std::time::Duration::from_secs(u64::from(section.rejoin_grace)),
        voice_chat: section.voice_chat,
        host_migration: section.host_migration,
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

/// Mounts a pack over the content already at `root` (Phase 44a): its files replace theirs and
/// its removals hide them.
fn mount_layer(root: &Path, path: &Path) -> Result<(), String> {
    let path = normalize(path)?;
    let pack = vfs::Pack::open(&path)
        .map_err(|e| format!("cannot open pack `{}`: {e}", path.display()))?;
    vfs::mount(root, pack);
    println!("mounted {} over {}", path.display(), root.display());
    Ok(())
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
    apply_cvars(&args)?;
    start_reporting(&args);
    ackee_engine::core::profile::name_thread("main");
    if let Some(threads) = args.threads {
        ackee_engine::core::tasks::configure(threads).map_err(|e| e.to_string())?;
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
    if let Some(root) = &content {
        for layer in &args.layers {
            mount_layer(root, layer)?;
        }
    }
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
    simulation.world_mut().insert_resource(security(&args)?);
    let address = host_udp(simulation.world_mut(), listen, NetRole::DedicatedServer)?;
    println!(
        "listening on {address} ({} ticks a second, up to {} clients)",
        net.tick_rate, net.max_clients
    );
    match ackee_engine::netplay::server_audience(simulation.world()) {
        Some(audience) => println!("connect tokens only; audience {audience:016x}"),
        None => println!("insecure: anyone who can reach the port may join"),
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

/// Whom the server lets in, from `--insecure`, `--token-key` and `--audience` (Phase 69c).
fn security(args: &Args) -> Result<ackee_engine::netplay::NetSecurity, String> {
    use ackee_engine::netplay::NetSecurity;
    if args.insecure {
        if !args.token_keys.is_empty() || args.audience.is_some() {
            return Err(
                "an --insecure server takes no tokens: leave out --token-key and --audience".into(),
            );
        }
        return Ok(NetSecurity::Insecure);
    }
    Ok(NetSecurity::Tokens {
        keys: args
            .token_keys
            .iter()
            .map(|path| ackee_engine::net::TokenKey::read_file(path))
            .collect::<Result<_, _>>()?,
        audience: args.audience,
    })
}

fn main() -> ExitCode {
    // The crash monitor is this executable started again (Phase 29b).
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some(ackee_engine::report::MONITOR_FLAG) {
        return match ackee_engine::report::run_monitor(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::FAILURE
            }
        };
    }
    match ackee_engine::report::run_guarded(run) {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(message)) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
        Err(crash) => {
            match crash.report {
                Some(dir) => eprintln!(
                    "the server crashed: {}\na report is in `{}`",
                    crash.message,
                    dir.display()
                ),
                None => eprintln!("the server crashed: {}", crash.message),
            }
            ExitCode::FAILURE
        }
    }
}

/// Starts the log, crash reports and the native crash monitor (Phase 29), as the player does:
/// beside a packaged server's save directory, inside a loose run's. A server runs for hours,
/// so it always keeps a log file.
fn start_reporting(args: &Args) {
    use ackee_engine::core::log::{GameLog, init_game};
    let save_dir = args
        .save_dir
        .clone()
        .or_else(|| {
            args.scene
                .as_deref()
                .and_then(Path::parent)
                .map(|dir| dir.join("saves"))
        })
        .unwrap_or_else(|| PathBuf::from("saves"));
    let home = match args.packaged {
        true => save_dir
            .parent()
            .map_or_else(|| save_dir.clone(), Path::to_path_buf),
        false => save_dir,
    };
    let (tail, log_file) = match init_game(&GameLog {
        dir: Some(home.join("logs")),
        ..GameLog::default()
    }) {
        Some((tail, file)) => (Some(tail), file),
        None => (None, None),
    };
    ackee_engine::report::install(ackee_engine::report::Settings {
        dir: home.join("crashes"),
        log: tail,
        log_file,
    });
    let name = args.game_name.as_deref().unwrap_or("ackee game");
    ackee_engine::report::set_game(&format!("{name} (server)"), None);
    if let Some(dsn) = &args.crash_dsn
        && let Err(error) = ackee_engine::report::configure_sending(dsn)
    {
        ackee_engine::core::log::warn!(%error, "crash reports will stay on disk");
    }
    let monitor = std::env::current_exe()
        .map_err(|error| error.to_string())
        .and_then(|exe| ackee_engine::report::start_monitor(&exe));
    if let Err(error) = monitor {
        ackee_engine::core::log::warn!(%error, "native crashes will not be reported");
    }
}
