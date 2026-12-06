//! The trace timeline (Phase 85a): a capture's frames on a timeline, a track a thread with the
//! GPU, asset loads and network messages below, zoomed with the wheel and panned by dragging;
//! scopes searched by name; and two captures compared scope by scope.
//!
//! A capture is the editor's own (Record, then Capture), or a file: a game's `--trace`, the
//! console's `trace.save` or a hitch capture (`.ackt`). The zoom and the comparison are
//! `ackee_core::trace`'s, tested there.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

use ackee_engine::core::profile::GPU_THREAD;
use ackee_engine::core::trace::{self, Capture, Direction, Hit, TimelineView};
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};

use crate::app::UiState;
use crate::theme;
use crate::widgets::{self, ButtonKind};

const ROW: f32 = 16.0;
const TRACK_GAP: f32 = 6.0;
const LABEL_WIDTH: f32 = 120.0;

#[derive(Default)]
struct Timeline {
    capture: Option<Capture>,
    /// The second capture, for comparison.
    other: Option<Capture>,
    view: Option<TimelineView>,
    path: String,
    other_path: String,
    search: String,
    hits: Vec<Hit>,
    hit: usize,
    compare_open: bool,
}

thread_local! {
    static STATE: RefCell<Timeline> = RefCell::new(Timeline::default());
}

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    STATE.with(|timeline| panel(ui, state, &mut timeline.borrow_mut()));
}

fn load(path: &str) -> Result<Capture, String> {
    Capture::load(&PathBuf::from(path.trim())).map_err(|e| format!("cannot read {path}: {e}"))
}

fn panel(ui: &mut egui::Ui, state: &mut UiState, t: &mut Timeline) {
    ui.horizontal(|ui| {
        let recording = trace::is_recording();
        let kind = if recording {
            ButtonKind::Solid(theme::STOP, Color32::WHITE)
        } else {
            ButtonKind::Normal
        };
        if widgets::button(
            ui,
            None,
            if recording { "Recording" } else { "Record" },
            kind,
        )
        .on_hover_text("Keep the editor's last seconds of frames, loads and messages")
        .clicked()
        {
            trace::set_recording(!recording);
        }
        if widgets::button(ui, None, "Capture", ButtonKind::Normal)
            .on_hover_text("Show what the recording holds now")
            .clicked()
        {
            set_capture(t, trace::capture());
        }
        ui.separator();
        ui.add(
            egui::TextEdit::singleline(&mut t.path)
                .hint_text("trace.ackt")
                .desired_width(220.0),
        );
        if widgets::button(ui, None, "Open", ButtonKind::Quiet).clicked() {
            match load(&t.path) {
                Ok(capture) => set_capture(t, capture),
                Err(error) => state.error(error),
            }
        }
        if widgets::button(ui, None, "Save", ButtonKind::Quiet).clicked()
            && let Some(capture) = &t.capture
        {
            let path = if t.path.trim().is_empty() {
                std::env::temp_dir().join("ackee_trace.ackt")
            } else {
                PathBuf::from(t.path.trim())
            };
            match capture.save(&path) {
                Ok(()) => state.notify(format!("Saved {}", path.display())),
                Err(error) => state.error(format!("cannot save the trace: {error}")),
            }
        }
        if widgets::button(ui, None, "Export JSON", ButtonKind::Quiet)
            .on_hover_text("Chrome trace JSON, for chrome://tracing or ui.perfetto.dev")
            .clicked()
            && let Some(capture) = &t.capture
        {
            let path = std::env::temp_dir().join("ackee_trace.json");
            match std::fs::write(&path, trace::chrome_trace_json(capture)) {
                Ok(()) => state.notify(format!("Saved {}", path.display())),
                Err(error) => state.error(format!("cannot save the trace: {error}")),
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label("Compare with");
        ui.add(
            egui::TextEdit::singleline(&mut t.other_path)
                .hint_text("other.ackt")
                .desired_width(220.0),
        );
        if widgets::button(ui, None, "Open B", ButtonKind::Quiet).clicked() {
            match load(&t.other_path) {
                Ok(capture) => {
                    t.other = Some(capture);
                    t.compare_open = true;
                }
                Err(error) => state.error(error),
            }
        }
        ui.separator();
        let changed = widgets::filter_field(ui, &mut t.search, "Search scopes", 180.0).changed();
        if changed {
            t.hits = t
                .capture
                .as_ref()
                .map(|c| trace::search(c, &t.search))
                .unwrap_or_default();
            t.hit = 0;
        }
        if !t.hits.is_empty() {
            ui.label(format!("{} of {}", t.hit + 1, t.hits.len()));
            if widgets::button(ui, None, "Next", ButtonKind::Quiet).clicked() {
                t.hit = (t.hit + 1) % t.hits.len();
                focus_hit(t);
            }
        }
    });
    let Some(capture) = &t.capture else {
        ui.weak("No capture: Record and Capture the editor's own frames, or open a trace file.");
        return;
    };
    ui.weak(trace::describe(capture));
    if t.compare_open
        && let Some(other) = &t.other
    {
        compare(ui, capture, other, &mut t.compare_open);
    }
    let view = t.view.get_or_insert_with(|| TimelineView::whole(capture));
    let hits: Vec<Hit> = t.hits.clone();
    draw(ui, capture, view, &hits);
}

fn set_capture(t: &mut Timeline, capture: Capture) {
    t.view = Some(TimelineView::whole(&capture));
    t.hits = trace::search(&capture, &t.search);
    t.hit = 0;
    t.capture = Some(capture);
}

fn focus_hit(t: &mut Timeline) {
    let (Some(capture), Some(hit)) = (&t.capture, t.hits.get(t.hit)) else {
        return;
    };
    let scope = &capture.frames[hit.frame].frame.scopes[hit.scope];
    if let Some(view) = &mut t.view {
        view.frame(scope.start.as_secs_f64(), scope.duration.as_secs_f64());
    }
}

fn compare(ui: &mut egui::Ui, a: &Capture, b: &Capture, open: &mut bool) {
    egui::CollapsingHeader::new("Comparison (A: this capture, B: the other)")
        .default_open(true)
        .show(ui, |ui| {
            if ui.small_button("Close").clicked() {
                *open = false;
            }
            egui::Grid::new("trace_compare")
                .striped(true)
                .show(ui, |ui| {
                    ui.strong("Scope");
                    ui.strong("A ms/frame");
                    ui.strong("B ms/frame");
                    ui.strong("Change");
                    ui.end_row();
                    for row in trace::compare(a, b).into_iter().take(30) {
                        let name = if row.gpu {
                            format!("[gpu] {}", row.name)
                        } else {
                            row.name.clone()
                        };
                        ui.label(name);
                        ui.label(format!("{:.3}", row.a_ms));
                        ui.label(format!("{:.3}", row.b_ms));
                        let delta = row.delta_ms();
                        let color = if delta > 0.0 {
                            Color32::from_rgb(230, 110, 100)
                        } else {
                            Color32::from_rgb(110, 200, 120)
                        };
                        let percent = row
                            .delta_percent()
                            .map_or("new".to_owned(), |p| format!("{p:+.1}%"));
                        ui.colored_label(color, format!("{delta:+.3} ms ({percent})"));
                        ui.end_row();
                    }
                });
        });
}

/// A stable colour for a name.
fn color_of(name: &str) -> Color32 {
    let hash = name.bytes().fold(2166136261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16777619)
    });
    let hue = (hash % 360) as f32 / 360.0;
    egui::ecolor::Hsva::new(hue, 0.45, 0.75, 1.0).into()
}

fn draw(ui: &mut egui::Ui, capture: &Capture, view: &mut TimelineView, hits: &[Hit]) {
    // Tracks: each CPU thread with its depth, then the GPU, loads and messages.
    let mut depths: BTreeMap<u64, u32> = BTreeMap::new();
    for frame in &capture.frames {
        for scope in &frame.frame.scopes {
            let depth = depths.entry(scope.thread).or_default();
            *depth = (*depth).max(scope.depth + 1);
        }
    }
    let names: BTreeMap<u64, &str> = capture
        .threads
        .iter()
        .map(|(id, name)| (*id, name.as_str()))
        .collect();
    let loads = capture.frames.iter().any(|f| !f.loads.is_empty());
    let net = capture.frames.iter().any(|f| !f.net.is_empty());
    let mut tracks: Vec<(String, u64, u32)> = depths
        .iter()
        .map(|(thread, depth)| {
            let name = match *thread {
                GPU_THREAD => "GPU".to_owned(),
                id => names
                    .get(&id)
                    .map_or_else(|| format!("thread {id}"), |n| (*n).to_owned()),
            };
            (name, *thread, *depth)
        })
        .collect();
    tracks.sort_by_key(|(_, thread, _)| (*thread == GPU_THREAD, *thread));
    if loads {
        tracks.push(("loads".into(), u64::MAX - 1, 1));
    }
    if net {
        tracks.push(("net".into(), u64::MAX, 1));
    }
    // The device's counters (Phase 100A22), each a line under the tracks.
    let counters = trace::counter_ranges(capture);
    let height: f32 = 18.0
        + tracks
            .iter()
            .map(|(_, _, depth)| *depth as f32 * ROW + TRACK_GAP)
            .sum::<f32>()
        + counters.len() as f32 * (ROW * 1.5 + TRACK_GAP);
    let width = ui.available_width();
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, height.max(80.0)), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);
    let lane = Rect::from_min_max(Pos2::new(rect.left() + LABEL_WIDTH, rect.top()), rect.max);

    // Zoom about the pointer with the wheel; pan by dragging.
    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0
            && let Some(pointer) = response.hover_pos()
        {
            let at = f64::from((pointer.x - lane.left()) / lane.width());
            view.zoom(f64::from((scroll * 0.01).exp()), at);
        }
    }
    if response.dragged() {
        view.pan(-f64::from(response.drag_delta().x / lane.width()));
    }
    if response.double_clicked() {
        *view = TimelineView::whole(capture);
    }
    let x_of = |seconds: f64| lane.left() + (view.x_of(seconds) as f32) * lane.width();

    // Frame markers and their numbers.
    let font = FontId::monospace(10.0);
    for frame in &capture.frames {
        let x = x_of(frame.frame.start.as_secs_f64());
        if (lane.left()..=lane.right()).contains(&x) {
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(1.0, ui.visuals().weak_text_color().gamma_multiply(0.4)),
            );
            painter.text(
                Pos2::new(x + 2.0, rect.top() + 2.0),
                Align2::LEFT_TOP,
                format!(
                    "{} ({:.2} ms)",
                    frame.frame.index,
                    frame.frame.duration.as_secs_f64() * 1000.0
                ),
                font.clone(),
                ui.visuals().weak_text_color(),
            );
        }
    }

    let highlighted: std::collections::HashSet<(usize, usize)> =
        hits.iter().map(|h| (h.frame, h.scope)).collect();
    let pointer = response.hover_pos();
    let mut tooltip: Option<String> = None;
    let mut y = rect.top() + 18.0;
    for (name, thread, depth) in &tracks {
        painter.text(
            Pos2::new(rect.left() + 4.0, y + 2.0),
            Align2::LEFT_TOP,
            name,
            FontId::proportional(11.0),
            ui.visuals().text_color(),
        );
        let track_height = *depth as f32 * ROW;
        let mut bar = |start: f64, duration: f64, row: u32, label: &str, color: Color32| {
            let x0 = x_of(start).max(lane.left());
            let x1 = x_of(start + duration).min(lane.right());
            if x1 < lane.left() || x0 > lane.right() {
                return;
            }
            let r = Rect::from_min_max(
                Pos2::new(x0, y + row as f32 * ROW),
                Pos2::new(x1.max(x0 + 1.0), y + (row + 1) as f32 * ROW - 1.0),
            );
            painter.rect_filled(r, 2.0, color);
            if r.width() > 40.0 {
                painter.text(
                    r.left_center() + Vec2::new(3.0, 0.0),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(10.0),
                    Color32::BLACK,
                );
            }
            if pointer.is_some_and(|p| r.contains(p)) {
                tooltip = Some(format!("{label}: {:.3} ms", duration * 1000.0));
            }
        };
        for (f, frame) in capture.frames.iter().enumerate() {
            match *thread {
                t if t == u64::MAX - 1 => {
                    for load in &frame.loads {
                        let color = if load.ok {
                            Color32::from_rgb(120, 170, 230)
                        } else {
                            Color32::from_rgb(230, 110, 100)
                        };
                        bar(
                            load.start.as_secs_f64(),
                            load.duration.as_secs_f64(),
                            0,
                            &format!("{} ({} KB)", load.path, load.bytes / 1024),
                            color,
                        );
                    }
                }
                t if t == u64::MAX => {
                    for message in &frame.net {
                        let x = x_of(message.time.as_secs_f64());
                        if (lane.left()..=lane.right()).contains(&x) {
                            let color = match message.direction {
                                Direction::Sent => Color32::from_rgb(240, 190, 90),
                                Direction::Received => Color32::from_rgb(140, 210, 140),
                            };
                            painter.line_segment(
                                [Pos2::new(x, y), Pos2::new(x, y + ROW - 1.0)],
                                Stroke::new(1.5, color),
                            );
                        }
                    }
                }
                _ => {
                    for (s, scope) in frame.frame.scopes.iter().enumerate() {
                        if scope.thread != *thread {
                            continue;
                        }
                        let mut color = color_of(&scope.name);
                        if !highlighted.is_empty() {
                            color = if highlighted.contains(&(f, s)) {
                                Color32::from_rgb(255, 220, 80)
                            } else {
                                color.gamma_multiply(0.35)
                            };
                        }
                        bar(
                            scope.start.as_secs_f64(),
                            scope.duration.as_secs_f64(),
                            scope.depth,
                            &scope.name,
                            color,
                        );
                    }
                }
            }
        }
        y += track_height + TRACK_GAP;
    }
    for (name, range) in &counters {
        let (low, high, _) = *range;
        let track_height = ROW * 1.5;
        painter.text(
            Pos2::new(rect.left() + 4.0, y + 2.0),
            Align2::LEFT_TOP,
            name.strip_prefix("device.").unwrap_or(name),
            FontId::proportional(11.0),
            ui.visuals().text_color(),
        );
        let y_of = |value: i64| {
            let share = (value - low) as f32 / (high - low).max(1) as f32;
            y + track_height - 2.0 - share * (track_height - 4.0)
        };
        let stroke = Stroke::new(1.5, color_of(name));
        let mut last: Option<Pos2> = None;
        for frame in &capture.frames {
            for counter in frame.counters.iter().filter(|c| &c.name == name) {
                let x = x_of(frame.frame.start.as_secs_f64()).clamp(lane.left(), lane.right());
                let at = Pos2::new(x, y_of(counter.value));
                if let Some(before) = last {
                    painter.line_segment([before, Pos2::new(x, before.y)], stroke);
                    painter.line_segment([Pos2::new(x, before.y), at], stroke);
                }
                last = Some(at);
            }
        }
        if let Some(before) = last {
            painter.line_segment([before, Pos2::new(lane.right(), before.y)], stroke);
        }
        let row = Rect::from_min_max(
            Pos2::new(lane.left(), y),
            Pos2::new(lane.right(), y + track_height),
        );
        if pointer.is_some_and(|p| row.contains(p)) {
            tooltip = Some(trace::describe_counter(name, *range));
        }
        y += track_height + TRACK_GAP;
    }
    if let Some(text) = tooltip {
        response.on_hover_text(text);
    }
}
