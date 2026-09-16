//! The `ackee` command-line tool.
//!
//! ```text
//! ackee new <name> [--lang cpp|rust] [--dir <parent>]
//! ackee build [project-dir]
//! ackee run [project-dir] [--frames N] [--screenshot out.png] [--no-hot-reload]
//!           [--server | --listen addr:port | --connect host:port]
//! ackee edit [project-dir] [--scene level.ron] [--screenshot out.png] [--select Name]
//! ackee bake [project-dir] [--scene level.ron]
//! ackee cook [project-dir] [--out game.ackpak]
//! ackee package [project-dir] [--out dir] [--static | --server] [--target macos|web]
//! ackee serve [project-dir] [--out dir] [--port N] [--no-watch]
//! ackee parity [name...] [--samples dir] [--out dir]
//! ```

mod builder;
mod macos_app;
mod package;
mod parity;
mod paths;
mod serve;
mod static_player;
mod templates;
mod web_package;

use std::path::PathBuf;
use std::process::ExitCode;

use ackee_project::{Language, Project};

const USAGE: &str = "\
ackee — Ackee Engine command-line tool

USAGE:
    ackee new <name> [--lang cpp|rust] [--dir <parent-dir>]
        Create a gameplay module project (default language: cpp).
    ackee build [project-dir]
        Build the project's module. Rust projects must use edition 2024 or newer.
    ackee run [project-dir] [--frames N] [--screenshot out.png] [--no-hot-reload] [--mute]
              [--replay input.ron] [--record input.ron] [--report report.json]
              [--profile trace.json] [--listen addr:port | --connect host:port]
        Build, then run the project's scene (or demo cube) in the player. While it
        runs, `ackee build` in another terminal hot-reloads the change. --listen hosts
        the game (a listen server with a local player), --connect joins a server.
    ackee run [project-dir] --server [--listen addr:port] [--frames N] [--report report.json]
        Build, then run the project's scene in the dedicated server (no window), on the
        project's [net] port unless --listen says otherwise.
    ackee edit [project-dir] [--scene level.ron] [--mute]
               [--screenshot out.png [--size WxH] [--select Name] [--play frames]]
        Build, then open the project in the Ackee Editor. The editor's Build button
        rebuilds and hot-reloads the gameplay module.
    ackee bake [project-dir] [--scene level.ron]
        Bake the light probe volumes of the startup scene (or --scene, relative to the
        project): trace the scene's light at every probe and write each volume's file.
    ackee cook [project-dir] [--out game.ackpak]
        Cook the game's assets (everything in the startup scene's directory) into a
        content pack. Default output: <project>/dist/<name>.ackpak
    ackee package [project-dir] [--out dir] [--static | --server]
                  [--target macos [--universal] [--sign <identity>] [--entitlements <file>]]
        Build the module in release mode, cook the assets and assemble a runnable game:
        the player (renamed after the project), the module, the pack and game.toml.
        With --static the module is linked into a player built for the game instead of
        shipped as a library (no hot reload; needed for the web and signed macOS builds).
        With --server the package also gets the dedicated server (<name>_server) and its
        server.toml, which listens on the project's [net] port.
        With --target macos the game is wrapped in a <title>.app bundle (Info.plist, icon,
        and game.toml and the pack under Contents/Resources). --universal builds it for
        Apple Silicon and Intel and joins them with lipo (needs --static). --sign signs the
        bundle with the hardened runtime, ready for notarization; --entitlements adds an
        entitlements file to that signature. Bundling runs on macOS only.
        Default output: <project>/dist/<name>/
    ackee serve [project-dir] [--out dir] [--port N] [--host addr] [--no-watch] [--no-optimize]
        Package the project for the web and serve it at http://127.0.0.1:8000/, with the
        media types a wasm page needs. Re-packages when a source file changes unless
        --no-watch. Default output: <project>/dist/<name>-web/
    ackee parity [sample...] [--samples samples] [--out target/parity]
        Run every sample in <samples>/parity.toml (or the named ones) in C++ and Rust
        with the same input and check that screenshots and reports are identical, for
        dynamic and (where the table says so) packaged builds.
    ackee --version";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let Some((command, rest)) = args.split_first() else {
        println!("{USAGE}");
        return Ok(());
    };
    match command.as_str() {
        "new" => cmd_new(rest),
        "build" => cmd_build(rest),
        "run" => cmd_run(rest),
        "edit" => cmd_edit(rest),
        "bake" => cmd_bake(rest),
        "cook" => cmd_cook(rest),
        "package" => cmd_package(rest),
        "serve" => cmd_serve(rest),
        "parity" => cmd_parity(rest),
        "--version" | "-V" => {
            println!("ackee {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    }
}

/// Splits `args` into positional values and `--flag value` / `--switch` options.
struct Parsed {
    positional: Vec<String>,
    options: Vec<(String, Option<String>)>,
}

fn parse(args: &[String], switches: &[&str], valued: &[&str]) -> Result<Parsed, String> {
    let mut parsed = Parsed {
        positional: Vec::new(),
        options: Vec::new(),
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if switches.contains(&arg.as_str()) {
            parsed.options.push((arg.clone(), None));
        } else if valued.contains(&arg.as_str()) {
            let value = it.next().ok_or_else(|| format!("{arg} needs a value"))?;
            parsed.options.push((arg.clone(), Some(value.clone())));
        } else if arg.starts_with("--") {
            return Err(format!("unknown option `{arg}`\n\n{USAGE}"));
        } else {
            parsed.positional.push(arg.clone());
        }
    }
    Ok(parsed)
}

impl Parsed {
    fn value(&self, name: &str) -> Option<&str> {
        self.options
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .and_then(|(_, v)| v.as_deref())
    }

    fn has(&self, name: &str) -> bool {
        self.options.iter().any(|(n, _)| n == name)
    }

    fn project_dir(&self) -> Result<PathBuf, String> {
        match self.positional.as_slice() {
            [] => std::env::current_dir().map_err(|e| e.to_string()),
            [dir] => Ok(PathBuf::from(dir)),
            _ => Err(format!("expected at most one project directory\n\n{USAGE}")),
        }
    }
}

fn cmd_new(args: &[String]) -> Result<(), String> {
    let parsed = parse(args, &[], &["--lang", "--dir"])?;
    let [name] = parsed.positional.as_slice() else {
        return Err(format!("`ackee new` needs a project name\n\n{USAGE}"));
    };
    let language = match parsed.value("--lang").unwrap_or("cpp") {
        "cpp" | "c++" => Language::Cpp,
        "rust" | "rs" => Language::Rust,
        "graph" => Language::Graph,
        other => {
            return Err(format!(
                "unknown language `{other}` (expected `cpp`, `rust` or `graph`)"
            ));
        }
    };
    let parent = parsed
        .value("--dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = templates::create(&parent, name, language, &paths::engine_root()?)?;
    println!(
        "created {} project `{name}` in {}",
        language.display_name(),
        dir.display()
    );
    println!("next:  ackee run {}", dir.display());
    Ok(())
}

fn cmd_build(args: &[String]) -> Result<(), String> {
    let parsed = parse(args, &[], &[])?;
    let project = Project::load(&parsed.project_dir()?)?;
    match builder::build(&project)? {
        Some(module) => println!("built {}", module.display()),
        None => println!(
            "checked {} graph module(s) of {}",
            project.manifest.graphs.len(),
            project.dir.display()
        ),
    }
    Ok(())
}

fn cmd_run(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &["--no-hot-reload", "--mute", "--server"],
        &[
            "--frames",
            "--screenshot",
            "--replay",
            "--record",
            "--report",
            "--profile",
            "--listen",
            "--connect",
        ],
    )?;
    if parsed.has("--server") && parsed.value("--connect").is_some() {
        return Err("--server and --connect can't be used together".into());
    }
    if parsed.value("--listen").is_some() && parsed.value("--connect").is_some() {
        return Err("--listen and --connect can't be used together".into());
    }
    let project = Project::load(&parsed.project_dir()?)?;
    let module = builder::build(&project)?;
    if let Some(module) = &module {
        println!("built {}", module.display());
    }
    if parsed.has("--server") {
        return run_server(&project, module.as_deref(), &parsed);
    }

    let player = paths::player_executable()?;
    let mut command = std::process::Command::new(&player);
    if let Some(module) = &module {
        command.arg("--module").arg(module);
    }
    graph_arguments(&mut command, &project);
    let window = &project.manifest.window;
    command.args(["--title", &project.window_title()]).args([
        "--window-size",
        &format!("{}x{}", window.width, window.height),
    ]);
    if !window.vsync {
        command.arg("--no-vsync");
    }
    if project.manifest.physics.deterministic {
        command.arg("--require-deterministic");
    }
    if !project.manifest.physics.layers.is_empty()
        || project.manifest.net != ackee_project::NetSection::default()
    {
        command.arg("--project").arg(project.manifest_path());
    }
    for option in ["--listen", "--connect"] {
        if let Some(value) = parsed.value(option) {
            command.args([option, value]);
        }
    }
    if let Some(game) = &project.manifest.game {
        command.arg("--scene").arg(project.dir.join(&game.scene));
        if let Some(input) = &game.input {
            command.arg("--input").arg(project.dir.join(input));
        }
    }
    for component in project
        .manifest
        .game
        .is_none()
        .then_some(&project.manifest.demo.components)
        .into_iter()
        .flatten()
    {
        command
            .arg("--component")
            .arg(format!("{}.{component}", project.manifest.project.name));
    }
    if let Some(frames) = parsed.value("--frames") {
        command.args(["--frames", frames]);
    }
    if let Some(screenshot) = parsed.value("--screenshot") {
        command.args(["--screenshot", screenshot]);
    }
    for option in ["--replay", "--record", "--report", "--profile"] {
        if let Some(value) = parsed.value(option) {
            command.args([option, value]);
        }
    }
    if parsed.has("--mute") {
        command.arg("--mute");
    }
    if parsed.has("--no-hot-reload") {
        command.arg("--no-hot-reload");
    } else if module.is_some() {
        println!(
            "hot reload is on: run `ackee build {}` after editing to update the game",
            project.dir.display()
        );
    } else {
        println!("hot reload is on: saved graph changes update the game");
    }
    let status = command
        .status()
        .map_err(|e| format!("failed to start {}: {e}", player.display()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("player exited with {status}"))
    }
}

/// `--graph name=dir` for each of the project's graph modules.
fn graph_arguments(command: &mut std::process::Command, project: &Project) {
    for (name, dir) in project.graph_modules() {
        command
            .arg("--graph")
            .arg(format!("{name}={}", dir.display()));
    }
}

/// `ackee run --server`: the project's scene in the dedicated server.
fn run_server(
    project: &Project,
    module: Option<&std::path::Path>,
    parsed: &Parsed,
) -> Result<(), String> {
    let Some(game) = &project.manifest.game else {
        return Err(format!(
            "`{}` has no [game] scene; only scene-based games run on a server",
            project.manifest_path().display()
        ));
    };
    let server = paths::server_executable()?;
    let mut command = std::process::Command::new(&server);
    if let Some(module) = module {
        command.arg("--module").arg(module);
    }
    graph_arguments(&mut command, project);
    command
        .arg("--scene")
        .arg(project.dir.join(&game.scene))
        .arg("--project")
        .arg(project.manifest_path());
    if let Some(input) = &game.input {
        command.arg("--input").arg(project.dir.join(input));
    }
    for option in ["--listen", "--frames", "--report"] {
        if let Some(value) = parsed.value(option) {
            command.args([option, value]);
        }
    }
    for option in [
        "--screenshot",
        "--replay",
        "--record",
        "--profile",
        "--mute",
    ] {
        if parsed.value(option).is_some() || parsed.has(option) {
            return Err(format!("{option} doesn't apply to --server"));
        }
    }
    let status = command
        .status()
        .map_err(|e| format!("failed to start {}: {e}", server.display()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("server exited with {status}"))
    }
}

fn cmd_bake(args: &[String]) -> Result<(), String> {
    let parsed = parse(args, &[], &["--scene"])?;
    let dir = parsed.project_dir()?;
    let scene = match parsed.value("--scene") {
        Some(scene) => dir.join(scene),
        None => {
            let project = Project::load(&dir)?;
            project.scene_path().ok_or_else(|| {
                format!(
                    "`{}` has no [game] scene; pass --scene",
                    project.manifest_path().display()
                )
            })?
        }
    };
    let started = std::time::Instant::now();
    let baked = ackee_bake::bake_scene_file(&scene)?;
    if baked.is_empty() {
        return Err(format!(
            "`{}` has no light probe volumes; give an entity `light_probes`",
            scene.display()
        ));
    }
    for volume in &baked {
        let [x, y, z] = volume.data.counts;
        println!(
            "baked {}: {x}x{y}x{z} probes -> {}",
            volume.name.as_deref().unwrap_or("light probes"),
            volume.path.display()
        );
    }
    println!("baked in {:.1} s", started.elapsed().as_secs_f32());
    Ok(())
}

fn cmd_cook(args: &[String]) -> Result<(), String> {
    let parsed = parse(args, &[], &["--out"])?;
    let project = Project::load(&parsed.project_dir()?)?;
    let out = match parsed.value("--out") {
        Some(out) => PathBuf::from(out),
        None => package::default_dist(&project).join(package::pack_file_name(&project)),
    };
    let report = package::cook(&project, &out)?;
    println!("cooked {}", package::summary(&report, &out));
    Ok(())
}

fn cmd_package(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &["--static", "--server", "--universal", "--no-optimize"],
        &["--out", "--target", "--sign", "--entitlements"],
    )?;
    if parsed.has("--static") && parsed.has("--server") {
        return Err(
            "--server ships the module as a library for the server to load; it can't be combined with --static"
                .into(),
        );
    }
    let target = match parsed.value("--target") {
        None | Some("native") | Some("host") => PackageTarget::Native,
        Some("macos") | Some("mac") => PackageTarget::Macos,
        Some("web") | Some("wasm") => PackageTarget::Web,
        Some(other) => {
            return Err(format!(
                "unknown package target `{other}` (expected `native`, `macos` or `web`)"
            ));
        }
    };
    for option in ["--universal", "--sign", "--entitlements"] {
        if parsed.has(option) && target != PackageTarget::Macos {
            return Err(format!("{option} only applies to `--target macos`"));
        }
    }
    if parsed.has("--no-optimize") && target != PackageTarget::Web {
        return Err("--no-optimize only applies to `--target web`".into());
    }
    if target == PackageTarget::Web && (parsed.has("--server") || parsed.has("--static")) {
        return Err(
            "a web build always links its module in and has no dedicated server; package it \
             with `--target web` alone"
                .into(),
        );
    }
    if target == PackageTarget::Macos && !cfg!(target_os = "macos") {
        return Err(
            "`--target macos` builds and signs a .app bundle with the Xcode command-line tools; \
             run it on a Mac"
                .into(),
        );
    }
    if parsed.has("--universal") && !parsed.has("--static") {
        return Err(
            "--universal builds the player for both Mac architectures, which needs the player \
             built for this game; add --static"
                .into(),
        );
    }
    let project = Project::load(&parsed.project_dir()?)?;
    let out = match parsed.value("--out") {
        Some(out) => PathBuf::from(out),
        None => package::default_dist(&project).join(web_aware_name(&project, target)),
    };
    let player = if target == PackageTarget::Web {
        // The player is the wasm binary built below; the package needs a placeholder for now.
        package::Player::Stock(paths::player_executable()?)
    } else if parsed.has("--static") {
        // Built for the game, with deterministic physics when the project asks for it.
        if parsed.has("--universal") {
            package::Player::Universal(MACOS_ARCHITECTURES.to_vec())
        } else {
            package::Player::Static
        }
    } else {
        let player = paths::player_executable()?;
        if project.manifest.physics.deterministic {
            require_deterministic_player(&player)?;
        }
        package::Player::Stock(player)
    };
    let packaged = package::package(&project, &player, &out)?;
    println!("packaged {}", packaged.dir.display());
    println!("  {}", package::summary(&packaged.report, &packaged.pack));
    if parsed.has("--server") {
        let server = package::add_server(&project, &packaged, &paths::server_executable()?)?;
        println!("server:  {}", server.display());
    }
    match target {
        PackageTarget::Native => println!("run it:  {}", packaged.executable.display()),
        PackageTarget::Web => {
            web_package::build(
                &project,
                &packaged,
                &web_package::WebOptions {
                    no_optimize: parsed.has("--no-optimize"),
                },
            )?;
            println!("  web build in {}", packaged.dir.display());
            println!(
                "run it:  ackee serve {} --out {}",
                project.dir.display(),
                packaged.dir.display()
            );
        }
        PackageTarget::Macos => {
            let options = macos_app::BundleOptions {
                sign: parsed.value("--sign").map(str::to_owned),
                entitlements: parsed.value("--entitlements").map(PathBuf::from),
            };
            let app = macos_app::bundle(&project, &packaged, &options)?;
            println!("bundled  {}", app.display());
            if options.sign.is_none() {
                println!(
                    "note: unsigned. Sign it with `--sign <identity>` (and notarize it) before \
                     handing it to anyone else, or macOS will refuse to open it."
                );
            }
            println!("run it:  open {}", app.display());
        }
    }
    if cfg!(debug_assertions) && matches!(player, package::Player::Stock(_)) {
        println!(
            "note: this is a debug build of the player; for shipping, build it with \
             `cargo build --release -p ackee_cli -p ackee_player` and package with that `ackee`"
        );
    }
    Ok(())
}

/// What `ackee package` builds for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackageTarget {
    /// A directory holding the player and the game, for the host platform.
    Native,
    /// The same, wrapped in a macOS `.app` bundle.
    Macos,
    /// A page: wasm, its glue, the pack and an index.html.
    Web,
}

/// The default output directory's name, which a web build marks so it doesn't collide with a
/// native one in the same `dist`.
fn web_aware_name(project: &Project, target: PackageTarget) -> String {
    let name = &project.manifest.project.name;
    match target {
        PackageTarget::Web => format!("{name}-web"),
        _ => name.clone(),
    }
}

fn cmd_serve(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &["--no-watch", "--no-optimize"],
        &["--out", "--port", "--host"],
    )?;
    let project = Project::load(&parsed.project_dir()?)?;
    let out = match parsed.value("--out") {
        Some(out) => PathBuf::from(out),
        None => package::default_dist(&project).join(web_aware_name(&project, PackageTarget::Web)),
    };
    let port: u16 = parsed
        .value("--port")
        .unwrap_or("8000")
        .parse()
        .map_err(|_| "--port needs a port number".to_string())?;
    let host = parsed.value("--host").unwrap_or("127.0.0.1");
    let address = format!("{host}:{port}")
        .parse()
        .map_err(|_| format!("`{host}:{port}` is not an address to listen on"))?;

    let options = web_package::WebOptions {
        no_optimize: parsed.has("--no-optimize"),
    };
    let package_web = {
        let project = project.clone();
        let out = out.clone();
        let options = options.clone();
        move || -> Result<(), String> {
            let player = paths::player_executable()?;
            let packaged = package::package(&project, &package::Player::Stock(player), &out)?;
            web_package::build(&project, &packaged, &options)?;
            println!("  {}", package::summary(&packaged.report, &packaged.pack));
            Ok(())
        }
    };
    package_web()?;
    serve::run(&serve::Options {
        dir: out,
        address,
        watch: (!parsed.has("--no-watch")).then(|| project.dir.clone()),
        rebuild: Box::new(package_web),
    })
}

/// The two architectures a universal2 Mac binary holds.
const MACOS_ARCHITECTURES: [&str; 2] = ["aarch64-apple-darwin", "x86_64-apple-darwin"];

/// Fails unless `player` was built with deterministic physics.
fn require_deterministic_player(player: &std::path::Path) -> Result<(), String> {
    let output = std::process::Command::new(player)
        .arg("--build-features")
        .output()
        .map_err(|e| format!("cannot run `{}`: {e}", player.display()))?;
    let features = String::from_utf8_lossy(&output.stdout);
    if features.split_whitespace().any(|f| f == "deterministic") {
        return Ok(());
    }
    Err(format!(
        "this project sets `[physics] deterministic = true`, but `{}` was built without \
         deterministic physics; build it with `cargo build --release -p ackee_player \
         --features deterministic`",
        player.display()
    ))
}

fn cmd_parity(args: &[String]) -> Result<(), String> {
    let parsed = parse(args, &[], &["--samples", "--out"])?;
    let options = parity::Options {
        samples: PathBuf::from(parsed.value("--samples").unwrap_or("samples")),
        out: PathBuf::from(parsed.value("--out").unwrap_or("target/parity")),
        only: parsed.positional.clone(),
    };
    for line in parity::run(&options)? {
        println!("{line}");
    }
    println!("parity: all samples match");
    Ok(())
}

fn cmd_edit(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &["--mute"],
        &[
            "--scene",
            "--screenshot",
            "--size",
            "--select",
            "--play",
            "--frames",
            "--graph",
        ],
    )?;
    let project = Project::load(&parsed.project_dir()?)?;
    let module = builder::build(&project)?;

    let editor = paths::sibling_executable("ackee_editor")?;
    let mut command = std::process::Command::new(&editor);
    command.arg("--project").arg(&project.dir);
    if let Some(module) = &module {
        println!("built {}", module.display());
        command.arg("--module").arg(module);
    }
    for option in [
        "--scene",
        "--screenshot",
        "--size",
        "--select",
        "--play",
        "--frames",
        "--graph",
    ] {
        if let Some(value) = parsed.value(option) {
            command.args([option, value]);
        }
    }
    if parsed.has("--mute") {
        command.arg("--mute");
    }
    let status = command
        .status()
        .map_err(|e| format!("failed to start {}: {e}", editor.display()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("editor exited with {status}"))
    }
}
