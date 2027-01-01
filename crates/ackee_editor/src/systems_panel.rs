//! The Systems panel (Phase 26): every loaded module's systems, one card each, with the stage
//! and the layer of it each runs in, what it reads and writes, what orders it, and how long its
//! last run took. The profiler shows each one too, under its label. Below them, the modules'
//! resources, whose fields set the value the scene starts each at (its `resources` map). Last,
//! every rule of the game's schedule (ADR 0156), the engine's and the modules', with a switch:
//! the scene's while editing, the running game's while playing.

use ackee_editor_core::{Editor, ModuleResourceRow, ModuleSystemRow, RuleRow};
use ackee_engine::reflect::FieldFlags;

use crate::theme;

pub fn show(ui: &mut egui::Ui, editor: &mut Editor) {
    let rows = editor.module_systems();
    let resources = editor.module_resources();
    let rules = editor.rules();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if rows.is_empty() && resources.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(
                        "No module declares systems. A system is a function a Rust or C++ \
                         module declares with its queries; see Data and systems in the book.",
                    )
                    .color(theme::TEXT_SECONDARY),
                );
            }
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
            if !rules.is_empty() {
                rules_section(ui, editor, &rules);
            }
        });
}

/// Every rule with its switch (ADR 0156).
fn rules_section(ui: &mut egui::Ui, editor: &mut Editor, rules: &[RuleRow]) {
    let playing = editor.state() != ackee_editor_core::PlayState::Editing;
    ui.add_space(6.0);
    egui::CollapsingHeader::new(
        egui::RichText::new(format!("Rules ({})", rules.len()))
            .strong()
            .color(theme::TEXT),
    )
    .id_salt("rules")
    .default_open(false)
    .show(ui, |ui| {
        ui.label(
            egui::RichText::new(if playing {
                "Switches the running game's rules; the scene is not changed."
            } else {
                "Switches what the scene starts each rule as (its `rules` map). Project-wide \
                 switches are `[rules]` in ackee.toml."
            })
            .small()
            .color(theme::TEXT_SECONDARY),
        );
        let mut stage = None;
        for rule in rules {
            if stage != Some(rule.stage) {
                stage = Some(rule.stage);
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!("{:?}", rule.stage))
                        .small()
                        .strong()
                        .color(theme::TEXT_SECONDARY),
                );
            }
            ui.horizontal(|ui| {
                let mut on = rule.on;
                let replaced = rule.replaced_by.is_some();
                let response = ui.add_enabled(!replaced, egui::Checkbox::new(&mut on, &rule.name));
                if response.changed() {
                    // Back to the project's switch when that is what the box now says.
                    let wanted = (on == rule.project_off || playing).then_some(on);
                    if let Err(error) = editor.set_rule(&rule.name, wanted) {
                        ackee_engine::core::log::warn!(%error, "cannot switch the rule");
                    }
                }
                let mut tags = Vec::new();
                match &rule.module {
                    Some(module) => tags.push(module.clone()),
                    None => tags.push("engine".to_owned()),
                }
                if let Some(by) = &rule.replaced_by {
                    tags.push(format!("replaced by {by}"));
                }
                if rule.project_off {
                    tags.push("off in [rules]".to_owned());
                }
                if rule.scene.is_some() && !playing {
                    tags.push("set in the scene".to_owned());
                }
                for tag in tags {
                    ui.label(egui::RichText::new(tag).small().color(theme::TEXT_TERTIARY));
                }
                if rule.scene.is_some()
                    && !playing
                    && ui
                        .small_button("reset")
                        .on_hover_text("Start it as the project does")
                        .clicked()
                    && let Err(error) = editor.set_rule(&rule.name, None)
                {
                    ackee_engine::core::log::warn!(%error, "cannot switch the rule");
                }
            });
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
            if !s.trigger.is_empty() {
                ui.label(
                    egui::RichText::new(format!("runs on: {}", s.trigger))
                        .small()
                        .color(theme::TEXT_SECONDARY),
                );
            }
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
