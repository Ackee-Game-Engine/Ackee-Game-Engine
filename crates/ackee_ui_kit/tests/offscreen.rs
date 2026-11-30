//! The shell draws a themed app with no window (Phase 93c): on a software adapter where the
//! machine has one, which is what CI has, and on its GPU otherwise.
//!
//! Skips (passes with a message) when there is no adapter at all, unless `ACKEE_REQUIRE_GPU=1`
//! is set, as the engine's other GPU tests do.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use ackee_ui_kit::icons::{self, Icon};
use ackee_ui_kit::shell::{self, OffscreenAdapter, ShellApp, ShellFrame};
use ackee_ui_kit::widgets::{self, ButtonKind};
use ackee_ui_kit::{Image, theme};

/// The color of the test's picture, and where the app draws it, in points.
const SWATCH: [u8; 4] = [10, 200, 30, 255];
const SWATCH_AT: egui::Rect =
    egui::Rect::from_min_max(egui::pos2(300.0, 200.0), egui::pos2(360.0, 260.0));

/// What the app saw, for the test to read once it has run.
#[derive(Default)]
struct Seen {
    frames: Cell<u64>,
    exited: Cell<bool>,
    window: RefCell<Option<egui::Rect>>,
    pixels_per_point: Cell<f32>,
}

/// A window with something of everything the kit has: both typefaces and the heavier cut, the
/// mark, icons, widgets, and a picture as a texture.
struct Sample {
    seen: Rc<Seen>,
    swatch: egui::TextureHandle,
    close_at: Option<u64>,
    text: String,
}

impl Sample {
    fn new(context: &egui::Context, seen: Rc<Seen>, close_at: Option<u64>) -> Self {
        let swatch = Image {
            size: [4, 4],
            rgba: SWATCH.repeat(16),
        };
        Self {
            seen,
            swatch: swatch.texture(context, "swatch"),
            close_at,
            text: String::new(),
        }
    }
}

impl ShellApp for Sample {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut ShellFrame) {
        assert_eq!(frame.index(), self.seen.frames.get());
        self.seen.frames.set(frame.index() + 1);
        *self.seen.window.borrow_mut() = Some(ui.max_rect());
        self.seen.pixels_per_point.set(ui.ctx().pixels_per_point());
        if self.close_at == Some(frame.index()) {
            frame.close();
        }
        // None of these has a window to reach; none may fail for the lack of one.
        frame.set_title("Sample");
        frame.repaint_after(std::time::Duration::from_secs(1));

        egui::Panel::top("bar")
            .exact_size(36.0)
            .frame(egui::Frame::NONE.fill(theme::WINDOW).inner_margin(8))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let (mark, _) =
                        ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
                    icons::paint_mark(ui.painter(), mark);
                    ui.label(
                        egui::RichText::new("Ackee Launcher")
                            .font(theme::semibold(14.0))
                            .color(theme::TEXT),
                    );
                    widgets::filter_field(ui, &mut self.text, "Search projects", 140.0);
                });
            });
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                widgets::button(ui, Some(Icon::Folder), "Open", ButtonKind::Normal);
                widgets::button(ui, Some(Icon::Plus), "New project", ButtonKind::Accent);
                widgets::chip(ui, true, "Rust");
                widgets::chip(ui, false, "C++");
                widgets::badge(ui, "3", theme::WARNING);
            });
            ui.label("Projects on this machine");
            ui.monospace("D:/games/my_game");
            ui.painter().image(
                self.swatch.id(),
                SWATCH_AT,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        });
    }

    fn on_exit(&mut self) {
        self.seen.exited.set(true);
    }
}

/// Draws the sample: on a software adapter if `software` asks and the machine has one, and
/// otherwise on whatever it has. `None` skips the test.
fn render(
    software: bool,
    size: [u32; 2],
    pixels_per_point: f32,
    frames: u32,
    seen: &Rc<Seen>,
    close_at: Option<u64>,
) -> Option<Image> {
    let make = |context: &egui::Context| Sample::new(context, seen.clone(), close_at);
    if software {
        let adapter = OffscreenAdapter::Software;
        match shell::render_offscreen_on(adapter, size, pixels_per_point, frames, make) {
            Ok(image) => return Some(image),
            Err(error) => eprintln!("drawing on the machine's GPU instead: {error}"),
        }
        *seen.window.borrow_mut() = None;
        seen.frames.set(0);
    }
    match shell::render_offscreen(size, pixels_per_point, frames, make) {
        Ok(image) => Some(image),
        Err(error)
            if error.contains("no suitable GPU adapter")
                && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
        {
            eprintln!("skipping GPU test: {error}");
            None
        }
        Err(error) => panic!("{error}"),
    }
}

fn save(image: &Image, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

fn close(a: [u8; 4], b: [u8; 4], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= tolerance)
}

#[test]
fn the_shell_draws_a_themed_frame_and_draws_it_the_same_twice() {
    let seen = Rc::new(Seen::default());
    let Some(first) = render(true, [480, 300], 1.0, 3, &seen, None) else {
        return;
    };
    save(&first, "ui_kit_shell.png");
    assert_eq!(first.size, [480, 300]);
    assert_eq!(first.rgba.len(), 480 * 300 * 4);
    assert_eq!(seen.frames.get(), 3);
    assert!(seen.exited.get(), "the app is told when the run ends");

    // The theme: the bar is the window color, the panel below it the panel color.
    let bar = first.pixel(470, 4);
    assert!(
        close(bar, theme::WINDOW.to_array(), 1),
        "the bar is {bar:?}, not the theme's window color"
    );
    let panel = first.pixel(470, 290);
    assert!(
        close(panel, theme::PANEL.to_array(), 1),
        "the panel is {panel:?}, not the theme's panel color"
    );
    // Not blank: text, icons and widgets put many colors on those two.
    let colors: std::collections::HashSet<[u8; 4]> = (0..300)
        .step_by(3)
        .flat_map(|y| (0..480).step_by(3).map(move |x| (x, y)))
        .map(|(x, y)| first.pixel(x, y))
        .collect();
    assert!(colors.len() > 40, "only {} colors drawn", colors.len());
    // A picture loaded through the context is drawn as itself.
    let swatch = first.pixel(330, 230);
    assert!(close(swatch, SWATCH, 2), "the swatch is {swatch:?}");
    // The mark's Rust leg is in the bar.
    let rust = theme::RUST.to_array();
    assert!(
        (0..36).any(|y| (0..40).any(|x| close(first.pixel(x, y), rust, 2))),
        "the mark is not in the bar"
    );

    let again = Rc::new(Seen::default());
    let second =
        render(true, [480, 300], 1.0, 3, &again, None).expect("the adapter was there a moment ago");
    assert!(first == second, "two runs drew different pictures");
}

#[test]
fn a_scale_draws_more_pixels_of_the_same_layout_and_close_ends_the_run() {
    let seen = Rc::new(Seen::default());
    // On whatever adapter opens first: the software one has had its turn above, and on
    // Windows it is the slowest to find.
    let Some(image) = render(false, [960, 600], 2.0, 5, &seen, Some(1)) else {
        return;
    };
    save(&image, "ui_kit_shell_2x.png");
    assert_eq!(image.size, [960, 600]);
    // The app laid out in points: the same 480 by 300 as at a scale of one.
    assert_eq!(seen.pixels_per_point.get(), 2.0);
    let window = seen.window.borrow().expect("the app drew");
    assert_eq!(window.size(), egui::vec2(480.0, 300.0));
    // Asked to close during its second frame, it was not drawn a third.
    assert_eq!(seen.frames.get(), 2);
    assert!(seen.exited.get());
    // And the picture is the layout at twice the size: the swatch is where it was, doubled.
    let swatch = image.pixel(660, 460);
    assert!(close(swatch, SWATCH, 2), "the swatch is {swatch:?}");
}

#[test]
fn a_picture_with_no_size_is_an_error() {
    let seen = Rc::new(Seen::default());
    let make = |context: &egui::Context| Sample::new(context, seen.clone(), None);
    assert!(shell::render_offscreen([0, 300], 1.0, 1, make).is_err());
    assert!(shell::render_offscreen([480, 300], 0.0, 1, make).is_err());
    assert_eq!(seen.frames.get(), 0);
}
