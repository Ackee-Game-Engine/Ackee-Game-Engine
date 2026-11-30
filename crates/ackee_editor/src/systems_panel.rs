//! The Systems panel (Phase 26): every loaded module's systems, one card each, with the stage
//! and the layer of it each runs in, what it reads and writes, what orders it, and how long its
//! last run took. The profiler shows each one too, under its label. Below them, the modules'
//! resources, whose fields set the value the scene starts each at (its `resources` map).

use ackee_editor_core::{Editor, ModuleResourceRow, ModuleSystemRow};
use ackee_engine::reflect::FieldFlags;

use crate::theme;

pub fn show(ui: &mut egui::Ui, editor: &mut Editor) {
    let rows = editor.module_systems();
    let resources = editor.module_resources();
    if rows.is_empty() && resources.is_empty() {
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
            if !resources.is_empty() {
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Resources").strong().color(theme::TEXT));
                for resource in &resources {
                    resource_card(ui, editor, resource);
                }
            }
        });
}

/// A module resource: each visible field, edited as the value the scene starts it at.
fn resource_card(ui: &mut egui::Ui, editor: &mut Editor, resource: &ModuleResourceRow) {
    egui::Frame::new()
        .fill(theme::PANEL)
        .stroke(egui::Stroke::new(1.0, theme::LINE_SOFT))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(&resource.name)
                        .strong()
                        .color(theme::TEXT),
                );
                if resource.replicated {
                    ui.label(
                        egui::RichText::new("replicated")
                            .small()
                            .color(theme::ACCENT),
                    );
                }
            });
            let id = ui.id().with(("resource", &resource.name));
            egui::Grid::new(id).num_columns(2).show(ui, |ui| {
                for (field, value, set) in &resource.fields {
                    if field.meta.flags.contains(FieldFlags::HIDDEN) {
                        continue;
                    }
                    let label = egui::RichText::new(&field.name);
                    let label = if *set { label.strong() } else { label };
                    let origin = if *set {
                        "set in the scene"
                    } else {
                        "the module's default"
                    };
                    ui.label(label)
                        .on_hover_text(format!("{}, {origin}", field.ty));
                    let mut edited = value.clone();
                    let root = editor.asset_root().to_owned();
                    if crate::inspector::plain_value_widget(
                        ui,
                        &root,
                        &field.ty,
                        &field.meta,
                        &mut edited,
                    ) {
                        let result = ackee_engine::scene::format::PropertyLiteral::from_value(
                            &edited, &field.ty,
                        )
                        .ok_or_else(|| format!("`{}` cannot be stored in a scene", field.name))
                        .and_then(|literal| {
                            editor.set_scene_resource(&resource.name, &field.name, literal)
                        });
                        if let Err(error) = result {
                            ackee_engine::core::log::warn!(%error, "cannot set the resource");
                        }
                    }
                    ui.end_row();
                }
            });
        });
    ui.add_space(4.0);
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
