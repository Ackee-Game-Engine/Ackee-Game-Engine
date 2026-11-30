//! `ackee_launcher`: the Ackee Launcher. Usually started from its shortcut, or with
//! `ackee launcher`.
//!
//! ```text
//! ackee_launcher [--page projects|new|engines|samples|learn] [--user-dir <dir>]
//!                [--screenshot out.png [--size 1180x740] [--scale 1.0] [--software]]
//!                [--frames N] [--exit-after SECONDS] [--scroll]
//! ackee_launcher --version
//! ```
//!
//! `--user-dir` reads the lists of projects and engines from a folder of the caller's choosing
//! (as `ACKEE_USER_DIR` does). `--screenshot` draws the chosen page with no window and writes a
//! PNG, for the screenshot tests.
//!
//! Two options are for measuring (`scripts/measure_launcher_start.py`). `--frames N` draws N
//! frames one after another and closes: the shell logs `shell start-up: first frame presented`
//! on the way. `--exit-after SECONDS` leaves the window alone that long and then closes it from
//! another thread: `launcher idle: frames drawn` says how many frames it drew meanwhile, which
//! for a window nobody touches is a handful however long it waited. `--scroll`, with
//! `--screenshot` and `--frames N`, scrolls the Projects list a little further every frame and
//! prints `launcher list:` with how long the frames took: the time a long list costs to scroll.

// A windowed program: a release build opens no console behind its window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ackee_launcher::app::{LauncherApp, Page};
use ackee_launcher_core::Registry;
use ackee_ui_kit::shell::{self, OffscreenAdapter, ShellApp, ShellFrame, ShellOptions};

const USAGE: &str = "\
ackee_launcher [--page projects|new|engines|samples|learn] [--user-dir <dir>]
               [--screenshot out.png [--size 1180x740] [--scale 1.0] [--software]]
               [--frames N] [--exit-after SECONDS] [--scroll]
ackee_launcher --version";

const SIZE: [u32; 2] = [1180, 740];
const MIN_SIZE: [u32; 2] = [900, 580];

#[derive(Debug)]
struct Args {
    page: Page,
    user_dir: Option<PathBuf>,
    screenshot: Option<PathBuf>,
    size: [u32; 2],
    scale: f32,
    software: bool,
    frames: Option<u64>,
    exit_after: Option<f64>,
    scroll: bool,
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut args = Args {
        page: Page::default(),
        user_dir: None,
        screenshot: None,
        size: SIZE,
        scale: 1.0,
        software: false,
        frames: None,
        exit_after: None,
        scroll: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .ok_or_else(|| format!("{name} needs a value\n\n{USAGE}"))
        };
        match arg.as_str() {
            "--version" | "-V" => {
                println!("ackee_launcher {}", ackee_project::ENGINE_VERSION);
                return Ok(None);
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(None);
            }
            "--page" => {
                let name = value("--page")?;
                args.page =
                    Page::parse(&name).ok_or_else(|| format!("no page `{name}`\n\n{USAGE}"))?;
            }
            "--user-dir" => args.user_dir = Some(value("--user-dir")?.into()),
            "--screenshot" => args.screenshot = Some(value("--screenshot")?.into()),
            "--size" => {
                let text = value("--size")?;
                let parsed = text
                    .split_once('x')
                    .and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?]));
                args.size = parsed.ok_or_else(|| format!("--size expects WxH, got `{text}`"))?;
            }
            "--scale" => {
                let text = value("--scale")?;
                args.scale = text
                    .parse()
                    .map_err(|_| format!("--scale expects a number, got `{text}`"))?;
            }
            "--software" => args.software = true,
            "--scroll" => args.scroll = true,
            "--frames" => {
                let text = value("--frames")?;
                args.frames = Some(
                    text.parse()
                        .map_err(|_| format!("--frames expects a count, got `{text}`"))?,
                );
            }
            "--exit-after" => {
                let text = value("--exit-after")?;
                args.exit_after = Some(
                    text.parse()
                        .map_err(|_| format!("--exit-after expects seconds, got `{text}`"))?,
                );
            }
            other => return Err(format!("unknown argument `{other}`\n\n{USAGE}")),
        }
    }
    Ok(Some(args))
}

/// The launcher with the two ways of ending it that the measurements use.
struct Measured {
    app: LauncherApp,
    /// Close after this many frames, asking for each next one straight away.
    frames: Option<u64>,
    /// Set by the `--exit-after` thread, which then wakes the window.
    done: Arc<AtomicBool>,
    drawn: u64,
    /// Whether `--exit-after` was given, so the count of frames is worth saying.
    idle: bool,
    /// With `--scroll`: when each frame began, so the time between them can be said.
    scrolled: Option<Arc<Mutex<Vec<Instant>>>>,
}

impl ShellApp for Measured {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut ShellFrame) {
        self.drawn += 1;
        if let Some(scrolled) = &self.scrolled {
            scrolled
                .lock()
                .expect("the timings' lock")
                .push(Instant::now());
            // A third of a card further each frame: the list moves the whole run.
            self.app.scroll_projects(self.drawn as f32 * 90.0);
        }
        if self.done.load(Ordering::Relaxed) {
            frame.close();
        }
        if let Some(frames) = self.frames {
            if self.drawn >= frames {
                frame.close();
            } else {
                ui.ctx().request_repaint();
            }
        }
        self.app.ui(ui, frame);
    }

    fn on_exit(&mut self) {
        if self.idle {
            eprintln!("launcher idle: frames drawn frames={}", self.drawn);
        }
        self.app.on_exit();
    }
}

/// Says how long the frames of a `--scroll` run took, from when each began to when the next
/// did: laying the page out, turning it into triangles and drawing them.
fn report_scroll(began: &[Instant]) {
    // The first frames lay everything out for the first time; they are not scrolling.
    let mut frames: Vec<f64> = began
        .windows(2)
        .skip(3)
        .map(|pair| pair[1].duration_since(pair[0]).as_secs_f64() * 1000.0)
        .collect();
    if frames.is_empty() {
        eprintln!("launcher list: too few frames to time (use --frames 60 or more)");
        return;
    }
    frames.sort_by(f64::total_cmp);
    let median = frames[frames.len() / 2];
    let worst = frames[frames.len() - 1];
    eprintln!(
        "launcher list: frames={} median_ms={median:.2} max_ms={worst:.2}",
        frames.len()
    );
}

fn run() -> Result<(), String> {
    let started = Instant::now();
    let Some(args) = parse_args()? else {
        return Ok(());
    };
    // Plain lines on the error stream: the start-up line a script times the start by, and
    // whatever goes wrong. `ACKEE_LOG` chooses what is logged, as in the engine's programs.
    let filter =
        std::env::var("ACKEE_LOG").unwrap_or_else(|_| "info,wgpu_hal=error,wgpu_core=error".into());
    let _ = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_new(filter)
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let registry = match &args.user_dir {
        Some(dir) => Registry::at(dir),
        None => Registry::open()?,
    };
    let (page, frames, exit_after) = (args.page, args.frames, args.exit_after);
    // Read on a thread of its own from here, while the window and its GPU device open.
    let preload = LauncherApp::preload(registry);
    let make = move |context: &egui::Context| {
        let mut app = LauncherApp::from_preload(context, preload);
        app.page = page;
        let done = Arc::new(AtomicBool::new(false));
        if let Some(seconds) = exit_after {
            let (done, context) = (done.clone(), context.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs_f64(seconds.max(0.0)));
                done.store(true, Ordering::Relaxed);
                context.request_repaint();
            });
        }
        Measured {
            app,
            frames,
            done,
            drawn: 0,
            idle: exit_after.is_some(),
            scrolled: None,
        }
    };

    if let Some(path) = &args.screenshot {
        let adapter = if args.software {
            OffscreenAdapter::Software
        } else {
            OffscreenAdapter::Any
        };
        let timings = args.scroll.then(|| Arc::new(Mutex::new(Vec::new())));
        // A few frames: the first lays out, and pictures arrive after it.
        let count = frames.unwrap_or(4) as u32;
        let image = shell::render_offscreen_on(adapter, args.size, args.scale, count, |context| {
            let mut measured = make(context);
            measured.frames = None;
            // A window never waits for an engine; a picture of a page does, so that it
            // shows the page and not its spinner.
            measured.app.settle(Duration::from_secs(20));
            measured.scrolled = timings.clone();
            measured
        })?;
        if let Some(timings) = &timings {
            report_scroll(&timings.lock().expect("the timings' lock"));
        }
        return image.save_png(path);
    }

    shell::run(
        ShellOptions {
            title: "Ackee Launcher".to_owned(),
            size: args.size,
            min_size: Some(MIN_SIZE),
            started: Some(started),
            ..Default::default()
        },
        make,
    )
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
