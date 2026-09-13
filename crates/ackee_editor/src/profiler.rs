//! The profiler panel: frame times and where the last frame's time went.

use std::time::Duration;

use ackee_engine::core::profile;
use egui::{Color32, RichText, Stroke};

use crate::app::UiState;

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    let mut recording = profile::is_enabled();
    let label = if recording { "Recording" } else { "Record" };
    ui.horizontal(|ui| {
        if ui
            .toggle_value(&mut recording, label)
            .on_hover_text(
                "Time every frame (engine systems, scripts per component type, render passes)",
            )
            .changed()
        {
            profile::set_enabled(recording);
        }
        if ui.button("Clear").clicked() {
            profile::clear();
        }
        if ui
            .button("Save Chrome trace")
            .on_hover_text("Open the file in chrome://tracing or ui.perfetto.dev")
            .clicked()
        {
            let path = std::env::temp_dir().join("ackee_profile.json");
            match profile::write_chrome_trace(&path) {
                Ok(()) => state.notify(format!("Saved {}", path.display())),
                Err(error) => state.error(format!("cannot save the trace: {error}")),
            }
        }
    });
    ui.separator();

    let frames = profile::frames();
    if frames.is_empty() {
        ui.label(RichText::new("Press Record to capture frames.").weak());
        return;
    }

    // Frame time graph: one bar per frame, with 16.7 ms and 33.3 ms guides.
    let height = 80.0;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, Color32::from_gray(20));
    let scale_ms = 50.0;
    let y_for = |ms: f32| rect.bottom() - (ms / scale_ms).min(1.0) * rect.height();
    for (ms, label) in [(16.7, "60 fps"), (33.3, "30 fps")] {
        let y = y_for(ms);
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            Stroke::new(1.0, Color32::from_white_alpha(40)),
        );
        painter.text(
            egui::pos2(rect.left() + 4.0, y - 2.0),
            egui::Align2::LEFT_BOTTOM,
            label,
            egui::FontId::proportional(10.0),
            Color32::from_white_alpha(90),
        );
    }
    let visible = frames.len().min(rect.width().max(1.0) as usize / 3);
    let bar = rect.width() / visible.max(1) as f32;
    for (i, frame) in frames[frames.len() - visible..].iter().enumerate() {
        let ms = frame.duration.as_secs_f32() * 1000.0;
        let color = if ms > 33.3 {
            Color32::from_rgb(230, 90, 80)
        } else if ms > 16.7 {
            Color32::from_rgb(230, 190, 80)
        } else {
            Color32::from_rgb(100, 200, 120)
        };
        let x = rect.left() + i as f32 * bar;
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x, y_for(ms)),
                egui::pos2(x + bar.max(1.0) - 1.0, rect.bottom()),
            ),
            0.0,
            color,
        );
    }

    let last = frames.last().expect("not empty");
    let average = frames.iter().map(|f| f.duration).sum::<Duration>()
        / u32::try_from(frames.len()).unwrap_or(u32::MAX);
    ui.label(format!(
        "Last frame {:.2} ms, average {:.2} ms over {} frames",
        last.duration.as_secs_f64() * 1000.0,
        average.as_secs_f64() * 1000.0,
        frames.len()
    ));
    ui.separator();

    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            egui::Grid::new("profile_totals")
                .num_columns(3)
                .striped(true)
                .show(ui, |ui| {
                    ui.label(RichText::new("Scope").strong());
                    ui.label(RichText::new("Time").strong());
                    ui.label(RichText::new("Calls").strong());
                    ui.end_row();
                    let frame_ms = last.duration.as_secs_f32().max(1e-6);
                    for (name, total, calls) in last.totals() {
                        let share = total.as_secs_f32() / frame_ms;
                        ui.horizontal(|ui| {
                            let (bar, _) = ui
                                .allocate_exact_size(egui::vec2(60.0, 10.0), egui::Sense::hover());
                            ui.painter().rect_filled(bar, 1.0, Color32::from_gray(40));
                            ui.painter().rect_filled(
                                egui::Rect::from_min_size(
                                    bar.min,
                                    egui::vec2(60.0 * share.min(1.0), 10.0),
                                ),
                                1.0,
                                Color32::from_rgb(110, 160, 255),
                            );
                            ui.label(name.as_ref());
                        });
                        ui.label(format!("{:.3} ms", total.as_secs_f64() * 1000.0));
                        ui.label(calls.to_string());
                        ui.end_row();
                    }
                });
        });
}
