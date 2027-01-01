//! The Systems panel (Phase 26): every loaded module's systems, one card each, with the stage
//! and the layer of it each runs in, what it reads and writes, what orders it, and how long its
//! last run took. The profiler shows each one too, under its label. Below them, the modules'
//! resources, whose fields set the value the scene starts each at (its `resources` map). Last,
//! every rule of the game's schedule (ADR 0156), the engine's and the modules', with a switch:
//! the scene's while editing, the running game's while playing. Above it, the rules the scene's
//! rules file declares (ADR 0159), which are added, edited and removed here.

use ackee_editor_core::{Editor, ModuleResourceRow, ModuleSystemRow, RuleRow};
use ackee_engine::reflect::{FieldFlags, PropertyValue, TypeDesc};
use ackee_engine::scene::format::PropertyLiteral;
use ackee_engine::scene::rules_file::{RuleDesc, RuleStage, RuleTrigger};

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
            data_rules_section(ui, editor);
            if !rules.is_empty() {
                rules_section(ui, editor, &rules);
            }
        });
}

/// A data rule being written: the rule, the one it replaces, and its lists as text.
#[derive(Clone, Default)]
struct RuleDraft {
    replaces: Option<String>,
    rule: RuleDesc,
    with: String,
    without: String,
    before: String,
    after: String,
    error: Option<String>,
}

impl RuleDraft {
    fn of(rule: &RuleDesc) -> Self {
        Self {
            replaces: Some(rule.name.clone()),
            with: rule.with.join(", "),
            without: rule.without.join(", "),
            before: rule.before.join(", "),
            after: rule.after.join(", "),
            rule: rule.clone(),
            error: None,
        }
    }

    fn finished(&self) -> RuleDesc {
        let list = |text: &str| -> Vec<String> {
            text.split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect()
        };
        RuleDesc {
            name: self.rule.name.trim().to_owned(),
            with: list(&self.with),
            without: list(&self.without),
            before: list(&self.before),
            after: list(&self.after),
            ..self.rule.clone()
        }
    }
}

/// The rules of the scene's rules file (ADR 0159), each with what is wrong with it, and the one
/// being written.
fn data_rules_section(ui: &mut egui::Ui, editor: &mut Editor) {
    let playing = editor.state() != ackee_editor_core::PlayState::Editing;
    let id = egui::Id::new("data rule draft");
    let mut draft: Option<RuleDraft> = ui.data(|d| d.get_temp(id));
    let small = |text: String| egui::RichText::new(text).small();
    ui.add_space(6.0);
    ui.label(
        egui::RichText::new("Data rules")
            .strong()
            .color(theme::TEXT),
    );
    let file = editor.rules_file().map_or_else(
        || "No rules file yet; the first rule makes one beside the scene.".to_owned(),
        str::to_owned,
    );
    ui.label(small(file).color(theme::TEXT_SECONDARY));
    match editor.data_rules() {
        Ok(rows) => {
            for row in rows {
                let rule = &row.desc;
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(&rule.name).color(theme::TEXT));
                    let when = match &rule.on {
                        RuleTrigger::EveryRun => format!("every {:?}", rule.stage),
                        RuleTrigger::Event(name) => format!("on {name}"),
                        RuleTrigger::Added(name) => format!("when {name} is added"),
                        RuleTrigger::Changed(name) => format!("when {name} changes"),
                        RuleTrigger::Removed(name) => format!("when {name} is removed"),
                    };
                    ui.label(small(format!("{when}: {}", rule.call)).color(theme::TEXT_SECONDARY));
                    if let Some(calls) = row.calls {
                        ui.label(small(format!("{calls} calls")).color(theme::TEXT_TERTIARY));
                    }
                    if !playing && ui.small_button("edit").clicked() {
                        draft = Some(RuleDraft::of(rule));
                    }
                    if !playing
                        && ui.small_button("remove").clicked()
                        && let Err(error) = editor.remove_data_rule(&rule.name)
                    {
                        ackee_engine::core::log::warn!(%error, "cannot remove the rule");
                    }
                });
                if let Some(problem) = &row.problem {
                    ui.label(
                        small(format!("does not run: {problem}")).color(ui.visuals().warn_fg_color),
                    );
                }
            }
        }
        Err(error) => {
            ui.label(small(error).color(ui.visuals().error_fg_color));
        }
    }
    if !playing {
        match &mut draft {
            None => {
                if ui.small_button("Add rule").clicked() {
                    draft = Some(RuleDraft::default());
                }
            }
            Some(open) => {
                if !rule_form(ui, editor, open) {
                    draft = None;
                }
            }
        }
    }
    ui.data_mut(|d| match draft {
        Some(draft) => {
            d.insert_temp(id, draft);
        }
        None => d.remove::<RuleDraft>(id),
    });
}

/// The fields of the rule being written. False once it is saved or given up.
fn rule_form(ui: &mut egui::Ui, editor: &mut Editor, draft: &mut RuleDraft) -> bool {
    let mut open = true;
    let functions = editor.rule_functions();
    let root = editor.asset_root().to_owned();
    egui::Grid::new("data rule form")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("Name");
            ui.text_edit_singleline(&mut draft.rule.name);
            ui.end_row();

            ui.label("Runs");
            ui.horizontal(|ui| {
                trigger_widget(ui, &mut draft.rule.on);
                egui::ComboBox::from_id_salt("data rule stage")
                    .selected_text(format!("{:?}", draft.rule.stage))
                    .show_ui(ui, |ui| {
                        for stage in RuleStage::ALL {
                            ui.selectable_value(&mut draft.rule.stage, stage, format!("{stage:?}"));
                        }
                    });
            });
            ui.end_row();

            for (label, text, hint) in [
                ("With", &mut draft.with, "components, by comma"),
                ("Without", &mut draft.without, "components, by comma"),
                ("Before", &mut draft.before, "rules of the stage"),
                ("After", &mut draft.after, "rules of the stage"),
            ] {
                ui.label(label);
                ui.add(egui::TextEdit::singleline(text).hint_text(hint));
                ui.end_row();
            }

            ui.label("Calls");
            egui::ComboBox::from_id_salt("data rule call")
                .selected_text(match draft.rule.call.as_str() {
                    "" => "a function",
                    call => call,
                })
                .show_ui(ui, |ui| {
                    for function in &functions {
                        let chosen = draft.rule.call == function.name;
                        if ui.selectable_label(chosen, &function.name).clicked() && !chosen {
                            draft.rule.call.clone_from(&function.name);
                            draft.rule.params.clear();
                        }
                    }
                });
            ui.end_row();

            let called = functions.iter().find(|f| f.name == draft.rule.call);
            for param in called.iter().flat_map(|f| &f.desc.params) {
                if param.ty == TypeDesc::Entity {
                    continue;
                }
                ui.label(&param.name).on_hover_text(param.ty.to_string());
                let given = draft
                    .rule
                    .params
                    .get(&param.name)
                    .and_then(|literal| literal.to_value(&param.ty));
                let missing = given.is_none();
                let mut value = given.unwrap_or_else(|| PropertyValue::default_for(&param.ty));
                let meta = Default::default();
                let changed =
                    crate::inspector::plain_value_widget(ui, &root, &param.ty, &meta, &mut value);
                // What the form shows is what is saved, so a parameter starts with a value.
                if (changed || missing)
                    && let Some(literal) = PropertyLiteral::from_value(&value, &param.ty)
                {
                    draft.rule.params.insert(param.name.clone(), literal);
                }
                ui.end_row();
            }
        });
    ui.horizontal(|ui| {
        if ui.button("Save rule").clicked() {
            match editor.set_data_rule(draft.replaces.as_deref(), draft.finished()) {
                Ok(_) => open = false,
                Err(error) => draft.error = Some(error),
            }
        }
        if ui.button("Cancel").clicked() {
            open = false;
        }
    });
    if let Some(error) = &draft.error {
        ui.label(
            egui::RichText::new(error)
                .small()
                .color(ui.visuals().error_fg_color),
        );
    }
    open
}

/// What makes the rule run, and the event or component it is about.
fn trigger_widget(ui: &mut egui::Ui, on: &mut RuleTrigger) {
    let (kind, mut subject) = match &*on {
        RuleTrigger::EveryRun => (0, String::new()),
        RuleTrigger::Event(name) => (1, name.clone()),
        RuleTrigger::Added(name) => (2, name.clone()),
        RuleTrigger::Changed(name) => (3, name.clone()),
        RuleTrigger::Removed(name) => (4, name.clone()),
    };
    const KINDS: [&str; 5] = ["every run", "on event", "added", "changed", "removed"];
    let mut chosen = kind;
    egui::ComboBox::from_id_salt("data rule trigger")
        .selected_text(KINDS[kind])
        .show_ui(ui, |ui| {
            for (i, text) in KINDS.iter().enumerate() {
                ui.selectable_value(&mut chosen, i, *text);
            }
        });
    let mut changed = chosen != kind;
    if chosen != 0 {
        let hint = match chosen {
            1 => "physics.CollisionBegin",
            _ => "a component",
        };
        changed |= ui
            .add(
                egui::TextEdit::singleline(&mut subject)
                    .hint_text(hint)
                    .desired_width(160.0),
            )
            .changed();
    }
    if changed {
        *on = match chosen {
            0 => RuleTrigger::EveryRun,
            1 => RuleTrigger::Event(subject),
            2 => RuleTrigger::Added(subject),
            3 => RuleTrigger::Changed(subject),
            _ => RuleTrigger::Removed(subject),
        };
    }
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
