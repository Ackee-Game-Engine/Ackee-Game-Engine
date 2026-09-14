//! The `ackee` command-line tool.
//!
//! ```text
//! ackee new <name> [--lang cpp|rust] [--dir <parent>]
//! ackee build [project-dir]
//! ackee run [project-dir] [--frames N] [--screenshot out.png] [--no-hot-reload]
//! ackee edit [project-dir] [--scene level.ron] [--screenshot out.png] [--select Name]
//! ackee bake [project-dir] [--scene level.ron]
//! ackee cook [project-dir] [--out game.ackpak]
//! ackee package [project-dir] [--out dir] [--static]
//! ackee parity [name...] [--samples dir] [--out dir]
//! ```

mod builder;
mod package;
mod parity;
mod paths;
mod static_player;
mod templates;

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
              [--profile trace.json]
        Build, then run the project's scene (or demo cube) in the player. While it
        runs, `ackee build` in another terminal hot-reloads the change.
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
    ackee package [project-dir] [--out dir] [--static]
        Build the module in release mode, cook the assets and assemble a runnable game:
        the player (renamed after the project), the module, the pack and game.toml.
        With --static the module is linked into a player built for the game instead of
        shipped as a library (no hot reload; needed for the web and signed macOS builds).
        Default output: <project>/dist/<name>/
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
        other => {
            return Err(format!(
                "unknown language `{other}` (expected `cpp` or `rust`)"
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
    let module = builder::build(&project)?;
    println!("built {}", module.display());
    Ok(())
}

fn cmd_run(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &["--no-hot-reload", "--mute"],
        &[
            "--frames",
            "--screenshot",
            "--replay",
            "--record",
            "--report",
            "--profile",
        ],
    )?;
    let project = Project::load(&parsed.project_dir()?)?;
    let module = builder::build(&project)?;
    println!("built {}", module.display());

    let player = paths::player_executable()?;
    let mut command = std::process::Command::new(&player);
    command.arg("--module").arg(&module);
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
    if !project.manifest.physics.layers.is_empty() {
        command.arg("--project").arg(project.manifest_path());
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
    } else {
        println!(
            "hot reload is on: run `ackee build {}` after editing to update the game",
            project.dir.display()
        );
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
    let parsed = parse(args, &["--static"], &["--out"])?;
    let project = Project::load(&parsed.project_dir()?)?;
    let out = match parsed.value("--out") {
        Some(out) => PathBuf::from(out),
        None => package::default_dist(&project).join(&project.manifest.project.name),
    };
    let player = if parsed.has("--static") {
        // Built for the game, with deterministic physics when the project asks for it.
        package::Player::Static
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
    println!("run it:  {}", packaged.executable.display());
    if cfg!(debug_assertions) && matches!(player, package::Player::Stock(_)) {
        println!(
            "note: this is a debug build of the player; for shipping, build it with \
             `cargo build --release -p ackee_cli -p ackee_player` and package with that `ackee`"
        );
    }
    Ok(())
}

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
        ],
    )?;
    let project = Project::load(&parsed.project_dir()?)?;
    let module = builder::build(&project)?;
    println!("built {}", module.display());

    let editor = paths::sibling_executable("ackee_editor")?;
    let mut command = std::process::Command::new(&editor);
    command
        .arg("--project")
        .arg(&project.dir)
        .arg("--module")
        .arg(&module);
    for option in [
        "--scene",
        "--screenshot",
        "--size",
        "--select",
        "--play",
        "--frames",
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
