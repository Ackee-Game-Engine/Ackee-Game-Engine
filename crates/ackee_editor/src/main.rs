//! `ackee_editor`: the Ackee Editor. Usually started with `ackee edit <project>`, or from the
//! Ackee Launcher.
//!
//! ```text
//! ackee_editor [--project dir] [--scene level.ron] [--module game.dll]... [--extension tools.dll]... [--input input.ron]
//!              [--no-project] [--mute] [--mcp [--allow list]] [--live-link] [--count-memory] [--frames N]
//!              [--screenshot out.png [--size 1600x900] [--select Name] [--play N] [--device N [--store]]]
//! ```
//!
//! With nothing to open (no `--project`, no `--scene`, no `--screenshot`), the editor starts
//! the Ackee Launcher and exits (Phase 93h): the launcher is where a project is chosen.
//! `--no-project` opens the editor on an empty scene instead, as it did before there was a
//! launcher, and so does a machine with no launcher built.

use std::path::PathBuf;
use std::process::ExitCode;

use ackee_editor::launcher::{self, Start, StartArgs};
use ackee_editor::{EditorApp, ViewCamera};
use ackee_editor_core::EditorOptions;

const USAGE: &str = "usage: ackee_editor [--project dir] [--scene level.ron] [--module game.dll]... [--extension tools.dll]... \
                     [--input input.ron] [--no-project] [--mute] [--mcp [--allow list]] [--live-link] [--count-memory] \
                     [--screenshot out.png [--size WxH] [--frames N] [--select Name] [--play frames] [--device N [--store]] [--graph file.graph.ron]...]";

#[derive(Debug, Default)]
struct Args {
    options: EditorOptions,
    screenshot: Option<PathBuf>,
    size: [u32; 2],
    frames: Option<u32>,
    select: Option<String>,
    play: Option<u32>,
    /// The Game view inside a device's screen (Phase 100A18): an index into the device
    /// preview's list, 0 for the iPhone 14.
    device: Option<usize>,
    /// A store screenshot (Phase 100A26): the game alone at the device's own pixels.
    store: bool,
    /// Graph files to open in graph tabs (for screenshots).
    graphs: Vec<PathBuf>,
    /// Serve the Model Context Protocol on a localhost socket.
    mcp: bool,
    /// What an attached assistant may do.
    allow: Option<String>,
    /// Listen for the Blender add-on's live link this session.
    live_link: bool,
    /// Open an empty scene where there is nothing to open, instead of the launcher.
    no_project: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        size: [1600, 900],
        ..Default::default()
    };
    args.options.audio = true;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .ok_or_else(|| format!("{name} needs a value\n{USAGE}"))
        };
        match arg.as_str() {
            "--project" => args.options.project = Some(value("--project")?.into()),
            "--scene" => args.options.scene = Some(value("--scene")?.into()),
            "--module" => args.options.modules.push(value("--module")?.into()),
            "--extension" => args.options.extensions.push(value("--extension")?.into()),
            "--input" => args.options.input_map = Some(value("--input")?.into()),
            "--no-project" => args.no_project = true,
            "--mute" => args.options.audio = false,
            "--mcp" => args.mcp = true,
            "--live-link" => args.live_link = true,
            // CPU allocations by tag from the first one, project loading included (47b).
            "--count-memory" => ackee_engine::core::memory::set_enabled(true),
            "--allow" => args.allow = Some(value("--allow")?),
            "--screenshot" => args.screenshot = Some(value("--screenshot")?.into()),
            "--size" => {
                let text = value("--size")?;
                let (w, h) = text
                    .split_once('x')
                    .ok_or_else(|| format!("--size expects WIDTHxHEIGHT, got `{text}`"))?;
                args.size = [
                    w.parse().map_err(|_| format!("bad width `{w}`"))?,
                    h.parse().map_err(|_| format!("bad height `{h}`"))?,
                ];
            }
            "--frames" => {
                args.frames = Some(
                    value("--frames")?
                        .parse()
                        .map_err(|_| "--frames needs a number".to_string())?,
                );
            }
            "--select" => args.select = Some(value("--select")?),
            "--graph" => args.graphs.push(value("--graph")?.into()),
            "--play" => {
                args.play = Some(
                    value("--play")?
                        .parse()
                        .map_err(|_| "--play needs a number of frames".to_string())?,
                );
            }
            "--device" => {
                let count =
                    ackee_editor_core::device_preview::DevicePreview::screen_names().count();
                let index: usize = value("--device")?
                    .parse()
                    .map_err(|_| "--device needs a number".to_string())?;
                if index >= count {
                    return Err(format!("--device takes 0 to {}", count - 1));
                }
                args.device = Some(index);
            }
            "--store" => args.store = true,
            "--help" | "-h" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument `{other}`\n{USAGE}")),
        }
    }
    if args.store && (args.device.is_none() || args.play.is_none()) {
        return Err(
            "--store is a store screenshot of the game playing: it needs --device and --play"
                .into(),
        );
    }
    Ok(args)
}

fn run() -> Result<(), String> {
    let log = ackee_engine::core::log::init_with_capture(2000)
        .unwrap_or_else(|| ackee_engine::core::log::LogBuffer::new(2000));
    let mut args = parse_args()?;
    // With nothing to open, the launcher is where a project is chosen: start it and leave.
    let asked = StartArgs {
        project: args.options.project.is_some(),
        scene: args.options.scene.is_some(),
        screenshot: args.screenshot.is_some(),
        no_project: args.no_project,
    };
    match launcher::decide(asked, launcher::launcher_program()) {
        Start::Editor => {}
        Start::Launcher(program) => return launcher::start_launcher(&program),
        Start::EditorWithoutLauncher => ackee_engine::core::log::info!(
            "no project was named and there is no launcher to choose one in (`ackee_launcher` \
             beside the editor, or the one {} names): opening an empty scene",
            launcher::LAUNCHER_ENV
        ),
    }
    ackee_engine::core::profile::name_thread("main");
    // The pool is sized before anything can touch it; a bad setting is a warning, not a
    // reason to refuse to open the editor.
    if let Some(dir) = &args.options.project
        && let Ok(project) = ackee_project::Project::load(dir)
        && let Some(threads) = project.manifest.engine.threads
        && let Err(error) = ackee_engine::core::tasks::configure(threads)
    {
        eprintln!("warning: {error}");
    }
    let Some(path) = args.screenshot.take() else {
        // `--mcp` asks for the socket; `--allow` replaces what the project's `[mcp]`
        // section says, and leaving it out keeps that.
        let mcp = args
            .mcp
            .then(|| {
                args.allow
                    .as_deref()
                    .map(ackee_mcp::desc::parse_allowed)
                    .transpose()
            })
            .transpose()?;
        return ackee_editor::run_with_launch(
            args.options,
            log,
            args.frames.map(u64::from),
            ackee_editor::Launch {
                mcp,
                live_link: args.live_link,
            },
        );
    };

    args.options.audio = false;
    let select = args.select.clone();
    let play = args.play;
    let device = args.device;
    let store = args.store;
    let graphs = args.graphs.clone();
    let image = ackee_editor::screenshot(
        args.options,
        args.size,
        args.frames.unwrap_or(4) + play.unwrap_or(0),
        log,
        |app: &mut EditorApp| {
            if let Some(name) = &select {
                let entity = app
                    .editor
                    .hierarchy()
                    .into_iter()
                    .find(|row| &row.label == name)
                    .map(|row| row.entity);
                if entity.is_none() {
                    eprintln!("warning: no entity named `{name}` to select");
                }
                app.editor.select(entity);
                app.editor.frame_selection();
                app.editor.camera.distance *= 2.5;
            }
            if play.is_some() {
                app.toggle_play();
                app.ui.view = ViewCamera::Game;
            }
            if let Some(screen) = device {
                app.ui.device_preview = Some(ackee_editor_core::device_preview::DevicePreview {
                    screen,
                    ..Default::default()
                });
                app.ui.device_pixels = store;
                app.ui.view = ViewCamera::Game;
            }
            for graph in &graphs {
                app.open_graph(graph);
            }
        },
    )?;
    image
        .save_png(&path)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    println!("saved {}", path.display());
    Ok(())
}

/// Counts allocations by tag for the Profiler's Memory view (Phase 47b).
#[global_allocator]
static ALLOCATOR: ackee_engine::core::memory::TrackingAllocator =
    ackee_engine::core::memory::TrackingAllocator;

fn main() -> ExitCode {
    // Asked by `ackee doctor`, which checks that the engine's programs were built together.
    if matches!(std::env::args().nth(1).as_deref(), Some("--version" | "-V")) {
        println!("ackee_editor {}", ackee_project::ENGINE_VERSION);
        return ExitCode::SUCCESS;
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
