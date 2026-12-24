//! Standalone player: loads gameplay modules and runs a scene.
//!
//! ```text
//! ackee_player --module demo_rust.dll --scene samples/demo_assets/level.ron
//!              [--graph name=dir]...   (graph modules, loaded after the modules)
//!              [--input input.ron] [--replay replay.ron] [--record replay.ron]
//!              [--report report.json] [--save-dir dir]
//!              [--frames N] [--screenshot out.png | --simulate] [--no-hot-reload] [--mute]
//!              [--title T] [--window-size WxH] [--no-vsync] [--hdr] [--profile trace.json]
//!              [--frame-generation | --frame-generation-mode off|2x|3x|4x|5x|6x|dynamic |
//!               --no-frame-generation]   (the window only)
//!              [--backend auto|vulkan|dx12]   (the window only: its GPU backend)
//!              [--window-mode windowed|borderless_window|borderless_fullscreen|fullscreen]
//!              [--monitor N]          (the window only: how it covers the screen, and where)
//!              [--splash background=#rrggbb,track=#rrggbb,fill=#rrggbb,progress_end=N,image=PATH]
//!                                      (the window only: shown while the renderer builds)
//!              [--window-icon icon.ico|icon.png]   (the window only, where the executable
//!                                      has no icon of its own)
//!              [--frame-rate-limit FPS]   (the window only: rendered frames a second, 0 for none)
//!              [--dynamic-resolution BUDGET_MS[,MIN,MAX] | --no-dynamic-resolution]
//!                                      (the window only, and not while replaying)
//!              [--pipelined-rendering | --no-pipelined-rendering]
//!                                      (the window only: draw on a render thread; on by default)
//!              [--low-latency off|on|boost]
//!                                      (the window only: NVIDIA Reflex where the GPU has it)
//!              [--render-pipeline forward|deferred]   (`[render] pipeline`, ADR 0069)
//!              [--threads N]           (engine worker threads; 1 runs single-threaded)
//!              [--headless-size WxH] [--frame-times WARMUP]   (with --screenshot)
//!              [--pack game.ackpak]    (scene and input are names inside the pack)
//!              [--project ackee.toml]  (project settings: collision layers, worker threads,
//!                                       the DLSS project id)
//!              [--physics-debug]       (draw collider shapes and joints; F3 toggles)
//!              [--connect host:port]   (join a server started with ackee_server or --listen)
//!              [--listen addr:port]    (host the game: a listen server with a local player)
//!              [--token TOKEN]         (with --connect: the connect token a backend or the
//!                                       host gave; otherwise Steam's auth ticket, if any)
//!              [--token-key FILE]...   (with --listen: also take tokens signed with this key)
//!              [--audience N]          (with --listen: the server's name in tokens, in hex)
//!              [--insecure]            (with --listen: let anyone join, for a LAN; logged)
//!              [--locale TAG | -language STEAM_NAME]   (the string tables' locale; Steam
//!                                       passes `-language <name>` when the player chose one)
//!
//! ackee_player --module spinner_cpp.dll --component Spinner      (no scene: demo cube)
//!
//! ackee_player [--game game.toml] [options]    (a packaged game; with no arguments the player
//!                                               reads `game.toml` next to its executable)
//!
//! ackee_player --build-features                 (prints the cargo features it was built with)
//! ```
//!
//! `--require-deterministic` refuses to run unless the player was built with deterministic
//! physics; `ackee run` passes it for projects that ask for determinism.
//!
//! The player is also a library: `ackee package --static` generates a small executable that
//! calls [`main_with`] with the gameplay modules linked into it.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ackee_engine::platform::DynamicResolutionConfig;
use ackee_engine::prelude::*;
use ackee_engine::vfs;
use ackee_project::game_file::GameFile;
use ackee_project::user_dirs::{user_cache_dir, user_save_dir};

pub use ackee_engine::script_host::ffi;

/// A gameplay module linked into the executable instead of loaded from a library.
#[derive(Debug, Clone, Copy)]
pub struct StaticModule {
    /// The name the module reports (`blaster_rust`).
    pub name: &'static str,
    /// Its entry point: `blaster_rust::ackee_module_init` for Rust modules built with the SDK's
    /// `static-link` feature, `ackee_module_init_blaster_cpp` for C++ modules built with
    /// `ackee_add_module(... STATIC)`.
    pub init: ffi::AckeeModuleInitFn,
}

const USAGE: &str = "usage: ackee_player --module <path>... [--graph name=dir]... [--scene level.ron [--input input.ron]] [--pack game.ackpak] \
                     [--component <Type|module.Type>]... [--replay r.ron] [--record r.ron] [--report r.json] [--record-pipelines] \
                     [--save-dir dir] [--frames N] [--screenshot out.png | --simulate] [--no-hot-reload] [--mute] \
                     [--title T] [--window-size WxH] [--no-vsync] [--frame-rate-limit FPS] [--hdr] [--frame-generation | --no-frame-generation] [--dynamic-resolution BUDGET_MS[,MIN,MAX] | --no-dynamic-resolution] [--pipelined-rendering | --no-pipelined-rendering] [--low-latency off|on|boost] [--keep-open-on-escape] [--backend auto|vulkan|dx12] [--window-mode MODE] [--monitor N] [--splash KEY=VALUE,...] [--window-icon FILE] [--profile trace.json] [--profile-port PORT [--profile-wait]] [--trace run.ackt] [--anim-trace run.animtrace] [--cvar name=value]... [--cvar-profile NAME] [--console-replay lines.txt] [--console-record lines.txt] [--project ackee.toml] [--physics-debug] [--threads N] [--crash-test panic|native|stack-overflow] [--crash-dsn DSN] [--telemetry-endpoint URL] [--game-asks-consent] [--locale TAG | -language STEAM_NAME]
                     [--headless-size WxH] [--frame-times WARMUP] [--perf-report report.json]   (with --screenshot)
                     [--capture dir [--capture-samples N] [--capture-exr half|float] [--capture-passes depth,normals,motion,id]
                      [--capture-burn-in TITLE] [--capture-fps FPS] [--capture-from FRAME]]   (ackee render)
                     [--record-take take.sequence.ron [--take-targets A,B/C]]   (the take recorder)
                     [--connect host:port [--token TOKEN] | --listen addr:port [--token-key FILE]... [--audience HEX] [--insecure]]
       ackee_player [--game game.toml] [options]   (packaged game; default: game.toml next to the player)";

#[derive(Debug, Default)]
struct Args {
    /// The packaged game's name from `game.toml`; a loose run has none.
    game_name: Option<String>,
    /// Started from a packaged game's `game.toml`.
    packaged: bool,
    /// `--crash-dsn`: where crash reports are sent, with the player's consent (Phase 29c).
    crash_dsn: Option<String>,
    /// `--build-id`, or `game.toml`'s `build_id`: stamped into crash reports (Phase 69d).
    build_id: Option<String>,
    /// `--telemetry-endpoint`: where opt-in telemetry is sent (Phase 29d).
    telemetry_endpoint: Option<String>,
    /// `--game-asks-consent`: the game asks for consent in its own screens, so the engine's
    /// first-launch prompt stays away (Phase 29e).
    game_asks_consent: bool,
    /// `[game] save_version`, written into every save slot.
    save_version: u32,
    /// `[audio] stream_over_kb`.
    stream_over_kb: Option<u32>,
    /// `[audio]`'s buses, ducking, snapshots and master dynamics (Phase 40a).
    audio_mix: ackee_project::AudioSection,
    /// `[texture_groups]`: material textures' sizes and priorities per preset (Phase 75c).
    texture_groups: ackee_project::texture_groups::TextureGroupsSection,
    /// `[graphics]`: the switches the project lays over every scene.
    graphics: ackee_project::graphics::GraphicsSection,
    /// `--crash-test panic|native|stack-overflow`: crash on purpose once the crash reporter is
    /// set up, to check that a game's reports arrive.
    crash_test: Option<String>,
    modules: Vec<PathBuf>,
    /// Graph modules by name, with their directories.
    graphs: Vec<(String, PathBuf)>,
    components: Vec<String>,
    frames: Option<u64>,
    screenshot: Option<PathBuf>,
    /// Where an offline capture writes its frames, one PNG each.
    capture: Option<PathBuf>,
    /// Sub-frames accumulated into each captured frame.
    capture_samples: Option<u32>,
    /// The movie render (Phase 81c): EXR frames beside the PNGs, at this precision.
    capture_exr: Option<ackee_engine::movie::ExrPrecision>,
    /// The passes read beside each captured frame.
    capture_passes: ackee_engine::render::CapturePassSet,
    /// Burn-ins on the captured PNGs, under this title.
    capture_burn_in: Option<String>,
    /// Frames a second a capture steps by (default 60).
    capture_fps: Option<f32>,
    /// The first captured frame written (a shot's start); earlier ones are drawn, not kept.
    capture_from: u64,
    /// The take recorder (Phase 81d): the sequence file the run is recorded into.
    record_take: Option<PathBuf>,
    /// The entities it records, by path; every named top-level entity without it.
    take_targets: Option<Vec<String>>,
    hot_reload: bool,
    scene: Option<PathBuf>,
    input: Option<PathBuf>,
    replay: Option<PathBuf>,
    /// A sequence started on the first tick, as `ackee render --sequence` plays one.
    sequence: Option<String>,
    record: Option<PathBuf>,
    report: Option<PathBuf>,
    /// `--record-pipelines`: add the pipelines frames built on demand to the level's list
    /// (`<scene>.pipelines.ron`), which later runs build at load (Phase 100A13).
    record_pipelines: bool,
    save_dir: Option<PathBuf>,
    /// `game.toml`'s `[platform] steam_app_id` (Phase 44b).
    steam_app_id: Option<u32>,
    /// `game.toml`'s `[platform.icloud]`.
    icloud: Option<ackee_project::IcloudSection>,
    simulate: bool,
    mute: bool,
    title: Option<String>,
    window_size: Option<(u32, u32)>,
    /// The offscreen size a `--screenshot` run renders at (default 1280 x 720).
    headless_size: Option<(u32, u32)>,
    /// Time every headless frame, leaving this many warm-up frames out of the summary.
    frame_times: Option<u64>,
    vsync: bool,
    /// `--frame-rate-limit`: frames a second the window starts held to (0, the default, for
    /// none). The game can change it with `frame_rate_limit` by name.
    frame_rate_limit: f32,
    /// `[window] hdr` from the project, or `--hdr` on the command line.
    hdr: bool,
    /// `--frame-generation` or `--no-frame-generation`; otherwise `game.toml`'s `[window]
    /// frame_generation`, and off without one.
    frame_generation: Option<ackee_engine::platform::FrameGeneration>,
    /// `--dynamic-resolution` (with its budget and bounds) or `--no-dynamic-resolution` (as
    /// `Some(None)`); otherwise `game.toml`'s `[window] dynamic_resolution`, and off without
    /// one.
    dynamic_resolution: Option<Option<DynamicResolutionConfig>>,
    /// `--pipelined-rendering` or `--no-pipelined-rendering`; otherwise `game.toml`'s `[window]
    /// pipelined_rendering`, and on without one (Phase 23).
    pipelined_rendering: Option<bool>,
    /// `--low-latency`; otherwise `game.toml`'s `[window] low_latency`, and off without one.
    /// The game can change it with `low_latency` by name.
    low_latency: Option<ackee_engine::platform::LowLatency>,
    /// `--render-pipeline`; otherwise `game.toml`'s `[render] pipeline`, and forward without
    /// one (ADR 0069).
    render_pipeline: Option<String>,
    /// `--backend`; otherwise `game.toml`'s `[window] backend`, and `auto` without one. A
    /// player's choice saved from the game's options overrides either (Phase 28c).
    backend: Option<ackee_engine::render::backend::BackendChoice>,
    /// `--window-mode`; otherwise `game.toml`'s `[window] mode`, and windowed without one
    /// (ABI 1.20).
    window_mode: Option<ackee_engine::platform::WindowMode>,
    /// `--monitor`; otherwise `game.toml`'s `[window] monitor`, and the platform's choice
    /// without one.
    monitor: Option<u32>,
    /// `--splash`; otherwise `game.toml`'s `[window.splash]`, its image a pack name inside a
    /// pack. Shown while the renderer builds.
    splash: Option<ackee_project::SplashSection>,
    /// `--window-icon`: an `.ico` or an image, the window's icon where the executable has
    /// none of its own (`ackee run` passes `[package] icon`).
    window_icon: Option<PathBuf>,
    close_on_escape: bool,
    profile: Option<PathBuf>,
    /// Serve the profiler's stream on this localhost port (Phase 47d).
    profile_port: Option<u16>,
    /// `--live-link <port>` (Phase 100A21): files saved on the developer's machine are sent to the
    /// running game, and it answers the editor's live tools.
    live_link: Option<u16>,
    /// Wait for the profiler to attach before the first frame.
    profile_wait: bool,
    pack: Option<PathBuf>,
    /// Packs mounted over `pack`, in order (Phase 44a).
    layers: Vec<PathBuf>,
    game: Option<PathBuf>,
    require_deterministic: bool,
    /// Start with physics debug drawing on (F3 toggles it either way).
    physics_debug: bool,
    build_features: bool,
    /// Modules `game.toml` expects linked into this executable.
    linked: Vec<String>,
    /// Worker threads for the engine pool, from `--threads` or `[engine] threads`.
    threads: Option<usize>,
    /// From `--project` or `game.toml`.
    physics_layers: ackee_project::PhysicsLayersSection,
    /// From `--project` (`[net]` in `ackee.toml`) or `game.toml`.
    net: ackee_engine::net::NetConfig,
    /// Whether `net` came from `--project`.
    net_given: bool,
    /// The id the game gives NVIDIA's driver for DLSS: `[project] dlss_project_id` from
    /// `--project`, or `game.toml`'s `dlss_project_id`.
    dlss_project_id: Option<String>,
    /// Join this server.
    connect: Option<String>,
    /// Host a listen server here.
    listen: Option<std::net::SocketAddr>,
    /// `--token`: the connect token to join with (Phase 69c).
    token: Option<String>,
    /// `--token-key`: backends' keys whose tokens a listen server takes.
    token_keys: Vec<PathBuf>,
    /// `--audience`: what a listen server is called in tokens.
    audience: Option<u64>,
    /// `--insecure`: a listen server that lets anyone in.
    insecure: bool,
    /// The project's `[ui]` (from `--project`, or `game.toml`'s): its fallback fonts.
    ui: Option<ackee_project::UiSection>,
    /// The project's `[debug]` (from `--project`, or `game.toml`'s): gameplay's debug lines and
    /// the performance overlay's key.
    debug: Option<ackee_project::DebugSection>,
    /// A shipped game's own `[debug]`, from the `game.toml` it started from or the one beside
    /// the player. `--project` can't change it, so its `profile_stream` switch is the only one
    /// a shipped build obeys (Phase 47d).
    shipped_debug: Option<ackee_project::DebugSection>,
    /// `--cvar name=value`, in order (Phase 85b).
    cvars: Vec<String>,
    /// `--cvar-profile`: the `[cvars]` profile to apply.
    cvar_profile: Option<String>,
    /// The project's `[cvars]` (from `--project`, or `game.toml`'s).
    cvars_section: Option<ackee_project::CvarsSection>,
    /// `--trace`: record a trace for the whole run and save it here (Phase 85a).
    trace: Option<PathBuf>,
    /// `--perf-report`: a performance run's report (Phase 85d), with `--screenshot`.
    perf_report: Option<PathBuf>,
    /// `--console-replay`: console lines to run on their frames (Phase 85c).
    console_replay: Option<PathBuf>,
    /// `--console-record`: where the console's lines are written at the end.
    console_record: Option<PathBuf>,
    /// `--anim-trace`: the animation debugger's record of the run, written at the end (Phase
    /// 80e), for the editor's Animation panel to scrub.
    anim_trace: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        hot_reload: true,
        vsync: true,
        hdr: false,
        close_on_escape: true,
        ..Default::default()
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--module" => args.modules.push(value("--module")?.into()),
            "--graph" => args
                .graphs
                .push(ackee_project::game_file::parse_graph_argument(&value(
                    "--graph",
                )?)?),
            "--component" => args.components.push(value("--component")?),
            "--frames" => {
                args.frames = Some(
                    value("--frames")?
                        .parse()
                        .map_err(|_| "--frames needs a number".to_string())?,
                );
            }
            "--screenshot" => args.screenshot = Some(value("--screenshot")?.into()),
            "--capture" => args.capture = Some(value("--capture")?.into()),
            "--capture-samples" => {
                let value = value("--capture-samples")?;
                args.capture_samples = Some(
                    value
                        .parse()
                        .map_err(|_| format!("--capture-samples wants a number, not `{value}`"))?,
                );
            }
            "--capture-exr" => {
                let value = value("--capture-exr")?;
                args.capture_exr = Some(
                    ackee_engine::movie::ExrPrecision::named(&value)
                        .ok_or_else(|| format!("--capture-exr is half or float, not `{value}`"))?,
                );
            }
            "--capture-passes" => {
                args.capture_passes =
                    ackee_engine::movie::parse_passes(&value("--capture-passes")?)?;
            }
            "--capture-burn-in" => args.capture_burn_in = Some(value("--capture-burn-in")?),
            "--capture-fps" => {
                let value = value("--capture-fps")?;
                args.capture_fps = Some(
                    value
                        .parse()
                        .ok()
                        .filter(|fps: &f32| fps.is_finite() && *fps > 0.0)
                        .ok_or_else(|| format!("--capture-fps wants a rate, not `{value}`"))?,
                );
            }
            "--capture-from" => {
                let value = value("--capture-from")?;
                args.capture_from = value
                    .parse()
                    .map_err(|_| format!("--capture-from wants a frame, not `{value}`"))?;
            }
            "--record-take" => args.record_take = Some(value("--record-take")?.into()),
            "--take-targets" => {
                args.take_targets = Some(
                    value("--take-targets")?
                        .split(',')
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .map(str::to_owned)
                        .collect(),
                );
            }
            "--no-hot-reload" => args.hot_reload = false,
            "--scene" => args.scene = Some(value("--scene")?.into()),
            "--input" => args.input = Some(value("--input")?.into()),
            "--replay" => args.replay = Some(value("--replay")?.into()),
            "--sequence" => args.sequence = Some(value("--sequence")?),
            "--record" => args.record = Some(value("--record")?.into()),
            "--report" => args.report = Some(value("--report")?.into()),
            "--record-pipelines" => args.record_pipelines = true,
            "--save-dir" => args.save_dir = Some(value("--save-dir")?.into()),
            "--simulate" => args.simulate = true,
            "--crash-test" => args.crash_test = Some(value("--crash-test")?),
            "--crash-dsn" => args.crash_dsn = Some(value("--crash-dsn")?),
            "--build-id" => args.build_id = Some(value("--build-id")?),
            "--game-asks-consent" => args.game_asks_consent = true,
            "--telemetry-endpoint" => {
                args.telemetry_endpoint = Some(value("--telemetry-endpoint")?);
            }
            "--mute" => args.mute = true,
            "--title" => args.title = Some(value("--title")?),
            "--window-size" => {
                let text = value("--window-size")?;
                args.window_size = parse_size(&text);
                if args.window_size.is_none() {
                    return Err(format!("--window-size expects WIDTHxHEIGHT, got `{text}`"));
                }
            }
            "--headless-size" => {
                let text = value("--headless-size")?;
                args.headless_size = parse_size(&text);
                if args.headless_size.is_none() {
                    return Err(format!(
                        "--headless-size expects WIDTHxHEIGHT, got `{text}`"
                    ));
                }
            }
            "--frame-times" => {
                args.frame_times =
                    Some(value("--frame-times")?.parse().map_err(|_| {
                        "--frame-times needs a number of warm-up frames".to_string()
                    })?);
            }
            "--threads" => {
                args.threads = Some(
                    value("--threads")?
                        .parse()
                        .map_err(|_| "--threads needs a number".to_string())?,
                );
            }
            "--no-vsync" => args.vsync = false,
            "--frame-rate-limit" => {
                let text = value("--frame-rate-limit")?;
                args.frame_rate_limit = parse_frame_rate_limit(&text)?;
            }
            "--hdr" => args.hdr = true,
            "--frame-generation" => {
                args.frame_generation = Some(ackee_engine::platform::FrameGeneration::Times(2));
            }
            "--no-frame-generation" => {
                args.frame_generation = Some(ackee_engine::platform::FrameGeneration::Off);
            }
            "--frame-generation-mode" => {
                let text = value("--frame-generation-mode")?;
                args.frame_generation = Some(
                    ackee_engine::platform::FrameGeneration::parse(&text).ok_or_else(|| {
                        format!(
                            "--frame-generation-mode expects off, 2x to 6x or dynamic, got `{text}`"
                        )
                    })?,
                );
            }
            "--dynamic-resolution" => {
                args.dynamic_resolution = Some(Some(parse_dynamic_resolution(&value(
                    "--dynamic-resolution",
                )?)?));
            }
            "--no-dynamic-resolution" => args.dynamic_resolution = Some(None),
            "--pipelined-rendering" => args.pipelined_rendering = Some(true),
            "--no-pipelined-rendering" => args.pipelined_rendering = Some(false),
            "--low-latency" => {
                let text = value("--low-latency")?;
                args.low_latency = Some(
                    ackee_engine::platform::LowLatency::parse(&text).ok_or_else(|| {
                        format!("--low-latency expects off, on or boost, got `{text}`")
                    })?,
                );
            }
            "--render-pipeline" => {
                let name = value("--render-pipeline")?;
                if ackee_engine::render::RenderPipeline::named(&name).is_none() {
                    return Err(format!(
                        "--render-pipeline is `forward` or `deferred`, not `{name}`"
                    ));
                }
                args.render_pipeline = Some(name);
            }
            "--backend" => {
                let text = value("--backend")?;
                args.backend = Some(
                    ackee_engine::render::backend::BackendChoice::parse(&text).ok_or_else(
                        || format!("--backend expects auto, vulkan or dx12, got `{text}`"),
                    )?,
                );
            }
            "--window-mode" => {
                let text = value("--window-mode")?;
                args.window_mode = Some(
                    ackee_engine::platform::WindowMode::parse(&text).ok_or_else(|| {
                        format!(
                            "--window-mode expects windowed, borderless_window, \
                             borderless_fullscreen or fullscreen, got `{text}`"
                        )
                    })?,
                );
            }
            "--monitor" => {
                let text = value("--monitor")?;
                args.monitor = Some(text.parse().map_err(|_| {
                    format!("--monitor expects a monitor's number from 0, got `{text}`")
                })?);
            }
            "--splash" => {
                args.splash = Some(ackee_project::SplashSection::from_arg(&value("--splash")?)?);
            }
            "--window-icon" => args.window_icon = Some(value("--window-icon")?.into()),
            // A game with a pause menu of its own wants the key.
            "--keep-open-on-escape" => args.close_on_escape = false,
            "--physics-debug" => args.physics_debug = true,
            "--profile" => args.profile = Some(value("--profile")?.into()),
            "--cvar" => args.cvars.push(value("--cvar")?),
            "--cvar-profile" => args.cvar_profile = Some(value("--cvar-profile")?),
            "--trace" => args.trace = Some(value("--trace")?.into()),
            "--anim-trace" => args.anim_trace = Some(value("--anim-trace")?.into()),
            "--perf-report" => args.perf_report = Some(value("--perf-report")?.into()),
            "--console-replay" => args.console_replay = Some(value("--console-replay")?.into()),
            "--console-record" => args.console_record = Some(value("--console-record")?.into()),
            "--profile-wait" => args.profile_wait = true,
            "--profile-port" => {
                let port = value("--profile-port")?;
                args.profile_port = Some(
                    port.parse()
                        .map_err(|_| format!("--profile-port: `{port}` is not a port"))?,
                );
            }
            "--live-link" => {
                let port = value("--live-link")?;
                args.live_link = Some(
                    port.parse()
                        .map_err(|_| format!("--live-link: `{port}` is not a port"))?,
                );
            }
            "--pack" => args.pack = Some(value("--pack")?.into()),
            "--game" => args.game = Some(value("--game")?.into()),
            "--project" => {
                let path = value("--project")?;
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("cannot read `{path}`: {e}"))?;
                let manifest = ackee_project::Manifest::parse(&text)
                    .map_err(|e| format!("invalid `{path}`: {e}"))?;
                args.physics_layers = manifest.physics.layers;
                args.net = net_config(&manifest.net);
                args.net_given = true;
                args.dlss_project_id = manifest.project.dlss_project_id;
                if args.threads.is_none() {
                    args.threads = manifest.engine.threads;
                }
                args.ui = Some(manifest.ui);
                args.debug = Some(manifest.debug);
                args.save_version = manifest.game.as_ref().map_or(0, |g| g.save_version);
                args.stream_over_kb = manifest.audio.stream_over_kb;
                args.audio_mix = manifest.audio.clone();
                args.texture_groups = manifest.texture_groups.clone();
                args.graphics = manifest.graphics.clone();
                args.cvars_section = Some(manifest.cvars);
            }
            "--connect" => args.connect = Some(value("--connect")?),
            "--listen" => {
                let text = value("--listen")?;
                args.listen = Some(text.parse().map_err(|_| {
                    format!("--listen expects an address like 0.0.0.0:7777, got `{text}`")
                })?);
            }
            "--token" => args.token = Some(value("--token")?),
            "--token-key" => args.token_keys.push(PathBuf::from(value("--token-key")?)),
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
            "--require-deterministic" => args.require_deterministic = true,
            "--build-features" => args.build_features = true,
            // The locale the string tables use: a tag, or the language name Steam passes
            // (`-language german`). The strings read them from the command line themselves
            // (`ackee_engine::strings::install`); here they only have to be let through.
            "--locale" => {
                value("--locale")?;
            }
            "-language" | "--language" => {
                let name = value(&arg)?;
                if ackee_engine::scene::strings::steam_locale(&name).is_none() {
                    eprintln!("warning: `{arg} {name}` is not a language Steam names; ignored");
                }
            }
            "--help" | "-h" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument `{other}`\n{USAGE}")),
        }
    }
    Ok(args)
}

/// The runtime's network settings from a project's `[net]` section.
fn net_config(section: &ackee_project::NetSection) -> ackee_engine::net::NetConfig {
    ackee_engine::net::NetConfig {
        tick_rate: section.tick_rate,
        snapshot_rate: section.snapshot_rate,
        port: section.port,
        max_clients: section.max_clients,
        rejoin_grace: std::time::Duration::from_secs(u64::from(section.rejoin_grace)),
        voice_chat: section.voice_chat,
        host_migration: section.host_migration,
    }
}

/// The cargo features that change how games run.
fn build_features() -> Vec<&'static str> {
    let mut features = Vec::new();
    if ackee_engine::physics::DETERMINISTIC {
        features.push("deterministic");
    }
    features
}

/// The game file to use: `--game`, or `game.toml` beside the player (or in its `.app`'s
/// `Contents/Resources`) when no modules are given.
fn game_file_path(args: &Args) -> Option<PathBuf> {
    if let Some(path) = &args.game {
        return Some(path.clone());
    }
    if !args.modules.is_empty() || !args.graphs.is_empty() {
        return None;
    }
    ackee_project::game_file::packaged_game_file(&std::env::current_exe().ok()?)
}

/// The `[debug]` of a `game.toml` beside the player, read even when `--module` or `--graph`
/// skipped it: a player with one beside it is a shipped game's, however it was started, and must
/// not serve its profiler on the command line's say-so (Phase 47d).
fn shipped_beside() -> Result<Option<ackee_project::DebugSection>, String> {
    let Some(beside) = std::env::current_exe()
        .ok()
        .and_then(|exe| ackee_project::game_file::packaged_game_file(&exe))
    else {
        return Ok(None);
    };
    GameFile::load(&beside).map(|config| Some(config.debug))
}

/// Fills in everything the command line didn't set from a packaged game's `game.toml`.
fn apply_game_file(args: &mut Args, path: &Path) -> Result<(), String> {
    let config = GameFile::load(path)?;
    let base = path.parent().unwrap_or(Path::new("."));
    args.game_name = Some(config.game.name.clone());
    args.packaged = true;
    if args.crash_dsn.is_none() {
        args.crash_dsn.clone_from(&config.game.crash_dsn);
    }
    if args.build_id.is_none() {
        args.build_id.clone_from(&config.game.build_id);
    }
    if args.telemetry_endpoint.is_none() {
        args.telemetry_endpoint
            .clone_from(&config.game.telemetry_endpoint);
    }
    args.game_asks_consent |= config.game.game_asks_consent;
    args.save_version = config.game.save_version;
    args.stream_over_kb = config.game.stream_over_kb;
    args.audio_mix = config.game.audio.clone();
    args.texture_groups = config.texture_groups.clone();
    if args.graphics.is_empty() {
        args.graphics = config.graphics.clone();
    }
    if args.ui.is_none() {
        args.ui = Some(config.ui.clone());
    }
    if args.debug.is_none() {
        args.debug = Some(config.debug.clone());
    }
    args.shipped_debug = Some(config.debug.clone());
    if args.cvars_section.is_none() {
        args.cvars_section = Some(config.cvars.clone());
    }
    args.linked.clone_from(&config.game.linked);
    if args.physics_layers.is_empty() {
        args.physics_layers = config.physics.layers.clone();
    }
    if !args.net_given {
        args.net = net_config(&config.net);
    }
    if args.dlss_project_id.is_none() {
        args.dlss_project_id
            .clone_from(&config.game.dlss_project_id);
    }
    if args.modules.is_empty() && args.graphs.is_empty() {
        args.modules = config.game.modules.iter().map(|m| base.join(m)).collect();
        args.graphs = graph_modules(&config, base);
    }
    if args.pack.is_none() {
        // In layers (Phase 44a): the game's packs, its DLC and the player's mods.
        let mods = ackee_project::layers::user_mods_dir(&config.game.name);
        let mut layers =
            ackee_project::layers::content_layers(base, &config.game, mods.as_deref())?;
        if ackee_project::layers::added_packs_are_data_only() {
            // App Store rule 2.5.2 (Phase 100A7): DLC and mods on iOS bring no code.
            ackee_project::layers::refuse_added_code(&mut layers, |path| {
                vfs::Pack::open(path)
                    .map(|pack| pack.entries().map(|entry| entry.name.clone()).collect())
                    .map_err(|e| e.to_string())
            });
        }
        for warning in &layers.warnings {
            eprintln!("warning: {warning}");
        }
        let mut packs = layers.layers.into_iter().map(|layer| layer.path);
        args.pack = packs.next();
        args.layers = packs.collect();
    }
    // Inside a pack, scene and input are pack names; otherwise files beside `game.toml`.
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
    args.title.get_or_insert_with(|| config.title().to_owned());
    args.window_size
        .get_or_insert((config.window.width, config.window.height));
    args.vsync &= config.window.vsync;
    args.hdr = config.window.hdr;
    if args.frame_generation.is_none() {
        args.frame_generation =
            ackee_engine::platform::FrameGeneration::parse(config.window.frame_generation.name());
    }
    args.pipelined_rendering
        .get_or_insert(config.window.pipelined_rendering);
    if args.low_latency.is_none() {
        args.low_latency =
            ackee_engine::platform::LowLatency::parse(config.window.low_latency.name());
    }
    if args.render_pipeline.is_none() && !config.render.pipeline.is_forward() {
        args.render_pipeline = Some(config.render.pipeline.name().to_owned());
    }
    if args.backend.is_none() {
        args.backend =
            ackee_engine::render::backend::BackendChoice::parse(config.window.backend.name());
    }
    if args.window_mode.is_none() {
        args.window_mode = ackee_engine::platform::WindowMode::parse(config.window.mode.name());
    }
    if args.monitor.is_none() {
        args.monitor = config.window.monitor;
    }
    if args.splash.is_none() {
        // Its image and font are names in the asset directory, found once it is known.
        args.splash.clone_from(&config.window.splash);
    }
    let dynamic = config.window.dynamic_resolution;
    args.dynamic_resolution
        .get_or_insert(dynamic.enabled.then_some(DynamicResolutionConfig {
            budget_ms: dynamic.budget_ms,
            min: dynamic.min,
            max: dynamic.max,
        }));
    args.close_on_escape &= config.window.close_on_escape;
    args.steam_app_id = config.platform.steam_app_id;
    args.icloud.clone_from(&config.platform.icloud);
    if args.save_dir.is_none() {
        args.save_dir =
            Some(user_save_dir(&config.game.name).unwrap_or_else(|| base.join("saves")));
    }
    // Shipped games don't watch their files.
    args.hot_reload = false;
    Ok(())
}

/// A game file's graph modules, with directories relative to it.
fn graph_modules(config: &GameFile, base: &Path) -> Vec<(String, PathBuf)> {
    config
        .game
        .graphs
        .iter()
        .map(|graph| (graph.name.clone(), base.join(&graph.dir)))
        .collect()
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

/// Mounts a content pack at a directory named after it (which need not exist) and returns
/// that directory.
fn mount_pack(path: &Path) -> Result<PathBuf, String> {
    let path = normalize(path)?;
    let pack = vfs::Pack::open(&path)
        .map_err(|e| format!("cannot open pack `{}`: {e}", path.display()))?;
    let files = pack.entries().count();
    let root = path.with_extension("");
    vfs::mount(&root, pack);
    println!("mounted {} ({files} files)", path.display());
    Ok(root)
}

fn assets_dir() -> PathBuf {
    ackee_engine::core::cvar::text_given("core.assets")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/assets"))
}

/// Resolves `Type` or `module.Type` against the loaded modules.
fn resolve_component(host: &ScriptHost, name: &str) -> Result<String, String> {
    let names = host.type_names();
    if names.iter().any(|n| n == name) {
        return Ok(name.to_owned());
    }
    let matches: Vec<_> = names
        .iter()
        .filter(|n| n.rsplit('.').next() == Some(name))
        .collect();
    match matches.as_slice() {
        [single] => Ok((*single).clone()),
        [] => Err(format!(
            "no loaded module has a component named `{name}` (available: {})",
            names.join(", ")
        )),
        _ => Err(format!(
            "`{name}` is ambiguous; use one of: {}",
            matches
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn spawn_demo_scene(world: &mut World, components: &[String]) {
    let path = assets_dir().join("cube.gltf");
    let model = load_gltf(&path).unwrap_or_else(|e| panic!("{e}"));
    let renderer = world
        .resource_mut::<Renderer>()
        .expect("renderer exists during startup");
    let textures: Vec<_> = model
        .images
        .iter()
        .map(|image| renderer.upload_texture_data(image, TextureOptions::COLOR))
        .collect();
    let primitive = &model.primitives[0];
    let material_data = primitive.material.map(|i| &model.materials[i]);
    let material = renderer.create_material(MaterialDesc {
        base_color: material_data.map_or([1.0; 4], |m| m.base_color_factor),
        base_color_texture: material_data.and_then(|m| m.base_color_texture).map(|t| {
            MaterialTexture {
                texture: textures[t.image],
                uv_set: t.uv_set,
            }
        }),
        ..Default::default()
    });
    let mesh = renderer.upload_mesh(&primitive.mesh);

    let cube = world.spawn_bundle((
        Transform::default().with_scale(Vec3::splat(1.5)),
        MeshRenderer { mesh, material },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.2, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.6, -1.0, -0.7), Vec3::Y),
        DirectionalLight::default(),
    ));

    world.resource_scope::<ScriptHost, _>(|world, host| {
        for component in components {
            if let Err(error) = host.add_script(world, cube, component) {
                ackee_engine::core::log::error!(%error, component, "failed to attach component");
            }
        }
    });
}

/// `WIDTHxHEIGHT`, if both are positive numbers.
fn parse_size(text: &str) -> Option<(u32, u32)> {
    text.split_once('x')
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .filter(|&(w, h): &(u32, u32)| w > 0 && h > 0)
}

/// Warm-up frames a `--perf-report` run leaves out unless `--frame-times` says otherwise.
const DEFAULT_PERF_WARMUP: u64 = 60;

/// Applies the console variables (Phase 85b): whether this is a shipping build, the project's
/// `[cvars]` and profile, `--cvar`, and the `trace.*` variables. A shipping build refuses
/// development variables; each one refused is a warning, not a failure.
fn apply_cvars(args: &Args) -> Result<(), String> {
    use ackee_engine::core::cvar;
    let shipping = args
        .shipped_debug
        .as_ref()
        .is_some_and(|debug| !debug.development);
    cvar::set_shipping(shipping);
    match &args.cvars_section {
        Some(section) => {
            let profile = section.profile_on(std::env::consts::OS, args.cvar_profile.as_deref());
            let pairs = section.assignments(profile)?;
            let refused = cvar::global_mut()
                .apply_profile(pairs.iter().map(|(n, v)| (n.as_str(), v.as_str())));
            for error in refused {
                eprintln!("warning: [cvars]: {error}");
            }
        }
        None if args.cvar_profile.is_some() => {
            return Err(
                "--cvar-profile needs a project with [cvars] (--project or game.toml)".into(),
            );
        }
        None => {}
    }
    for assignment in &args.cvars {
        if let Err(error) = cvar::apply_command_line([assignment.as_str()]) {
            match cvar::parse_assignment(assignment).map(|(name, _)| cvar::global().def(name)) {
                Ok(Some(def)) if shipping && def.scope == cvar::Scope::Development => {
                    eprintln!("warning: {error}");
                }
                _ => return Err(error),
            }
        }
    }
    let unregistered = cvar::global().unregistered();
    if !unregistered.is_empty() {
        eprintln!(
            "warning: no console variable is named {} (yet: a module may register it)",
            unregistered.join(", ")
        );
    }
    ackee_engine::dev_console::apply_trace_cvars();
    Ok(())
}

/// Inserts the drop-down console where it belongs: a development build's window (its key from
/// `console.key`, else `[debug] console_key`), or any run given `--console-replay` or
/// `--console-record`.
fn install_console(
    app: &mut ackee_engine::App,
    args: &Args,
    debug: &ackee_project::DebugSection,
    headless: bool,
) -> Result<(), String> {
    use ackee_engine::dev_console::DevConsole;
    let scripted = args.console_replay.is_some() || args.console_record.is_some();
    let shipping = ackee_engine::core::cvar::is_shipping();
    if shipping || (headless && !scripted) {
        if shipping && scripted {
            eprintln!("warning: a shipping build has no console; --console-* ignored");
        }
        return Ok(());
    }
    let name = match ackee_engine::core::cvar::get("console.key") {
        Some((value, source)) if source != ackee_engine::core::cvar::Source::Default => {
            value.to_string()
        }
        _ => debug.console_key.clone(),
    };
    let key = match headless {
        true => None,
        false => ackee_engine::perf_overlay::parse_key(&name)
            .map_err(|e| format!("the console's key: {e}"))?,
    };
    let mut console = DevConsole::new(key);
    if let Some(path) = &args.console_replay {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        console.replay(ackee_engine::core::console::Recording::parse(&text)?);
    }
    console.record_to.clone_from(&args.console_record);
    app.world_mut().insert_resource(console);
    app.add_shutdown_system(ackee_engine::dev_console::save_recording);
    Ok(())
}

/// What a performance run played: the scene, and the replay or sequence.
fn perf_name(args: &Args) -> String {
    let stem = |p: &Option<PathBuf>| {
        p.as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
    };
    [stem(&args.scene), stem(&args.replay), args.sequence.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Writes a `--perf-report` from the run's frame times and the profiler's frames (Phase 85d).
fn write_perf_report(
    (path, name): &(PathBuf, String),
    adapter: Option<String>,
    size: (u32, u32),
    times: &[std::time::Duration],
    warmup: u64,
) -> Result<(), String> {
    let frames = ackee_engine::core::profile::frames();
    let mut report = ackee_engine::perf_run::PerfReport::new(
        if name.is_empty() { "demo" } else { name },
        size,
        times,
        warmup,
        &frames,
    )
    .ok_or("--perf-report: every frame was a warm-up frame; raise --frames")?;
    report.adapter = adapter;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, report.to_json())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    println!("wrote performance report {}", path.display());
    Ok(())
}

/// Prints what `--frame-times` measured: how long each headless frame took with the GPU
/// waited for, past the warm-up frames.
fn report_frame_times(times: &[std::time::Duration], warmup: u64, width: u32, height: u32) {
    let timed = match times.len() as u64 > warmup {
        true => &times[warmup as usize..],
        false => {
            println!(
                "only {} frames ran, all of them warm-up: raise --frames above --frame-times",
                times.len()
            );
            return;
        }
    };
    let mut sorted = timed.to_vec();
    sorted.sort_unstable();
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    let mean = ms(sorted.iter().sum::<std::time::Duration>()) / sorted.len() as f64;
    let at = |p: f64| ms(sorted[((sorted.len() - 1) as f64 * p).round() as usize]);
    println!(
        "{width}x{height}, {} frames after {warmup} warm-up",
        sorted.len()
    );
    println!(
        "mean {mean:.2} ms ({:.0} fps), median {:.2} ms, 99th percentile {:.2} ms, worst {:.2} ms",
        1000.0 / mean,
        at(0.5),
        at(0.99),
        ms(*sorted.last().expect("a timed frame")),
    );
}

fn window_config(args: &Args, default_title: String) -> WindowConfig {
    let defaults = WindowConfig::default();
    let (width, height) = args
        .window_size
        .unwrap_or((defaults.width, defaults.height));
    WindowConfig {
        title: args.title.clone().unwrap_or(default_title),
        width,
        height,
        vsync: args.vsync,
        frame_rate_limit: args.frame_rate_limit,
        hdr: args.hdr,
        frame_generation: args.frame_generation.unwrap_or_default(),
        dynamic_resolution: args.dynamic_resolution.flatten(),
        pipelined_rendering: args
            .pipelined_rendering
            .unwrap_or(defaults.pipelined_rendering),
        low_latency: args.low_latency.unwrap_or(defaults.low_latency),
        mode: args.window_mode.unwrap_or(defaults.mode),
        monitor: args.monitor,
        render_pipeline: args.render_pipeline.clone(),
        icon: args.window_icon.as_deref().and_then(window_icon),
        ..defaults
    }
}

/// The renderer's startup splash for `[window.splash]`: its text looked up in the game's
/// string tables under `root` in the language the run starts in, and drawn in the splash's
/// font, then the `[ui.locale_fonts]` for that language and the `[ui] fonts`. Its image and
/// fonts are found in the asset directory by `in_assets` (a path `ackee run` made absolute
/// stays as it is). An image or a font that cannot be read is warned about and
/// left out, so the rest still shows.
fn startup_splash(
    splash: &ackee_project::SplashSection,
    root: &Path,
    save_dir: &Path,
    ui: Option<&ackee_project::UiSection>,
    in_assets: impl Fn(&str) -> PathBuf,
) -> ackee_engine::render::StartupSplash {
    let image = splash.image.as_deref().map(&in_assets).and_then(|path| {
        match ackee_engine::asset::load_image(&path) {
            Ok(image) => Some(image),
            Err(error) => {
                eprintln!(
                    "warning: the splash image `{}` cannot be read: {error}",
                    path.display()
                );
                None
            }
        }
    });
    let text = splash
        .text
        .as_deref()
        .map(|key| ackee_engine::strings::startup_text(root, Some(save_dir), key));
    let read = |path: &Path| match vfs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            eprintln!(
                "warning: the splash font `{}` cannot be read: {error}",
                path.display()
            );
            None
        }
    };
    let mut fonts: Vec<Vec<u8>> = Vec::new();
    if text.is_some() {
        fonts.extend(
            splash
                .font
                .as_deref()
                .map(&in_assets)
                .and_then(|p| read(&p)),
        );
        if let Some(ui) = ui {
            // The locale's own fonts first, so Han characters take its shapes.
            let locale = ackee_engine::strings::startup_locale(Some(save_dir)).unwrap_or_default();
            let language = ackee_engine::scene::strings::language_of(&locale);
            let mut by_locale: Vec<_> = ui.locale_fonts.iter().collect();
            by_locale.sort_by_key(|(tag, _)| {
                let tag = ackee_engine::scene::strings::normalize_locale(tag);
                match (
                    tag == locale,
                    ackee_engine::scene::strings::language_of(&tag) == language,
                ) {
                    (true, _) => 0,
                    (false, true) => 1,
                    _ => 2,
                }
            });
            let named = by_locale
                .into_iter()
                .flat_map(|(_, files)| files.iter())
                .chain(ui.fonts.iter());
            for name in named {
                fonts.extend(read(&in_assets(name)));
            }
        }
    }
    ackee_engine::render::StartupSplash {
        image,
        background: splash.background.0,
        track: splash.track.0,
        fill: splash.fill.0,
        progress_end: splash.progress_end,
        text,
        text_color: splash.text_color.0,
        fonts,
    }
}

/// `--window-icon`'s file as the window takes it: an `.ico`'s largest PNG image, or an image
/// file. One that cannot be read is warned about and left out.
fn window_icon(path: &Path) -> Option<ackee_engine::platform::WindowIcon> {
    let warn = |error: &dyn std::fmt::Display| {
        eprintln!(
            "warning: the window icon `{}` is not used: {error}",
            path.display()
        );
    };
    let bytes = std::fs::read(path).inspect_err(|e| warn(e)).ok()?;
    let ico = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ico"));
    // An .ico's image is decoded as the PNG it is, any other file by its own name.
    let (name, image) = match ico {
        true => match ackee_engine::platform::window_icon::largest_png_in_ico(&bytes) {
            Some(png) => (Path::new("icon.png"), png),
            None => {
                warn(&"the .ico has no PNG image");
                return None;
            }
        },
        false => (path, bytes.as_slice()),
    };
    let decoded = ackee_engine::asset::decode_image(name, image)
        .inspect_err(|e| warn(e))
        .ok()?;
    Some(ackee_engine::platform::WindowIcon {
        width: decoded.width,
        height: decoded.height,
        rgba: decoded.rgba8,
    })
}

/// `--frame-rate-limit FPS`: 0 for none, or a rate the `frame_rate_limit` name would take.
fn parse_frame_rate_limit(text: &str) -> Result<f32, String> {
    let (low, high) = ackee_engine::frame_pacing::FRAME_RATE_LIMIT_RANGE;
    match text.trim().parse::<f32>() {
        Ok(fps) if fps == 0.0 || (low..=high).contains(&fps) => Ok(fps),
        _ => Err(format!(
            "--frame-rate-limit expects frames a second from {low} to {high}, or 0 for none, got `{text}`"
        )),
    }
}

/// `--dynamic-resolution BUDGET_MS[,MIN,MAX]`: the GPU frame budget in milliseconds, and the
/// render scales to hold it between (0.5 and 1 when left out).
fn parse_dynamic_resolution(text: &str) -> Result<DynamicResolutionConfig, String> {
    let usage = || {
        format!(
            "--dynamic-resolution expects BUDGET_MS or BUDGET_MS,MIN,MAX (like 16.6,0.5,1), \
             got `{text}`"
        )
    };
    let numbers = text
        .split(',')
        .map(|part| part.trim().parse::<f32>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| usage())?;
    let defaults = ackee_project::DynamicResolutionSetting::default();
    let setting = match numbers[..] {
        [budget_ms] => ackee_project::DynamicResolutionSetting {
            enabled: true,
            budget_ms,
            ..defaults
        },
        [budget_ms, min, max] => ackee_project::DynamicResolutionSetting {
            enabled: true,
            budget_ms,
            min,
            max,
        },
        _ => return Err(usage()),
    };
    setting.validate().map_err(|e| {
        let reason = e.trim_start_matches("dynamic_resolution: ");
        format!("--dynamic-resolution: {reason}")
    })?;
    Ok(DynamicResolutionConfig {
        budget_ms: setting.budget_ms,
        min: setting.min,
        max: setting.max,
    })
}

/// Says what a windowed run's latency was (ADR 0126): the engine's own measure, from a frame's
/// input being read to the present of its real frame returning, over the frames after the
/// first tenth; and, where the window has a low latency mode (NVIDIA Reflex), what the driver
/// was told, what it says of itself where it can be asked, and its own report of the last
/// frames -- which is a different measure, from the simulation's start to the GPU finishing
/// the frame.
fn report_latency(renderer: &Renderer) {
    let low_latency = renderer.low_latency();
    let history = low_latency.input_to_present_history();
    let timed = &history[(history.len() / 10).min(120)..];
    if !timed.is_empty() {
        let mut sorted = timed.to_vec();
        sorted.sort_by(f32::total_cmp);
        let mean = timed.iter().map(|ms| f64::from(*ms)).sum::<f64>() / timed.len() as f64;
        println!(
            "latency, input to present (the engine's measure): mean {mean:.2} ms, median {:.2} ms, \
             99th percentile {:.2} ms over {} frames",
            sorted[sorted.len() / 2],
            sorted[(sorted.len() - 1) * 99 / 100],
            timed.len(),
        );
    }
    let technology = match low_latency.availability() {
        Ok(technology) => technology.name(),
        Err(why) => {
            println!("low latency mode: none ({why})");
            return;
        }
    };
    println!(
        "low latency mode: {technology}, {} asked for; the driver was told {}",
        low_latency.mode().name(),
        match low_latency.applied() {
            Some(applied) => format!(
                "{} with a least frame interval of {} us",
                applied.mode.name(),
                applied.minimum_interval_us
            ),
            None => "nothing".to_owned(),
        },
    );
    if let Some(status) = low_latency.driver_status() {
        println!(
            "the driver says: low latency mode {}, the application's sleep {}, its last sleep \
             interval {} us",
            if status.low_latency { "on" } else { "off" },
            if status.application_sleeps {
                "seen"
            } else {
                "not seen"
            },
            status.sleep_interval_us,
        );
    }
    low_latency.read_driver_report();
    match low_latency.report().driver {
        Some(driver) => println!(
            "{technology}'s latency report over its last {} whole frames: simulation start to GPU \
             render end {:.2} ms (to the driver's end {:.2} ms; OS render queue start to GPU \
             render end {:.2} ms); simulation {:.2} ms, render submit {:.2} ms, present {:.2} ms, \
             driver {:.2} ms, OS render queue {:.2} ms, GPU render {:.2} ms",
            driver.frames,
            driver.total_ms,
            driver.game_ms,
            driver.render_ms,
            driver.simulation_ms,
            driver.render_submit_ms,
            driver.present_ms,
            driver.driver_ms,
            driver.os_render_queue_ms,
            driver.gpu_render_ms,
        ),
        None => println!("{technology}'s latency report holds no whole frame"),
    }
    // The newest frame the driver timed whole, stage by stage: when each began and ended, in
    // milliseconds after the simulation's start. A stage that begins before the simulation
    // does is work the driver counted with this frame that was queued before it.
    let timings = low_latency.driver_timings();
    if let Some(frame) = timings.iter().rev().find(|frame| frame.complete()) {
        let after = |at: u64| (at as f64 - frame.simulation_start as f64) / 1000.0;
        // Streamline has no marker for the input's reading.
        let input = match frame.input_sample {
            0 => String::new(),
            at => format!("input {:.2}, ", after(at)),
        };
        println!(
            "its newest whole frame, {}, in ms after the simulation's start: {input}\
             simulation end {:.2}, render submit {:.2} to {:.2}, present {:.2} to {:.2}, \
             driver {:.2} to {:.2}, OS render queue {:.2} to {:.2}, GPU render {:.2} to {:.2}",
            frame.frame,
            after(frame.simulation_end),
            after(frame.render_submit_start),
            after(frame.render_submit_end),
            after(frame.present_start),
            after(frame.present_end),
            after(frame.driver_start),
            after(frame.driver_end),
            after(frame.os_render_queue_start),
            after(frame.os_render_queue_end),
            after(frame.gpu_render_start),
            after(frame.gpu_render_end),
        );
    }
}

/// Says how many images a windowed run presented and how fast, at the end of a run with a
/// frame limit: the numbers frame generation is measured by. Frames before `warmup` presents
/// (the first second's loading and pipeline building) are left out of the rates.
fn report_presents(world: &mut World) {
    let Some(renderer) = world.resource::<Renderer>() else {
        return;
    };
    let history: Vec<_> = renderer.present_history().collect();
    let warmup = (history.len() / 10).min(120);
    let timed = &history[warmup.min(history.len())..];
    let (presented, generated) = (renderer.presented_frames(), renderer.generated_frames());
    let rate = match (timed.first(), timed.last()) {
        (Some(first), Some(last)) if last.at > first.at => {
            let seconds = (last.at - first.at).as_secs_f64();
            let real = timed.iter().skip(1).filter(|p| !p.generated).count();
            // Frames NVIDIA Streamline presents between the engine's are counted and not
            // timed: they are taken as spread evenly over the run.
            let counted = history.len() as u64;
            let unseen = match counted == presented || counted == 0 {
                true => 1.0,
                false => (presented as f64 / counted as f64).max(1.0),
            };
            Some((
                (timed.len() - 1) as f64 / seconds * unseen,
                real as f64 / seconds,
            ))
        }
        _ => None,
    };
    let generator = renderer.frame_generator().unwrap_or("none");
    match rate {
        Some((shown, real)) => println!(
            "presented {presented} frames ({generated} generated, generator {generator}): \
             {shown:.1} fps presented, {real:.1} fps rendered after {warmup} warm-up presents"
        ),
        None => println!("presented {presented} frames ({generated} generated)"),
    }
    // How long the drawn frames took, one to the next, and what the slowest hundredth came to.
    let real: Vec<_> = timed.iter().filter(|p| !p.generated).collect();
    let mut frames: Vec<f64> = real
        .windows(2)
        .map(|pair| (pair[1].at - pair[0].at).as_secs_f64() * 1000.0)
        .collect();
    if !frames.is_empty() {
        frames.sort_by(f64::total_cmp);
        let mean = frames.iter().sum::<f64>() / frames.len() as f64;
        let slowest = &frames[frames.len() - frames.len().div_ceil(100)..];
        let low = slowest.iter().sum::<f64>() / slowest.len() as f64;
        println!(
            "rendered frame times: mean {mean:.2} ms ({:.1} fps), median {:.2} ms, 1% lows \
             {low:.2} ms ({:.1} fps)",
            1000.0 / mean,
            frames[frames.len() / 2],
            1000.0 / low,
        );
    }
    // Where frames were generated, how evenly the real frames sat between them: each real frame's
    // time after its generated frame, as a share of the time to the next generated frame. Once
    // as presented, and once as the GPU finished the images, where it timed them: an image
    // reaches the display no earlier than both.
    if let Some(pacing) = frame_generation_pacing(timed, |present| Some(present.at)) {
        println!("frame generation pacing: {pacing}");
    }
    if let Some(pacing) = frame_generation_pacing(timed, |present| present.ready) {
        println!("frame generation pacing on the GPU: {pacing}");
    }
    report_latency(renderer);
    // What the last frame drew, and the GPU memory the renderer's allocations hold (the
    // engine's own count; the driver's adds its own and the swapchain).
    let stats = renderer.stats();
    println!(
        "last frame: {} meshes in view ({} culled on the CPU), {} forward draws, {} shadow \
         casters in {} draws over {} cascades, {} meshlets ({} culled, {} occluded), {} local \
         lights, {} terrain nodes ({} in shadows), foliage {} candidates ({} in shadows), {} \
         skinned draws, {} particles; GPU-driven {} (mesh shaders {}), forward pass over the \
         pre-pass depth {}",
        stats.visible,
        stats.culled,
        stats.forward_draws,
        stats.shadow_casters,
        stats.shadow_draws,
        stats.shadow_cascades,
        stats.meshlets,
        stats.meshlets_culled,
        stats.meshlets_occluded,
        stats.local_lights,
        stats.terrain_nodes,
        stats.terrain_shadow_nodes,
        stats.foliage_candidates,
        stats.foliage_shadow_instances,
        stats.skinned_draws,
        stats.particles,
        stats.gpu_driven,
        stats.mesh_shader_draws,
        stats.depth_reused,
    );
    if let Some(report) = renderer.device().generate_allocator_report() {
        println!(
            "GPU memory allocated by the renderer: {:.2} GiB in {} blocks ({:.2} GiB reserved)",
            report.total_allocated_bytes as f64 / (1u64 << 30) as f64,
            report.blocks.len(),
            report.total_reserved_bytes as f64 / (1u64 << 30) as f64,
        );
    }
    // Of which the meshes' geometry (Phase 33a: the arena is the only copy where there is one).
    let geometry = renderer.geometry_memory_report();
    println!(
        "mesh geometry: {:.1} MiB (the arena {:.1} MiB, {:.1} MiB of it held, {} meshes past its \
         ceiling in {:.1} MiB, meshes' own buffers {:.1} MiB)",
        geometry.total() as f64 / (1024.0 * 1024.0),
        geometry.arena_bytes as f64 / (1024.0 * 1024.0),
        geometry.arena_held_bytes as f64 / (1024.0 * 1024.0),
        geometry.overflow_meshes,
        geometry.overflow_bytes as f64 / (1024.0 * 1024.0),
        geometry.mesh_buffer_bytes as f64 / (1024.0 * 1024.0),
    );
    // Whether virtual models traced their full-detail clusters (RTX Mega Geometry), where the
    // GPU could, and what the clusters held at the end.
    if renderer.caps().mega_geometry {
        let mega = renderer.stats().mega_geometry;
        println!(
            "RTX Mega Geometry: {} ({} models through their clusters, {} through their proxies; \
             {} CLAS in {:.1} MiB, {} cluster BLAS in {:.1} MiB)",
            match (renderer.mega_geometry(), mega.active) {
                (false, _) => "switched off",
                (true, true) => "tracing",
                (true, false) => "on, nothing traced in the last frame",
            },
            mega.clustered_instances,
            mega.proxy_instances,
            mega.clas,
            mega.clas_bytes as f64 / (1024.0 * 1024.0),
            mega.blas,
            mega.blas_bytes as f64 / (1024.0 * 1024.0),
        );
    }
    // And where dynamic resolution ran, where it left the scale and what it measured.
    if let Some(timing) = renderer.dynamic_resolution_timing() {
        let (render, output) = (renderer.render_size(), renderer.size());
        let budget = renderer.dynamic_resolution_settings().budget_ms;
        let last = renderer
            .frame_time_ms()
            .map_or_else(|| "nothing".to_owned(), |ms| format!("{ms:.2} ms"));
        println!(
            "dynamic resolution: scale {:.2} ({}x{} for {}x{}) after {} changes, budget \
             {budget} ms, last measured {last} ({})",
            renderer.dynamic_resolution_scale(),
            render.0,
            render.1,
            output.0,
            output.1,
            renderer.dynamic_resolution_changes(),
            timing.name(),
        );
    }
}

/// How evenly a run's presents (oldest first) were paced where generated and real frames
/// alternate, by the time `at` gives each (when it was presented, or when the GPU finished it):
/// the median share of the generated-to-generated interval at which the real frame came (half is
/// even), how many real frames were within a tenth of half, and how many presents alternated as
/// generated, real, generated.
fn frame_generation_pacing(
    presents: &[ackee_engine::render::PresentRecord],
    at: impl Fn(&ackee_engine::render::PresentRecord) -> Option<std::time::Duration>,
) -> Option<String> {
    let mut shares = Vec::new();
    for triple in presents.windows(3) {
        if let [g, r, next] = triple
            && g.generated
            && !r.generated
            && next.generated
            && let (Some(g), Some(r), Some(next)) = (at(g), at(r), at(next))
            && next > g
        {
            let (g, r, next) = (g.as_secs_f64(), r.as_secs_f64(), next.as_secs_f64());
            shares.push((r - g) / (next - g));
        }
    }
    if shares.is_empty() {
        return None;
    }
    let alternating = presents
        .windows(2)
        .filter(|pair| pair[0].generated != pair[1].generated)
        .count();
    let within = shares
        .iter()
        .filter(|share| (**share - 0.5).abs() <= 0.05)
        .count();
    shares.sort_by(f64::total_cmp);
    Some(format!(
        "real frames at {:.1}% of the generated interval (median), \
         {:.1}% of them within 10% of half, {:.1}% of presents alternating, over {} intervals",
        shares[shares.len() / 2] * 100.0,
        within as f64 * 100.0 / shares.len() as f64,
        alternating as f64 * 100.0 / (presents.len() - 1).max(1) as f64,
        shares.len()
    ))
}

/// F3 turns physics debug drawing on and off.
fn toggle_physics_debug(world: &mut World) {
    if world
        .resource::<Input>()
        .is_some_and(|input| input.key_pressed(KeyCode::F3))
        && let Some(draw) = world.resource_mut::<ackee_engine::game::PhysicsDebugDraw>()
    {
        draw.enabled = !draw.enabled;
    }
}

fn close_on_escape(world: &mut World) {
    if world
        .resource::<Input>()
        .is_some_and(|input| input.key_pressed(KeyCode::Escape))
    {
        world.insert_resource(AppExit);
    }
}

/// What `--token`, `--token-key`, `--audience` and `--insecure` make (Phase 69c): the
/// credential a client joins with and whom a listen server lets in.
fn net_security(
    args: &Args,
) -> Result<
    (
        Option<ackee_engine::netplay::NetCredential>,
        Option<ackee_engine::netplay::NetSecurity>,
    ),
    String,
> {
    use ackee_engine::net::{Credential, JoinToken, TokenKey};
    use ackee_engine::netplay::{NetCredential, NetSecurity};
    let listening = args.listen.is_some();
    if !listening && (args.insecure || !args.token_keys.is_empty() || args.audience.is_some()) {
        return Err("--insecure, --token-key and --audience are for --listen".into());
    }
    if args.token.is_some() && args.connect.is_none() {
        return Err("--token is for --connect".into());
    }
    if args.insecure && (!args.token_keys.is_empty() || args.audience.is_some()) {
        return Err(
            "an --insecure server takes no tokens: leave out --token-key and --audience".into(),
        );
    }
    let credential = args
        .token
        .as_deref()
        .map(|text| {
            JoinToken::from_text(text)
                .map(|token| NetCredential(Credential::Token(token)))
                .map_err(|e| format!("--token: {e}"))
        })
        .transpose()?;
    let security = match (listening, args.insecure) {
        (false, _) => None,
        (true, true) => Some(NetSecurity::Insecure),
        (true, false) => Some(NetSecurity::Tokens {
            keys: args
                .token_keys
                .iter()
                .map(|path| TokenKey::read_file(path))
                .collect::<Result<_, _>>()?,
            audience: args.audience,
        }),
    };
    Ok((credential, security))
}

fn run(static_modules: &[StaticModule]) -> Result<(), String> {
    let mut args = parse_args()?;
    ackee_engine::core::profile::name_thread("main");
    if let Some(threads) = args.threads {
        ackee_engine::core::tasks::configure(threads).map_err(|e| e.to_string())?;
    }
    if args.build_features {
        println!("{}", build_features().join(" "));
        return Ok(());
    }
    if args.require_deterministic && !ackee_engine::physics::DETERMINISTIC {
        return Err("this game needs deterministic physics, but this player was built without it (build with `--features deterministic`)"
            .into());
    }
    if let Some(path) = game_file_path(&args) {
        apply_game_file(&mut args, &path)?;
    }
    if args.shipped_debug.is_none() {
        args.shipped_debug = shipped_beside()?;
    }
    apply_cvars(&args)?;
    start_reporting(&args);
    if let Some(kind) = args.crash_test.as_deref() {
        ackee_engine::report::crash_for_test(kind)?;
    }
    if args.modules.is_empty() && args.graphs.is_empty() && static_modules.is_empty() {
        return Err(format!("no gameplay modules given\n{USAGE}"));
    }
    if args.connect.is_some() && args.listen.is_some() {
        return Err("--connect and --listen can't be used together".into());
    }
    let (credential, security) = net_security(&args)?;
    // Both only mean anything for an offscreen render. A screenshot is one; so is a capture,
    // which is the same loop keeping every frame -- and `ackee render` passes `--headless-size`
    // with `--capture` and nothing else, so leaving a capture out here made that command
    // impossible to run at all.
    if args.screenshot.is_none() && args.capture.is_none() && args.headless_size.is_some() {
        return Err("--headless-size needs --screenshot or --capture".into());
    }
    // Frame times are the screenshot run's alone: a capture is not timing anything.
    if args.screenshot.is_none() && args.frame_times.is_some() {
        return Err("--frame-times needs --screenshot".into());
    }
    if args.screenshot.is_none() && args.perf_report.is_some() {
        return Err("--perf-report needs --screenshot".into());
    }
    // Resolve the server's address now, so a bad name fails before a window opens.
    let connect = args
        .connect
        .as_deref()
        .map(|text| {
            use std::net::ToSocketAddrs;
            text.to_socket_addrs()
                .ok()
                .and_then(|mut addresses| addresses.next())
                .ok_or_else(|| format!("--connect: cannot resolve `{text}` (expected host:port)"))
        })
        .transpose()?;

    if let Some(missing) = args
        .linked
        .iter()
        .find(|name| !static_modules.iter().any(|m| &m.name == name))
    {
        return Err(format!(
            "this game needs the module `{missing}` linked into the player, and this player doesn't include it"
        ));
    }
    let mut app = App::new();
    for module in static_modules {
        #[expect(
            unsafe_code,
            reason = "a statically linked module is registered through its entry point"
        )]
        // SAFETY: `StaticModule::init` is a linked module entry point (its documented contract).
        let registered = unsafe { app.register_static_module(module.name, module.init) };
        registered.map_err(|e| e.to_string())?;
    }
    for module in &args.modules {
        app.load_module(module).map_err(|e| e.to_string())?;
    }
    // The live link's files (Phase 100A21), before the graph modules load: they load the copies
    // it can write to.
    let live_files = match args.live_link {
        // On a phone only a developer's tools can give the game an argument.
        Some(_) if args.packaged && !cfg!(any(target_os = "ios", target_os = "android")) => {
            return Err("a packaged game takes no live link".into());
        }
        Some(_) => {
            let directory = std::env::temp_dir().join("ackee_live_link");
            let files =
                ackee_engine::device_link::LinkedFiles::prepare(&directory, None, &mut args.graphs);
            Some(files.map_err(|e| format!("the live link's files: {e}"))?)
        }
        None => None,
    };
    for (name, dir) in &args.graphs {
        app.load_graph_module(name, dir)
            .map_err(|e| e.to_string())?;
    }
    let host = app
        .world()
        .resource::<ScriptHost>()
        .expect("load_module adds the host");
    let mut loaded = Vec::new();
    for (_, info) in host.modules() {
        let module = format!(
            "{} ({}, {})",
            info.name,
            info.language_label(),
            info.toolchain
        );
        println!("loaded {module}");
        loaded.push(module);
    }
    ackee_engine::report::set_modules(loaded);
    let components = args
        .components
        .iter()
        .map(|name| resolve_component(host, name))
        .collect::<Result<Vec<_>, _>>()?;

    let headless = args.screenshot.is_some() || args.simulate || args.capture.is_some();
    let content = args.pack.as_deref().map(mount_pack).transpose()?;
    if let Some(root) = &content {
        for layer in &args.layers {
            mount_layer(root, layer)?;
        }
    }
    match &args.scene {
        Some(scene) => {
            use ackee_engine::game::{GameAssets, GamePlugin, GameReport, InputReplay};
            use ackee_engine::platform::InputRecording;

            let in_content = |root: &Path, path: &Path| vfs::lexical_normalize(&root.join(path));
            let scene = match &content {
                Some(root) => in_content(root, scene),
                None => normalize(scene)?,
            };
            if let Some(files) = live_files {
                let root = match &content {
                    Some(root) => root.clone(),
                    None => scene.parent().map(Path::to_owned).unwrap_or_default(),
                };
                // Over the packs: what the link sends is what the game reads.
                vfs::mount_source(root, vfs::DirectorySource::new(&files.content));
                let link = ackee_engine::device_link::DeviceLink::start(
                    args.live_link.unwrap_or_default(),
                    &std::env::var(ackee_engine::device_link::TOKEN_ENV).unwrap_or_default(),
                    files,
                    cfg!(target_abi = "sim")
                        || !cfg!(any(target_os = "ios", target_os = "android")),
                )?;
                println!("live link on port {}", link.address().port());
                app.world_mut().insert_resource(link);
                app.add_system_to(
                    ackee_engine::Stage::PreUpdate,
                    ackee_engine::system(ackee_engine::device_link::serve),
                );
            }
            if !vfs::is_file(&scene) {
                return Err(format!("scene `{}` not found", scene.display()));
            }
            let input_map = args.input.as_deref().map(|input| match &content {
                Some(root) => in_content(root, input),
                None => input.to_owned(),
            });
            let root = scene.parent().map(PathBuf::from).unwrap_or_default();
            let save_dir = args.save_dir.clone().unwrap_or_else(|| root.join("saves"));
            // What the window shows while the renderer builds, read now that the packs are
            // mounted: its text in the game's strings, its fonts the game's.
            if !headless {
                let in_assets = |path: &str| match &content {
                    Some(content) => in_content(content, Path::new(path)),
                    None => root.join(path),
                };
                ackee_engine::render::set_startup_splash(args.splash.as_ref().map(|splash| {
                    startup_splash(splash, &root, &save_dir, args.ui.as_ref(), in_assets)
                }));
            }
            let services_save_dir = save_dir.clone();
            let layers = &args.physics_layers;
            let physics_layers =
                ackee_engine::physics::CollisionLayers::new(&layers.names, &layers.ignore)
                    .map_err(|e| format!("invalid [physics.layers]: {e}"))?;
            let name = scene
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            // Before the game's settings load. A headless run's must not depend on whose
            // machine it ran on.
            if let Some(icloud) = args.icloud.clone().filter(|_| !headless) {
                app.world_mut()
                    .insert_resource(ackee_engine::cloud_settings::CloudRules {
                        most: icloud.most,
                        least: icloud.least,
                        bits: icloud.bits,
                        together: icloud.together,
                        local: icloud.local,
                    });
            }
            app.set_window(window_config(&args, format!("Ackee Player - {name}")))
                .set_frame_limit(args.frames)
                .add_plugin(GamePlugin {
                    assets: GameAssets {
                        root,
                        scene: scene.clone(),
                        save_dir,
                    },
                    input_map,
                    audio_output: !args.mute && !headless,
                    hot_reload: args.live_link.is_some()
                        || (args.hot_reload && !headless && content.is_none()),
                    physics_layers,
                    net: args.net.clone(),
                });
            app.world_mut()
                .insert_resource(ackee_engine::game::SaveSettings {
                    version: args.save_version,
                });
            // The store's services (Phase 44b): Steam for a game with an app id, where the shim
            // and Steam are there, and never in a headless run, whose report must not depend on
            // whose machine it ran on.
            // A release build started outside Steam asks Steam to start it (Phase 69b).
            let shim_dir = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(Path::to_path_buf));
            if let Some(app_id) = args.steam_app_id.filter(|_| {
                ackee_engine::platform_services::steam_should_check_restart(
                    !cfg!(debug_assertions),
                    headless,
                    args.steam_app_id,
                )
            }) {
                match ackee_engine::platform_services::steam_restart_if_necessary(
                    app_id,
                    shim_dir.as_deref(),
                ) {
                    Ok(true) => {
                        ackee_engine::core::log::info!(
                            app_id,
                            "started outside Steam; Steam is starting the game again"
                        );
                        return Ok(());
                    }
                    Ok(false) => {}
                    Err(reason) => ackee_engine::core::log::debug!(%reason, "no restart check"),
                }
            }
            let services = match (headless, args.steam_app_id) {
                (false, Some(app_id)) => ackee_engine::platform_services::load_backend(
                    &ackee_engine::platform_services::ServicesConfig {
                        steam_app_id: Some(app_id),
                        shim_dir: std::env::current_exe()
                            .ok()
                            .and_then(|exe| exe.parent().map(Path::to_path_buf)),
                    },
                ),
                _ => Box::new(ackee_engine::platform_services::NullServices {
                    reason: Some(match headless {
                        true => "a headless run".into(),
                        false => "the game has no Steam app id".into(),
                    }),
                }),
            };
            ackee_engine::platform_services::install(
                app.world_mut(),
                services,
                Some(&services_save_dir),
            );
            ackee_engine::audio::set_stream_over_kb(app.world_mut(), args.stream_over_kb);
            ackee_engine::game::configure_texture_groups(app.world_mut(), &args.texture_groups);
            // The project's `[graphics]`: where the settings start, under anything gameplay
            // sets by name afterwards.
            ackee_engine::render_volumes::set_project_graphics(
                app.world_mut(),
                &args.graphics.overrides(),
            );
            if let Err(error) = ackee_engine::audio::configure_mix(app.world_mut(), &args.audio_mix)
            {
                ackee_engine::core::log::error!(%error, "the project's [audio] mix is not used");
            }
            // The project's fallback fonts, relative to the asset directory (or names in the
            // pack), and whether gameplay's debug lines are drawn (Phase 31).
            let ui = args.ui.clone().unwrap_or_default();
            if !ui.is_empty()
                && let Some(fonts) = app
                    .world_mut()
                    .resource_mut::<ackee_engine::render::text::UiFonts>()
            {
                fonts.set_fallbacks(&ui.fonts);
                // Fonts by locale (Phase 70b); the strings set the locale when they load.
                fonts.set_locale_fonts(&ui.locale_fonts);
            }
            let debug = args.debug.clone().unwrap_or_default();
            app.world_mut()
                .insert_resource(ackee_engine::scene::DebugLineSettings {
                    enabled: debug.lines,
                });
            // The performance overlay, in a player's window only: never in a screenshot, a
            // simulation or a capture.
            if !headless {
                let key = ackee_engine::perf_overlay::parse_key(&debug.overlay_key)
                    .map_err(|e| format!("[debug] overlay_key: {e}"))?;
                app.world_mut()
                    .insert_resource(ackee_engine::perf_overlay::PerfOverlay::new(key));
            }
            // The drop-down console (Phase 85c): a development build's window, or any run
            // replaying or recording console lines. Never in a shipping build.
            install_console(&mut app, &args, &debug, headless)?;
            if let Some(path) = args.anim_trace.clone() {
                ackee_engine::animators::set_recording(app.world_mut(), true);
                app.add_shutdown_system(move |world| {
                    match ackee_engine::animators::write_trace(world, &path) {
                        Ok(ticks) => {
                            println!("wrote {ticks} ticks of animation to {}", path.display())
                        }
                        Err(e) => eprintln!("error: {e}"),
                    }
                });
            }
            if let Some(path) = args.trace.clone() {
                ackee_engine::core::trace::set_recording(true);
                app.add_shutdown_system(move |_| match ackee_engine::core::trace::save(&path) {
                    Ok(()) => println!("wrote trace {}", path.display()),
                    Err(e) => eprintln!("error: cannot write {}: {e}", path.display()),
                });
            }
            // The engine asks for consent on first launch, in a player's window, unless the game
            // asks itself (Phase 29e).
            if !headless && args.replay.is_none() && !args.game_asks_consent {
                app.world_mut()
                    .insert_resource(ackee_engine::privacy_prompt::PrivacyPrompt::default());
            }
            if let Some(path) = &args.replay {
                let recording = InputRecording::load(path)?;
                app.world_mut().insert_resource(InputReplay(recording));
                // Recordings are frame-indexed: replay them at a fixed 60 Hz so every run
                // (windowed or headless, any display refresh rate) plays out the same.
                app.set_fixed_delta(Some(std::time::Duration::from_secs_f64(1.0 / 60.0)));
            }
            if let Some(path) = &args.sequence {
                app.world_mut()
                    .insert_resource(ackee_engine::sequences::StartSequence(path.clone()));
                // A sequence keys seconds of fixed ticks: at 60 Hz, as a replay is, every run
                // draws the same frames.
                app.set_fixed_delta(Some(std::time::Duration::from_secs_f64(1.0 / 60.0)));
            }
            if let Some(path) = args.record.clone() {
                app.world_mut().insert_resource(InputRecording::default());
                app.add_system(|world| {
                    let frame = world
                        .resource::<Time>()
                        .map_or(0, Time::frame)
                        .saturating_sub(1);
                    world.resource_scope::<InputRecording, _>(|world, recording| {
                        if let Some(input) = world.resource::<Input>() {
                            recording.record(frame, input);
                        }
                        // The bindings the player pressed with, so the replay does too.
                        recording.bindings = world
                            .resource::<ackee_engine::platform::InputMap>()
                            .map(|map| map.overrides().clone())
                            .filter(|o| !o.is_empty());
                    });
                });
                app.add_shutdown_system(move |world| {
                    if let Some(recording) = world.resource::<InputRecording>() {
                        match recording.save(&path) {
                            Ok(()) => println!("recorded input to {}", path.display()),
                            Err(e) => eprintln!("error: {e}"),
                        }
                    }
                });
            }
            if args.record_pipelines {
                let scene = scene.clone();
                app.add_shutdown_system(move |world| {
                    match ackee_engine::game::record_level_pipelines(world, &scene) {
                        Ok((path, built)) => println!(
                            "recorded the level's pipelines to {} ({built} built during play)",
                            path.display()
                        ),
                        Err(e) => eprintln!("error: {e}"),
                    }
                });
            }
            if let Some(path) = args.report.clone() {
                app.add_shutdown_system(move |world| {
                    match std::fs::write(&path, GameReport::capture(world).to_json()) {
                        Ok(()) => println!("wrote report {}", path.display()),
                        Err(e) => eprintln!("error: cannot write {}: {e}", path.display()),
                    }
                });
            }
            if !components.is_empty() {
                return Err(
                    "--component is only used without --scene (scenes list their components)"
                        .into(),
                );
            }
            // Who a listen server lets in and what a client brings (Phase 69c).
            if let Some(security) = security {
                app.world_mut().insert_resource(security);
            }
            if let Some(credential) = credential {
                app.world_mut().insert_resource(credential);
            }
            // Networked play starts once the level has loaded (both sides need its ids).
            if let Some(server) = connect {
                app.add_startup_system(move |world| {
                    match ackee_engine::netplay::join_udp(world, server) {
                        Ok(id) => println!("connecting to {server} as client {id}"),
                        Err(error) => eprintln!("error: {error}"),
                    }
                });
            }
            if let Some(listen) = args.listen {
                app.add_startup_system(move |world| {
                    match ackee_engine::netplay::host_udp(
                        world,
                        listen,
                        ackee_engine::net::NetRole::ListenServer,
                    ) {
                        Ok(address) => match ackee_engine::netplay::server_audience(world) {
                            Some(audience) => println!(
                                "hosting on {address} (connect tokens only; audience {audience:016x})"
                            ),
                            None => println!("hosting on {address} (insecure: anyone may join)"),
                        },
                        Err(error) => eprintln!("error: {error}"),
                    }
                });
            }
        }
        None => {
            if components.is_empty() {
                return Err(format!(
                    "give a --scene, or --component names for the demo cube
{USAGE}"
                ));
            }
            let title = format!("Ackee Player - {}", components.join(", "));
            app.set_window(window_config(&args, title))
                .set_frame_limit(args.frames)
                .add_plugin(ScriptPlugin {
                    hot_reload: args.hot_reload && !headless,
                })
                .add_startup_system(move |world| spawn_demo_scene(world, &components));
        }
    }
    // The take recorder (Phase 81d): from once the scene is in, written when the run ends.
    if let Some(path) = args.record_take.clone() {
        let targets = args.take_targets.clone();
        app.add_startup_system(move |world| ackee_engine::take_recorder::start(world, targets));
        app.add_shutdown_system(move |world| {
            let Some(take) = ackee_engine::take_recorder::stop(world) else {
                return;
            };
            match std::fs::write(&path, take.to_ron()) {
                Ok(()) => println!(
                    "recorded a take of {} ticks into {}",
                    take.ticks,
                    path.display()
                ),
                Err(e) => eprintln!("error: cannot write {}: {e}", path.display()),
            }
        });
    }
    if args.close_on_escape {
        app.add_system(close_on_escape);
    }
    app.add_system(toggle_physics_debug);
    app.world_mut()
        .insert_resource(ackee_engine::game::PhysicsDebugDraw {
            enabled: args.physics_debug,
            ..Default::default()
        });
    // Compiled pipelines (Vulkan) are kept per window title, so games don't share a cache.
    let cache_name: String = args
        .title
        .as_deref()
        .unwrap_or("player")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    ackee_engine::render::set_pipeline_cache_directory(
        user_cache_dir("ackee").map(|dir| dir.join("pipelines").join(cache_name)),
    );
    // Serves until the run ends, when dropping it sends the frames still held back.
    let _profile_server = match args.profile_port {
        Some(_)
            if args
                .shipped_debug
                .as_ref()
                .is_some_and(|d| !d.profile_stream) =>
        {
            eprintln!(
                "warning: this packaged game does not serve its profiler; \
                 [debug] profile_stream turns it on for a test build"
            );
            None
        }
        Some(port) => {
            let server = ackee_engine::profile_stream::ProfileServer::start(port)?;
            println!("serving the profiler on {}", server.address());
            if args.profile_wait && !server.wait_for_client(std::time::Duration::from_secs(60)) {
                eprintln!("warning: no profiler attached within a minute; running anyway");
            }
            Some(server)
        }
        None => None,
    };
    if let Some(path) = args.profile.clone() {
        // Keep up to ten minutes of frames at 60 Hz for the trace.
        ackee_engine::core::profile::set_capacity(36_000);
        ackee_engine::core::profile::set_enabled(true);
        ackee_engine::core::memory::set_enabled(true);
        app.add_shutdown_system(move |world| {
            match ackee_engine::core::profile::write_chrome_trace(&path) {
                Ok(()) => println!("wrote profile {}", path.display()),
                Err(e) => eprintln!("error: cannot write {}: {e}", path.display()),
            }
            // The memory at the end of the run beside it (Phase 47b).
            let memory = path.with_extension("memory.json");
            let snapshot = ackee_engine::memory_report::capture(world);
            match std::fs::write(&memory, snapshot.to_json()) {
                Ok(()) => println!("wrote memory report {}", memory.display()),
                Err(e) => eprintln!("error: cannot write {}: {e}", memory.display()),
            }
        });
    }

    if args.simulate {
        let frames = args.frames.unwrap_or(600);
        app.run_simulation(frames).map_err(|e| e.to_string())?;
        println!("simulated {frames} frames");
        return Ok(());
    }
    if let Some(directory) = args.capture.clone() {
        // A capture is a screenshot run that keeps every frame, at whatever resolution and
        // however many samples someone is willing to wait for.
        let (width, height) = args.headless_size.unwrap_or((1920, 1080));
        let frames = args.frames.unwrap_or(60);
        let samples = args.capture_samples.unwrap_or(1).max(1);
        std::fs::create_dir_all(&directory)
            .map_err(|e| format!("cannot make {}: {e}", directory.display()))?;
        let movie = args.capture_exr.is_some()
            || args.capture_passes.any()
            || args.capture_burn_in.is_some()
            || args.capture_fps.is_some()
            || args.capture_from > 0;
        if movie {
            return capture_movie(app, &args, &directory, (width, height), frames, samples);
        }
        let mut written = 0u64;
        app.run_capture(width, height, frames, samples, |frame, image| {
            let path = directory.join(format!("frame_{frame:05}.png"));
            image.save_png(&path).map_err(|e| {
                ackee_engine::EngineError::Message(format!("cannot write {}: {e}", path.display()))
            })?;
            written += 1;
            Ok(())
        })
        .map_err(|e| e.to_string())?;
        println!(
            "captured {written} frames at {width}x{height}, {samples} samples each, into {}",
            directory.display()
        );
        return Ok(());
    }
    let perf_report = args
        .perf_report
        .clone()
        .map(|path| (path, perf_name(&args)));
    match args.screenshot {
        Some(path) => {
            let (width, height) = args.headless_size.unwrap_or((1280, 720));
            let frames = args.frames.unwrap_or(60);
            let timed = args
                .frame_times
                .or(args.perf_report.is_some().then_some(DEFAULT_PERF_WARMUP));
            let image = match timed {
                Some(warmup) => {
                    let mut times = Vec::with_capacity(frames as usize);
                    // A performance run times every scope and pass as well (Phase 85d), and asks
                    // the renderer which GPU it ran on as the run ends.
                    let adapter = std::sync::Arc::new(std::sync::Mutex::new(None));
                    if args.perf_report.is_some() {
                        ackee_engine::core::profile::set_capacity(frames as usize + 16);
                        ackee_engine::core::profile::set_enabled(true);
                        ackee_engine::core::profile::clear();
                        let adapter = adapter.clone();
                        app.add_shutdown_system(move |world| {
                            *adapter.lock().unwrap_or_else(|e| e.into_inner()) =
                                world.resource::<Renderer>().map(|renderer| {
                                    let info = renderer.adapter().get_info();
                                    format!("{} ({:?})", info.name, info.backend)
                                });
                        });
                    }
                    let image = app
                        .run_headless_timed(width, height, frames, &mut times)
                        .map_err(|e| e.to_string())?;
                    report_frame_times(&times, warmup, width, height);
                    if let Some(report) = &perf_report {
                        let adapter = adapter.lock().unwrap_or_else(|e| e.into_inner()).take();
                        write_perf_report(report, adapter, (width, height), &times, warmup)?;
                    }
                    image
                }
                None => app
                    .run_headless(width, height, frames)
                    .map_err(|e| e.to_string())?,
            };
            image
                .save_png(&path)
                .map_err(|e| format!("failed to save {}: {e}", path.display()))?;
            println!("saved {}", path.display());
            Ok(())
        }
        None => {
            // The game on screen may upscale with DLSS where the machine can, so its renderer
            // is made for it. Screenshots and captures above are made as every headless
            // renderer is, the same with or without the DLSS libraries beside the player.
            ackee_engine::render::allow_dlss(true);
            // Likewise the GPU driver's low latency mode (NVIDIA Reflex, ADR 0126): the
            // window's device and swapchain are made for it where the driver has it, so the
            // game's options can switch it on while it runs. `r.low_latency off` refuses.
            ackee_engine::render::allow_low_latency(true);
            // Likewise RTX Mega Geometry: where the driver has the cluster extensions, virtual
            // models trace their full-detail clusters rather than their proxies (the graphics
            // setting `mega_geometry` turns it off). A headless run never asks, so screenshots
            // and parity are made on the device every machine makes.
            ackee_engine::render::mega_geometry::allow_mega_geometry(true);
            // Likewise opacity micromaps (Phase 28h): where the device builds them, masked
            // foliage traces through its micromaps rather than alpha testing every candidate
            // (the graphics setting `opacity_micromaps` turns it off).
            ackee_engine::render::allow_opacity_micromaps(true);
            // The GPU backend the window renders with (Phase 28c): the player's own choice from
            // the game's options where it made one, then `--backend` or `game.toml`, then auto.
            // `WGPU_BACKEND` still overrides all three inside the renderer.
            let saved = app
                .world()
                .resource::<ackee_engine::scene::PlayerSettings>()
                .and_then(|settings| {
                    settings
                        .values
                        .get(ackee_engine::render::backend::BACKEND_SETTING)
                        .copied()
                })
                .and_then(ackee_engine::render::backend::BackendChoice::from_index);
            ackee_engine::render::backend::prefer_backend(
                saved.or(args.backend).unwrap_or_default(),
            );
            // NVIDIA's driver keeps its DLSS settings per game under this id, so a game names
            // its own; one without keeps the id Ackee was built with, shared by every such game.
            match &args.dlss_project_id {
                Some(id) => ackee_engine::render::set_dlss_project_id(id)
                    .map_err(|e| format!("invalid DLSS project id: {e}"))?,
                None => ackee_engine::core::log::info!(
                    "no [project] dlss_project_id: DLSS, where it runs, uses Ackee's shared id"
                ),
            }
            // A run with a frame limit is a measurement or a smoke test: say what reached the
            // screen.
            if args.frames.is_some() {
                app.add_shutdown_system(report_presents);
            }
            app.run().map_err(|e| e.to_string())
        }
    }
}

/// The movie render (Phase 81c): PNGs with any burn-ins, and EXRs with the passes asked for,
/// from `--capture-from` on; and the object ids' names beside them.
fn capture_movie(
    app: ackee_engine::App,
    args: &Args,
    directory: &std::path::Path,
    (width, height): (u32, u32),
    frames: u64,
    samples: u32,
) -> Result<(), String> {
    use ackee_engine::movie;
    let options = movie::MovieOptions {
        samples,
        fps: args.capture_fps.unwrap_or(60.0),
        exr: args.capture_exr,
        passes: args.capture_passes,
        burn_in: args.capture_burn_in.clone(),
    };
    let mut ids = movie::ObjectIds::default();
    let mut written = 0u64;
    let started = std::time::Instant::now();
    app.run_movie(width, height, frames, &options, &mut ids, |frame| {
        if frame.info.index < args.capture_from {
            return Ok(());
        }
        let fail = |e: String| ackee_engine::EngineError::Message(e);
        let index = frame.info.index;
        let png = directory.join(format!("frame_{index:05}.png"));
        match &options.burn_in {
            Some(title) => {
                let mut image = frame.display.clone();
                movie::burn_in(&mut image, title, &frame.info);
                image.save_png(&png)
            }
            None => frame.display.save_png(&png),
        }
        .map_err(|e| fail(format!("cannot write {}: {e}", png.display())))?;
        if let Some(precision) = options.exr {
            let exr = directory.join(format!("frame_{index:05}.exr"));
            movie::write_exr(&exr, &frame, precision).map_err(fail)?;
        }
        written += 1;
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    if options.passes.object_ids {
        let names = directory.join("object_ids.json");
        std::fs::write(&names, ids.to_json())
            .map_err(|e| format!("cannot write {}: {e}", names.display()))?;
    }
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "rendered {written} frames at {width}x{height}, {samples} samples each, into {} \
         ({:.1} ms, {:.2} fps a frame)",
        directory.display(),
        seconds * 1000.0 / written.max(1) as f64,
        written.max(1) as f64 / seconds.max(1e-9),
    );
    Ok(())
}

fn normalize(path: &std::path::Path) -> Result<PathBuf, String> {
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("`{}`: {e}", path.display()))?;
    // Drop Windows' `\\?\` verbatim prefix so paths stay readable and tool-friendly.
    Ok(
        match canonical.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
            Some(stripped) => PathBuf::from(stripped),
            None => canonical,
        },
    )
}

/// Counts allocations by tag while `--profile` is on (Phase 47b). In the library, so a
/// statically linked game's player has it too.
#[global_allocator]
static ALLOCATOR: ackee_engine::core::memory::TrackingAllocator =
    ackee_engine::core::memory::TrackingAllocator;

/// Runs the player with the given linked modules (none for the stock player) and the process's
/// command line.
///
/// A panic that ends the run leaves a crash report (Phase 29) and a failing exit code rather
/// than unwinding out of `main`.
pub fn main_with(static_modules: &'static [StaticModule]) -> ExitCode {
    // An iOS app starts in the read-only root of the system. Files the command line names
    // relative to where the player runs (a screenshot, a trace, a report) go to the app's
    // Documents instead, from which `ackee run --device --pull` copies them back (Phase 100A2).
    #[cfg(target_os = "ios")]
    if let Some(home) = std::env::var_os("HOME") {
        let documents = Path::new(&home).join("Documents");
        let _ = std::fs::create_dir_all(&documents);
        let _ = std::env::set_current_dir(&documents);
    }
    // The crash monitor is this executable started again (Phase 29b); it opens no window and
    // touches nothing of the engine's.
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Asked by `ackee doctor`, which checks that the engine's programs were built together.
    if matches!(args.first().map(String::as_str), Some("--version" | "-V")) {
        println!("ackee_player {}", ackee_project::ENGINE_VERSION);
        return ExitCode::SUCCESS;
    }
    if args.first().map(String::as_str) == Some(ackee_engine::report::MONITOR_FLAG) {
        return match ackee_engine::report::run_monitor(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::FAILURE
            }
        };
    }
    // iOS lets only the app in front use the GPU, and an app is in front only once UIKit runs:
    // a run without a window (a screenshot, a simulation, a capture) runs on a thread of its
    // own beside a plain window UIKit shows, and the process ends with it (Phase 100A2).
    #[cfg(target_os = "ios")]
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--screenshot" | "--simulate" | "--capture"))
    {
        ackee_engine::run_beside_a_window(Box::new(move || run_and_report(static_modules)));
    }
    if run_and_report(static_modules) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Runs the game, says why it failed if it did, and whether it ended well.
fn run_and_report(static_modules: &[StaticModule]) -> bool {
    let finished = ackee_engine::report::run_guarded(|| run(static_modules));
    ackee_engine::report::end_telemetry_session();
    match finished {
        Ok(Ok(())) => true,
        Ok(Err(message)) => {
            eprintln!("error: {message}");
            false
        }
        Err(crash) => {
            match crash.report {
                Some(dir) => eprintln!(
                    "the game crashed: {}\na report is in `{}`",
                    crash.message,
                    dir.display()
                ),
                None => eprintln!("the game crashed: {}", crash.message),
            }
            false
        }
    }
}

/// Starts the log and crash reports (Phase 29).
///
/// A packaged game keeps both beside its save directory and never in it, because a store's
/// cloud sync takes the save directory whole; a loose run keeps them in its save directory,
/// which the cook and git already leave alone. Only a windowed run writes a log file:
/// screenshot, capture and simulation runs are run by the hundred by parity and the tests,
/// and say what they did on the console.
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
    let windowed = args.screenshot.is_none() && args.capture.is_none() && !args.simulate;
    let log = init_game(&GameLog {
        dir: windowed.then(|| home.join("logs")),
        ..GameLog::default()
    });
    let (tail, log_file) = match log {
        Some((tail, file)) => (Some(tail), file),
        None => (None, None),
    };
    if let Some(file) = &log_file {
        ackee_engine::core::log::info!(file = %file.display(), "logging to a file");
    }
    ackee_engine::report::install(ackee_engine::report::Settings {
        dir: home.join("crashes"),
        log: tail,
        log_file,
    });
    let name = args
        .game_name
        .clone()
        .or_else(|| args.title.clone())
        .or_else(|| {
            args.scene
                .as_deref()
                .and_then(Path::file_stem)
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "ackee game".to_owned());
    ackee_engine::report::set_game(&name, None);
    ackee_engine::report::set_build(args.build_id.as_deref());
    if let Some(dsn) = &args.crash_dsn
        && let Err(error) = ackee_engine::report::configure_sending(dsn)
    {
        ackee_engine::core::log::warn!(%error, "crash reports will stay on disk");
    }
    // Telemetry, with the player's consent, from a player's run only: never a replay.
    if windowed && args.replay.is_none() {
        ackee_engine::report::enable_telemetry(
            &home.join("telemetry"),
            args.telemetry_endpoint.as_deref(),
        );
    }
    // Native faults are reported by a second process. A windowed run is a player's; the
    // headless runs tests and parity make by the hundred do without one.
    if windowed {
        let monitor = std::env::current_exe()
            .map_err(|error| error.to_string())
            .and_then(|exe| ackee_engine::report::start_monitor(&exe));
        if let Err(error) = monitor {
            ackee_engine::core::log::warn!(%error, "native crashes will not be reported");
        }
    }
}
