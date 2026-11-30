//! The smallest program on the kit's shell: a window of themed widgets, and the tool the
//! shell's start and its idle behaviour are measured with.
//!
//! ```text
//! cargo run -p ackee_ui_kit --example shell_hello [--release] -- [options]
//!     --frames N            draw N frames one after another and exit (the start-up measure:
//!                           the shell logs `shell start-up: first frame presented`)
//!     --exit-after SECONDS  sleep, and have a worker thread wake the window to close it
//!                           (the idle measure: `frames drawn` stays small however long)
//!     --exercise            resize, retitle, minimise and restore the window from the app,
//!                           then exit and say what sizes it saw (a smoke test of a backend)
//!     --screenshot FILE     draw without a window and write a PNG instead
//!     --software            with --screenshot: on a software adapter only
//! ```
//! `WGPU_BACKEND` names the backend, as everywhere else in the engine.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ackee_ui_kit::icons::{self, Icon};
use ackee_ui_kit::shell::{self, OffscreenAdapter, ShellApp, ShellFrame, ShellOptions};
use ackee_ui_kit::widgets::{self, ButtonKind};
use ackee_ui_kit::{Image, theme};

struct Hello {
    /// Close after this many frames, asking for each next one straight away.
    frames: Option<u64>,
    /// A worker thread sets this, and wakes the window so that it is seen.
    done: Arc<AtomicBool>,
    drawn: Arc<AtomicU64>,
    search: String,
    filter: usize,
    view: usize,
    snap: bool,
    logo: egui::TextureHandle,
    /// `--exercise`: what the window has been put through, for the line printed at the end.
    exercise: Option<Exercise>,
}

/// A window resized, retitled, minimised and brought back by its own app.
#[derive(Default)]
struct Exercise {
    sizes: Vec<[u32; 2]>,
    minimised_frames: u32,
}

impl Exercise {
    const FRAMES: u64 = 150;

    fn step(&mut self, drawn: u64, ui: &egui::Ui, frame: &mut ShellFrame) {
        let size = ui.max_rect().size();
        let size = [size.x.round() as u32, size.y.round() as u32];
        if self.sizes.last() != Some(&size) {
            self.sizes.push(size);
        }
        if ui.ctx().input(|input| input.viewport().minimized) == Some(true) {
            // Frames go on behind a minimised window, ten a second and unpresented, so the
            // app can bring itself back.
            self.minimised_frames += 1;
            if self.minimised_frames == 5 {
                frame.focus();
            }
        }
        match drawn {
            30 => ui
                .ctx()
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(900.0, 520.0))),
            60 => frame.set_title("Ackee UI kit, exercised"),
            90 => frame.minimize(),
            _ => {}
        }
    }
}

impl Hello {
    fn new(context: &egui::Context, frames: Option<u64>, drawn: Arc<AtomicU64>) -> Self {
        Self {
            frames,
            exercise: None,
            done: Arc::default(),
            drawn,
            search: String::new(),
            filter: 0,
            view: 0,
            snap: true,
            // A picture shown as the launcher will show a project's: decoded, then a texture.
            logo: ackee_ui_kit::image::window_icon()
                .unwrap_or(Image {
                    size: [1, 1],
                    rgba: vec![0; 4],
                })
                .texture(context, "window icon"),
        }
    }
}

impl ShellApp for Hello {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut ShellFrame) {
        let drawn = self.drawn.fetch_add(1, Ordering::Relaxed) + 1;
        if self.done.load(Ordering::Relaxed) || self.frames.is_some_and(|frames| drawn >= frames) {
            frame.close();
        } else if self.frames.is_some() {
            ui.ctx().request_repaint();
        }
        if let Some(exercise) = &mut self.exercise {
            exercise.step(drawn, ui, frame);
        }

        egui::Panel::top("hello_bar")
            .exact_size(40.0)
            .frame(egui::Frame::NONE.fill(theme::WINDOW).inner_margin(8))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let (mark, _) =
                        ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
                    icons::paint_mark(ui.painter(), mark);
                    ui.label(
                        egui::RichText::new("Ackee UI kit")
                            .font(theme::semibold(14.0))
                            .color(theme::TEXT),
                    );
                    ui.add_space(12.0);
                    widgets::filter_field(ui, &mut self.search, "Search", 180.0);
                    widgets::segmented(ui, &mut self.view, &[(0, "Grid"), (1, "Rows")]);
                    widgets::icon_toggle(ui, &mut self.snap, Icon::Magnet, "Snap");
                    if widgets::icon_button(ui, Icon::Close, "Close").clicked() {
                        frame.close();
                    }
                });
            });
        egui::Panel::bottom("hello_status")
            .exact_size(24.0)
            .frame(egui::Frame::NONE.fill(theme::WINDOW).inner_margin(4))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    widgets::dot(ui, theme::OK);
                    ui.label(
                        egui::RichText::new(format!("frames drawn: {drawn}"))
                            .monospace()
                            .color(theme::TEXT_TERTIARY),
                    );
                });
            });
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                for (index, label) in ["All", "Rust", "C++", "Graphs"].into_iter().enumerate() {
                    if widgets::chip(ui, self.filter == index, label).clicked() {
                        self.filter = index;
                    }
                }
                widgets::badge(ui, "12", theme::WARNING);
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                widgets::button(ui, Some(Icon::Folder), "Open", ButtonKind::Normal);
                widgets::button(ui, Some(Icon::Plus), "New project", ButtonKind::Accent);
                widgets::button(
                    ui,
                    Some(Icon::Play),
                    "Run",
                    ButtonKind::Solid(theme::PLAY, theme::ON_PLAY),
                );
                widgets::button(ui, None, "Quiet", ButtonKind::Quiet);
                if widgets::button(ui, None, "Minimise", ButtonKind::Normal).clicked() {
                    frame.minimize();
                }
            });
            ui.add_space(6.0);
            widgets::card(
                ui,
                "hello_card",
                Icon::Cube,
                theme::BLUE,
                "A project",
                Some(("RUST", theme::RUST)),
                |ui| widgets::kebab_menu(ui, |ui| drop(ui.button("Show in Explorer"))),
                |ui| {
                    ui.horizontal(|ui| {
                        ui.image((self.logo.id(), egui::vec2(48.0, 48.0)));
                        ui.vertical(|ui| {
                            ui.label("Body text in Hanken Grotesk.");
                            ui.monospace("D:/games/my_game  0123456789");
                            ui.weak("Captions are dimmer.");
                        });
                    });
                },
            );
            widgets::empty_state(
                ui,
                Icon::Search,
                "Nothing here yet",
                "The window sleeps until something happens.",
            );
        });
    }

    fn on_exit(&mut self) {
        if let Some(exercise) = &self.exercise {
            println!(
                "exercise: sizes seen {:?}, frames behind the minimised window {}",
                exercise.sizes, exercise.minimised_frames
            );
        }
    }
}

struct Arguments {
    frames: Option<u64>,
    exit_after: Option<f64>,
    exercise: bool,
    screenshot: Option<String>,
    software: bool,
}

fn arguments() -> Result<Arguments, String> {
    let mut parsed = Arguments {
        frames: None,
        exit_after: None,
        exercise: false,
        screenshot: None,
        software: false,
    };
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        let mut value = || {
            arguments
                .next()
                .ok_or_else(|| format!("{argument} needs a value"))
        };
        match argument.as_str() {
            "--frames" => parsed.frames = Some(value()?.parse().map_err(|e| format!("{e}"))?),
            "--exit-after" => {
                parsed.exit_after = Some(value()?.parse().map_err(|e| format!("{e}"))?);
            }
            "--exercise" => {
                parsed.exercise = true;
                parsed.frames = Some(Exercise::FRAMES);
            }
            "--screenshot" => parsed.screenshot = Some(value()?),
            "--software" => parsed.software = true,
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(parsed)
}

fn main() -> Result<(), String> {
    let started = Instant::now();
    // Plain text, so that a script timing the start can read the line. `RUST_LOG` chooses what
    // is logged (`RUST_LOG=ackee_ui_kit=debug` says where the device's time went); without it,
    // the shell's lines and none of the GPU drivers' chatter.
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,wgpu_hal=error"));
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_env_filter(filter)
        .init();
    let arguments = arguments()?;
    let drawn = Arc::new(AtomicU64::new(0));

    if let Some(path) = &arguments.screenshot {
        let adapter = match arguments.software {
            true => OffscreenAdapter::Software,
            false => OffscreenAdapter::Any,
        };
        let frames = arguments.frames.unwrap_or(3) as u32;
        let image = shell::render_offscreen_on(adapter, [720, 420], 1.0, frames, |context| {
            Hello::new(context, None, drawn.clone())
        })?;
        return image.save_png(path);
    }

    let options = ShellOptions {
        title: "Ackee UI kit".to_owned(),
        size: [720, 420],
        min_size: Some([480, 320]),
        started: Some(started),
        ..Default::default()
    };
    let counter = drawn.clone();
    shell::run(options, move |context| {
        let mut app = Hello::new(context, arguments.frames, counter);
        app.exercise = arguments.exercise.then(Exercise::default);
        if let Some(seconds) = arguments.exit_after {
            // The other way a frame comes about: a thread that is not the window's asks.
            let (done, context) = (app.done.clone(), context.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs_f64(seconds.max(0.0)));
                done.store(true, Ordering::Relaxed);
                context.request_repaint();
            });
        }
        app
    })?;
    println!("frames drawn: {}", drawn.load(Ordering::Relaxed));
    Ok(())
}
