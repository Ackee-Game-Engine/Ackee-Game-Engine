//! The graph tab's side panel: saving and compiling, the graph's event graphs, functions and
//! macros, its variables, the selected node's pins and settings, compile problems and
//! references.

use ackee_editor_core::Editor;
use ackee_editor_core::graph_editor::{Reference, section_name};
use ackee_engine::graph::{
    NodeId, NodeRegistry, PinDir, PropertyLiteral, Section, TypeExpr, VariableFlag,
};
use egui::RichText;

use super::{GraphTab, Naming, RenameKind};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// A text field bound to `buffers[key]`, starting from `current`; returns the text when
/// the user commits it (Enter or leaving the field).
fn text_field(ui: &mut egui::Ui, tab: &mut GraphTab, key: &str, current: &str) -> Option<String> {
    let buffer = tab
        .buffers
        .entry(key.to_owned())
        .or_insert_with(|| current.to_owned());
    let response = ui.add(egui::TextEdit::singleline(buffer).desired_width(f32::INFINITY));
    if !response.has_focus() && !response.lost_focus() && buffer != current {
        buffer.clear();
        buffer.push_str(current);
    }
    if response.lost_focus() {
        let text = buffer.clone();
        tab.buffers.remove(key);
        return (text != current).then_some(text);
    }
    None
}

fn literal_to_text(literal: Option<&PropertyLiteral>) -> String {
    literal
        .map(|l| ron::to_string(l).unwrap_or_default())
        .unwrap_or_default()
}

/// A literal from its RON text; empty text clears it.
fn text_to_literal(text: &str) -> Result<Option<PropertyLiteral>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    ron::from_str::<PropertyLiteral>(text)
        .map(Some)
        .map_err(|_| {
            format!("`{text}` isn't a value: write numbers, true/false, \"text\" or [1.0, 2.0]")
        })
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, tab: &mut GraphTab, registry: &NodeRegistry) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        header(ui, tab, registry);
        naming_prompt(ui, tab, registry);
        sections(ui, tab);
        state_machines(ui, tab);
        variables(ui, tab);
        details(ui, editor, tab, registry);
        problems(ui, tab);
        references(ui, tab);
    });
}

fn header(ui: &mut egui::Ui, tab: &mut GraphTab, registry: &NodeRegistry) {
    ui.horizontal(|ui| {
        widgets::icon(ui, Icon::Graph, theme::GRAPH);
        ui.label(
            RichText::new(tab.title())
                .font(theme::semibold(13.5))
                .color(theme::TEXT),
        );
        if let Some(type_name) = &tab.type_name {
            ui.label(
                RichText::new(type_name)
                    .monospace()
                    .size(10.5)
                    .color(theme::TEXT_TERTIARY),
            );
        }
    });
    ui.horizontal(|ui| {
        if widgets::button(ui, None, "Save", ButtonKind::Normal)
            .on_hover_text("Ctrl+S")
            .clicked()
        {
            let result = tab.doc.save();
            if tab.report(result, "Saved").is_some() {
                // Saved graphs are compiled, so the problems panel is never a save behind.
                tab.diagnostics = tab.doc.compile(registry);
            }
        }
        if widgets::button(ui, Some(Icon::Check), "Compile", ButtonKind::Normal).clicked() {
            tab.diagnostics = tab.doc.compile(registry);
            let errors = tab.diagnostics.iter().filter(|d| d.is_error()).count();
            tab.message = Some(if errors == 0 {
                Ok(format!("Compiled ({} warning(s))", tab.diagnostics.len()))
            } else {
                Err(format!("{errors} error(s)"))
            });
        }
        let can_undo = tab.doc.history().undo_label().is_some();
        let can_redo = tab.doc.history().redo_label().is_some();
        ui.add_enabled_ui(can_undo, |ui| {
            if widgets::icon_button(ui, Icon::Undo, "Undo (Ctrl+Z)").clicked() {
                tab.doc.undo();
            }
        });
        ui.add_enabled_ui(can_redo, |ui| {
            if widgets::icon_button(ui, Icon::Redo, "Redo (Ctrl+Y)").clicked() {
                tab.doc.redo();
            }
        });
    });
    if let Some(message) = &tab.message {
        let (text, color) = match message {
            Ok(text) => (text, theme::OK),
            Err(text) => (text, theme::ERROR),
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            widgets::dot(ui, color);
            ui.label(RichText::new(text).color(color));
        });
    }
    ui.add_space(4.0);
}

fn naming_prompt(ui: &mut egui::Ui, tab: &mut GraphTab, registry: &NodeRegistry) {
    let Some((naming, mut name)) = tab.naming.clone() else {
        return;
    };
    let prompt = match naming {
        Naming::Variable => "New variable (name: type)".to_owned(),
        Naming::Function => "New function".to_owned(),
        Naming::EventGraph => "New event graph".to_owned(),
        Naming::Collapse => "Collapse the selection into a function named".to_owned(),
        Naming::Rename(_) => "Rename to".to_owned(),
    };
    ui.label(prompt);
    let mut done = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        let field = ui.text_edit_singleline(&mut name);
        if !field.has_focus() && !field.lost_focus() {
            field.request_focus();
        }
        done = ui.button("OK").clicked()
            || (field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
        cancel = ui.button("Cancel").clicked();
    });
    tab.naming = Some((naming, name.clone()));
    if cancel {
        tab.naming = None;
    }
    if !done {
        return;
    }
    tab.naming = None;
    let section = tab.section.clone();
    match naming {
        Naming::Variable => {
            let (var, ty) = name.split_once(':').unwrap_or((&name, "f32"));
            let result = TypeExpr::parse(ty.trim())
                .map_err(|e| format!("{e:?}"))
                .and_then(|ty| tab.doc.add_variable(var.trim(), ty));
            tab.report(result, "Added a variable");
        }
        Naming::Function => {
            let result = tab.doc.add_function(name.trim());
            if let Some(section) = tab.report(result, "Added a function") {
                tab.open_section(section);
            }
        }
        Naming::EventGraph => {
            let result = tab.doc.add_event_graph(name.trim());
            if let Some(section) = tab.report(result, "Added an event graph") {
                tab.open_section(section);
            }
        }
        Naming::Collapse => {
            let ids: Vec<NodeId> = tab.selection.iter().copied().collect();
            let result = tab
                .doc
                .collapse_to_function(registry, &section, &ids, name.trim());
            if let Some(call) = tab.report(result, "Collapsed into a function") {
                tab.selection = [call].into_iter().collect();
            }
        }
        Naming::Rename(kind) => {
            let Some(old) = tab.buffers.remove("renaming") else {
                return;
            };
            let result = match kind {
                RenameKind::Variable => tab.doc.rename_variable(&old, name.trim()),
                RenameKind::Function => tab.doc.rename_function(&old, name.trim()),
            };
            if tab.report(result, "Renamed").is_some()
                && kind == RenameKind::Function
                && tab.section == Section::Function(old)
            {
                tab.section = Section::Function(name.trim().to_owned());
            }
        }
    }
}

fn sections(ui: &mut egui::Ui, tab: &mut GraphTab) {
    widgets::card(
        ui,
        "Graphs",
        Icon::Graph,
        theme::GRAPH,
        "Graphs",
        None,
        |_| {},
        |ui| {
            let asset = tab.doc.asset().clone();
            let mut open = None;
            for (section, _) in asset.bodies() {
                let label = section_name(&section);
                let response = ui.selectable_label(tab.section == section, label);
                if response.clicked() {
                    open = Some(section.clone());
                }
                if let Section::Function(name) = &section {
                    response.context_menu(|ui| {
                        if ui.button("Rename").clicked() {
                            tab.buffers.insert("renaming".into(), name.clone());
                            tab.naming = Some((Naming::Rename(RenameKind::Function), name.clone()));
                            ui.close();
                        }
                        if ui.button("Find References").clicked() {
                            tab.references =
                                tab.doc.find_references(&Reference::Function(name.clone()));
                            ui.close();
                        }
                        if ui.button("Delete").clicked() {
                            let result = tab.doc.remove_function(name);
                            tab.report(result, "Deleted the function");
                            ui.close();
                        }
                    });
                }
            }
            if let Some(section) = open {
                tab.open_section(section);
            }
            ui.horizontal(|ui| {
                // An animation graph has its one Evaluate graph and no others.
                if !tab.doc.is_animation()
                    && widgets::button(ui, Some(Icon::Plus), "Event graph", ButtonKind::Quiet)
                        .clicked()
                {
                    tab.naming = Some((Naming::EventGraph, "EventGraph2".into()));
                }
                if widgets::button(ui, Some(Icon::Plus), "Function", ButtonKind::Quiet).clicked() {
                    tab.naming = Some((Naming::Function, "NewFunction".into()));
                }
            });
        },
    );
}

/// A free name in `taken`, from `base` on.
fn fresh(taken: &[String], base: &str) -> String {
    if !taken.iter().any(|name| name == base) {
        return base.to_owned();
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|name| !taken.iter().any(|taken| taken == name))
        .unwrap_or_else(|| base.to_owned())
}

/// An animation graph's state machines: its states, what each one plays, and the transitions
/// between them. A canvas for them is a later milestone; this is the list the compiler reads.
fn state_machines(ui: &mut egui::Ui, tab: &mut GraphTab) {
    if !tab.doc.is_animation() {
        return;
    }
    egui::CollapsingHeader::new("State Machines")
        .default_open(true)
        .show(ui, |ui| {
            let machines = tab.doc.asset().state_machines.clone();
            for machine in &machines {
                let name = machine.name.clone();
                egui::CollapsingHeader::new(&name)
                    .id_salt(("machine", &name))
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Name");
                            if let Some(text) =
                                text_field(ui, tab, &format!("machine {name}"), &name)
                            {
                                let result = tab.doc.rename_state_machine(&name, text.trim());
                                tab.report(result, "Renamed the state machine");
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Entry");
                            egui::ComboBox::from_id_salt(("entry", &name))
                                .selected_text(&machine.entry)
                                .show_ui(ui, |ui| {
                                    for state in &machine.states {
                                        if ui
                                            .selectable_label(
                                                machine.entry == state.name,
                                                &state.name,
                                            )
                                            .clicked()
                                        {
                                            let result =
                                                tab.doc.set_entry_state(&name, &state.name);
                                            tab.report(result, "Changed the entry state");
                                        }
                                    }
                                });
                        });
                        ui.label("States");
                        for state in &machine.states {
                            let state_name = state.name.clone();
                            ui.horizontal(|ui| {
                                if let Some(text) = text_field(
                                    ui,
                                    tab,
                                    &format!("state {name} {state_name}"),
                                    &state_name,
                                ) {
                                    let result =
                                        tab.doc.rename_state(&name, &state_name, text.trim());
                                    tab.report(result, "Renamed the state");
                                }
                                if let Some(text) = text_field(
                                    ui,
                                    tab,
                                    &format!("pose {name} {state_name}"),
                                    &state.pose,
                                ) {
                                    let pose = text.trim().to_owned();
                                    let result =
                                        tab.doc.set_state(&name, &state_name, |s| s.pose = pose);
                                    tab.report(result, "Changed the pose");
                                }
                                if ui.small_button("x").clicked() {
                                    let result = tab.doc.remove_state(&name, &state_name);
                                    tab.report(result, "Deleted the state");
                                }
                            });
                        }
                        ui.label("Transitions");
                        for (index, transition) in machine.transitions.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(format!("{} -> {}", transition.from, transition.to));
                                if let Some(text) = text_field(
                                    ui,
                                    tab,
                                    &format!("condition {name} {index}"),
                                    &transition.condition,
                                ) {
                                    let condition = text.trim().to_owned();
                                    let result = tab.doc.set_transition(&name, index, |t| {
                                        t.condition = condition;
                                    });
                                    tab.report(result, "Changed the condition");
                                }
                                let mut duration = transition.duration;
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut duration)
                                            .speed(0.01)
                                            .range(0.0..=10.0)
                                            .suffix(" s"),
                                    )
                                    .changed()
                                {
                                    let result = tab.doc.set_transition(&name, index, |t| {
                                        t.duration = duration;
                                    });
                                    tab.report(result, "Changed the blend time");
                                }
                                // Cross-fade (both states, mixed) or inertialize (the new one
                                // at once, the difference decaying).
                                let blend = transition.blend;
                                egui::ComboBox::from_id_salt(("blend", &name, index))
                                    .selected_text(blend.label())
                                    .show_ui(ui, |ui| {
                                        for choice in [
                                            ackee_engine::graph::TransitionBlend::CrossFade,
                                            ackee_engine::graph::TransitionBlend::Inertialize,
                                        ] {
                                            if ui
                                                .selectable_label(blend == choice, choice.label())
                                                .clicked()
                                                && choice != blend
                                            {
                                                let result =
                                                    tab.doc.set_transition(&name, index, |t| {
                                                        t.blend = choice;
                                                    });
                                                tab.report(result, "Changed the blend");
                                            }
                                        }
                                    });
                                let mut priority = transition.priority;
                                if ui
                                    .add(egui::DragValue::new(&mut priority).prefix("p"))
                                    .changed()
                                {
                                    let result = tab.doc.set_transition(&name, index, |t| {
                                        t.priority = priority;
                                    });
                                    tab.report(result, "Changed the priority");
                                }
                                let mut automatic = transition.automatic;
                                if ui.checkbox(&mut automatic, "auto").changed() {
                                    let result = tab.doc.set_transition(&name, index, |t| {
                                        t.automatic = automatic;
                                    });
                                    tab.report(result, "Changed the transition");
                                }
                                if ui.small_button("x").clicked() {
                                    let result = tab.doc.remove_transition(&name, index);
                                    tab.report(result, "Deleted the transition");
                                }
                            });
                        }
                        ui.horizontal(|ui| {
                            if ui.small_button("+ State").clicked() {
                                let taken: Vec<String> =
                                    machine.states.iter().map(|s| s.name.clone()).collect();
                                let result = tab.doc.add_state(&name, &fresh(&taken, "State"), "");
                                tab.report(result, "Added a state");
                            }
                            if ui.small_button("+ Transition").clicked() {
                                let first = machine
                                    .states
                                    .first()
                                    .map(|s| s.name.clone())
                                    .unwrap_or_default();
                                let second = machine
                                    .states
                                    .get(1)
                                    .map(|s| s.name.clone())
                                    .unwrap_or_else(|| first.clone());
                                let result = tab.doc.add_transition(
                                    &name,
                                    ackee_engine::graph::Transition::new(first, second, "", 0.2),
                                );
                                tab.report(result, "Added a transition");
                            }
                            if ui.small_button("Delete").clicked() {
                                let result = tab.doc.remove_state_machine(&name);
                                tab.report(result, "Deleted the state machine");
                            }
                        });
                    });
            }
            if ui.small_button("+ State Machine").clicked() {
                let taken: Vec<String> = machines.iter().map(|m| m.name.clone()).collect();
                let result = tab.doc.add_state_machine(&fresh(&taken, "Machine"));
                tab.report(result, "Added a state machine");
            }
        });
}

fn variables(ui: &mut egui::Ui, tab: &mut GraphTab) {
    widgets::card(
        ui,
        "Variables",
        Icon::Box,
        theme::TEXT_SECONDARY,
        "Variables",
        None,
        |_| {},
        |ui| {
            let variables = tab.doc.asset().variables.clone();
            for variable in &variables {
                let name = variable.name.clone();
                let mut title = egui::text::LayoutJob::default();
                title.append(
                    &variable.name,
                    0.0,
                    egui::TextFormat::simple(egui::FontId::proportional(12.5), theme::TEXT),
                );
                title.append(
                    &variable.ty.to_string(),
                    8.0,
                    egui::TextFormat::simple(egui::FontId::monospace(10.5), theme::TEXT_TERTIARY),
                );
                egui::CollapsingHeader::new(title)
                    .id_salt(("variable", &name))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Type");
                            if let Some(text) = text_field(
                                ui,
                                tab,
                                &format!("type {name}"),
                                &variable.ty.to_string(),
                            ) {
                                let result = TypeExpr::parse(&text)
                                    .map_err(|e| format!("{e:?}"))
                                    .and_then(|ty| tab.doc.set_variable(&name, |v| v.ty = ty));
                                tab.report(result, "Changed the type");
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Default");
                            let current = literal_to_text(variable.default.as_ref());
                            if let Some(text) =
                                text_field(ui, tab, &format!("default {name}"), &current)
                            {
                                let result = text_to_literal(&text).and_then(|value| {
                                    tab.doc.set_variable(&name, |v| v.default = value)
                                });
                                tab.report(result, "Changed the default");
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            for (flag, label) in [
                                (VariableFlag::Replicated, "replicated"),
                                (VariableFlag::SaveGame, "save game"),
                                (VariableFlag::Transient, "transient"),
                                (VariableFlag::ReadOnly, "read only"),
                                (VariableFlag::Hidden, "hidden"),
                            ] {
                                let mut on = variable.has_flag(flag);
                                if ui.checkbox(&mut on, label).changed() {
                                    let result = tab.doc.set_variable(&name, |v| {
                                        v.flags.retain(|f| *f != flag);
                                        if on {
                                            v.flags.push(flag);
                                        }
                                    });
                                    tab.report(result, "Changed a flag");
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            let center = tab.rect.center();
                            let at = (center.to_vec2() - tab.rect.min.to_vec2()) / tab.view.zoom
                                + tab.view.offset;
                            let section = tab.section.clone();
                            for (label, key) in [("Get", "self.get"), ("Set", "self.set")] {
                                if ui.small_button(label).clicked() {
                                    let result = tab.doc.add_node(
                                        &section,
                                        &format!("{key}.{name}"),
                                        [at.x, at.y],
                                        Default::default(),
                                    );
                                    if let Some(id) = tab.report(result, "Added a node") {
                                        tab.selection = [id].into_iter().collect();
                                    }
                                }
                            }
                            if ui.small_button("Rename").clicked() {
                                tab.buffers.insert("renaming".into(), name.clone());
                                tab.naming =
                                    Some((Naming::Rename(RenameKind::Variable), name.clone()));
                            }
                            if ui.small_button("References").clicked() {
                                tab.references =
                                    tab.doc.find_references(&Reference::Variable(name.clone()));
                            }
                            if ui.small_button("Delete").clicked() {
                                let result = tab.doc.remove_variable(&name);
                                tab.report(result, "Deleted the variable");
                            }
                        });
                    });
            }
            if widgets::button(ui, Some(Icon::Plus), "Variable", ButtonKind::Quiet).clicked() {
                tab.naming = Some((Naming::Variable, "value: f32".into()));
            }
        },
    );
}

fn details(ui: &mut egui::Ui, editor: &mut Editor, tab: &mut GraphTab, registry: &NodeRegistry) {
    if tab.selection.len() != 1 {
        return;
    }
    let Some(id) = tab.selection.first().copied() else {
        return;
    };
    let section = tab.section.clone();
    let asset = tab.doc.asset().clone();
    let Some(node) = asset
        .bodies()
        .into_iter()
        .find(|(s, _)| s == &section)
        .and_then(|(_, b)| b.node(id).cloned())
    else {
        return;
    };
    widgets::card(
        ui,
        "Selected Node",
        Icon::Cube,
        theme::TEXT_SECONDARY,
        "Selected node",
        None,
        |_| {},
        |ui| {
            let def = tab.doc.resolve(registry, &section, id);
            ui.label(
                RichText::new(def.as_ref().map_or("Unknown node", |d| d.title.as_str())).strong(),
            );
            ui.weak(&node.key);
            if let Some(def) = &def {
                ui.weak(def.signature());
            }
            ui.horizontal(|ui| {
                ui.label("Note");
                let current = node.comment.clone().unwrap_or_default();
                if let Some(text) = text_field(ui, tab, &format!("note {id}"), &current) {
                    let result =
                        tab.doc
                            .set_node_comment(&section, id, (!text.is_empty()).then_some(text));
                    tab.report(result, "Changed the note");
                }
            });
            let body = asset
                .bodies()
                .into_iter()
                .find(|(s, _)| s == &section)
                .map(|(_, b)| b);
            if let (Some(def), Some(body)) = (&def, body) {
                let inputs: Vec<_> = def
                    .pins
                    .iter()
                    .filter(|p| p.dir == PinDir::In && !p.kind.is_exec())
                    .filter(|p| body.links_to(id, &p.name).next().is_none())
                    .cloned()
                    .collect();
                if !inputs.is_empty() {
                    ui.label("Pin values");
                }
                for pin in inputs {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} ({})", pin.name, pin.kind));
                        let current = literal_to_text(node.pins.get(&pin.name));
                        if let Some(text) =
                            text_field(ui, tab, &format!("pin {id} {}", pin.name), &current)
                        {
                            let result = text_to_literal(&text).and_then(|value| {
                                tab.doc.set_pin_value(&section, id, &pin.name, value)
                            });
                            tab.report(result, "Changed a pin value");
                        }
                    });
                }
            }
            if !node.settings.is_empty() {
                ui.label("Settings");
            }
            for (setting, value) in &node.settings {
                ui.horizontal(|ui| {
                    ui.label(setting);
                    let current = literal_to_text(Some(value));
                    if let Some(text) =
                        text_field(ui, tab, &format!("setting {id} {setting}"), &current)
                    {
                        let result = text_to_literal(&text)
                            .and_then(|value| tab.doc.set_setting(&section, id, setting, value));
                        tab.report(result, "Changed a setting");
                    }
                });
            }
            if let Some(type_name) = tab.type_name.clone()
                && let Some(graph_section) =
                    ackee_editor_core::graph_debug::GraphSection::from_section(&section)
            {
                let breakpoint = ackee_editor_core::graph_debug::GraphBreakpoint {
                    graph: type_name,
                    section: graph_section,
                    node: id.0,
                };
                let mut on = editor.graph_breakpoints().any(|b| b == &breakpoint);
                if ui.checkbox(&mut on, "Breakpoint (F9)").changed() {
                    editor.set_graph_breakpoint(breakpoint, on);
                }
            }
        },
    );
}

fn go_to(tab: &mut GraphTab, section: &Section, node: Option<NodeId>) {
    if matches!(
        section,
        Section::EventGraph(_) | Section::Function(_) | Section::Macro(_)
    ) {
        tab.open_section(section.clone());
        tab.focus_node = node;
    }
}

fn problems(ui: &mut egui::Ui, tab: &mut GraphTab) {
    if tab.diagnostics.is_empty() {
        return;
    }
    let errors = tab.diagnostics.iter().any(|d| d.is_error());
    widgets::card(
        ui,
        "Problems",
        Icon::Warning,
        if errors { theme::ERROR } else { theme::WARNING },
        &format!("Problems ({})", tab.diagnostics.len()),
        None,
        |_| {},
        |ui| {
            let mut target = None;
            for diagnostic in &tab.diagnostics {
                let color = if diagnostic.is_error() {
                    theme::ERROR
                } else {
                    theme::WARNING
                };
                if ui
                    .add(
                        egui::Label::new(RichText::new(diagnostic.to_string()).color(color))
                            .sense(egui::Sense::click()),
                    )
                    .clicked()
                {
                    target = Some((
                        diagnostic.location.section.clone(),
                        diagnostic.location.node,
                    ));
                }
            }
            if let Some((section, node)) = target {
                go_to(tab, &section, node);
            }
        },
    );
}

fn references(ui: &mut egui::Ui, tab: &mut GraphTab) {
    if tab.references.is_empty() {
        return;
    }
    widgets::card(
        ui,
        "References",
        Icon::Search,
        theme::BLUE,
        &format!("References ({})", tab.references.len()),
        None,
        |_| {},
        |ui| {
            let mut target = None;
            for (section, node) in &tab.references {
                if ui
                    .link(format!("{}, node {node}", section_name(section)))
                    .clicked()
                {
                    target = Some((section.clone(), *node));
                }
            }
            if let Some((section, node)) = target {
                go_to(tab, &section, Some(node));
            }
            if ui.small_button("Clear").clicked() {
                tab.references.clear();
            }
        },
    );
}
