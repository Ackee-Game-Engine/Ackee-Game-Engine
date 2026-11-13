//! The Systems panel (Phase 26): every loaded module's systems, one card each, with the stage
//! and the layer of it each runs in, what it reads and writes, what orders it, and how long its
//! last run took. The profiler shows each one too, under its label.

use ackee_editor_core::{Editor, ModuleSystemRow};

use crate::theme;

pub fn show(ui: &mut egui::Ui, editor: &mut Editor) {
    let rows = editor.module_systems();
    if rows.is_empty() {
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(
                "No module declares systems. A system is a function a Rust or C++ module \
                 declares with its queries; see Data and systems in the book.",
            )
            .color(theme::TEXT_SECONDARY),
        );
        return;
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut stage = "";
            for row in &rows {
                if row.summary.stage != stage {
                    stage = row.summary.stage;
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(stage).strong().color(theme::TEXT));
                }
                card(ui, row);
            }
        });
}

fn card(ui: &mut egui::Ui, row: &ModuleSystemRow) {
    let s = &row.summary;
    egui::Frame::new()
        .fill(theme::PANEL)
        .stroke(egui::Stroke::new(1.0, theme::LINE_SOFT))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&s.label).strong().color(theme::TEXT));
                let mut tags = Vec::new();
                if s.parallel {
                    tags.push("parallel");
                }
                if s.main_thread {
                    tags.push("main thread");
                }
                if s.commands {
                    tags.push("commands");
                }
                if s.predicted {
                    tags.push("predicted");
                }
                for tag in tags {
                    ui.label(egui::RichText::new(tag).small().color(theme::ACCENT));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let timing = if s.last_ms > 0.0 {
                        format!(
                            "{:.3} ms ({:.0} fps) \u{b7} {} rows",
                            s.last_ms,
                            1000.0 / s.last_ms,
                            s.last_rows
                        )
                    } else {
                        "not run yet".to_owned()
                    };
                    ui.label(
                        egui::RichText::new(timing)
                            .small()
                            .color(theme::TEXT_SECONDARY),
                    );
                    if let Some((layer, count)) = row.layer {
                        ui.label(
                            egui::RichText::new(format!("layer {} of {count}", layer + 1))
                                .small()
                                .color(theme::TEXT_SECONDARY),
                        );
                    }
                });
            });
            for (i, query) in s.queries.iter().enumerate() {
                ui.label(
                    egui::RichText::new(format!("query {i}: {}", query.join(", ")))
                        .small()
                        .color(theme::TEXT_SECONDARY),
                );
            }
            if !s.resources.is_empty() {
                ui.label(
                    egui::RichText::new(format!("resources: {}", s.resources.join(", ")))
                        .small()
                        .color(theme::TEXT_SECONDARY),
                );
            }
            let mut order = Vec::new();
            if !s.after.is_empty() {
                order.push(format!("after {}", s.after.join(", ")));
            }
            if !s.before.is_empty() {
                order.push(format!("before {}", s.before.join(", ")));
            }
            if !order.is_empty() {
                ui.label(
                    egui::RichText::new(order.join("; "))
                        .small()
                        .color(theme::TEXT_TERTIARY),
                );
            }
        });
    ui.add_space(4.0);
}
