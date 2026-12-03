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
        declarations(ui, tab);
        signature(ui, tab);
        state_machines(ui, tab);
        behaviour_tree(ui, editor, tab);
        state_graph(ui, editor, tab);
        variables(ui, editor, tab, registry);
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
            .on_hover_text(crate::keymap::platform_text("Ctrl+S"))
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
            if widgets::icon_button(
                ui,
                Icon::Undo,
                &crate::keymap::platform_text("Undo (Ctrl+Z)"),
            )
            .clicked()
            {
                tab.doc.undo();
            }
        });
        ui.add_enabled_ui(can_redo, |ui| {
            if widgets::icon_button(
                ui,
                Icon::Redo,
                &crate::keymap::platform_text("Redo (Ctrl+Y)"),
            )
            .clicked()
            {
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
    let prompt = match &naming {
        Naming::Variable => "New variable (name: type)".to_owned(),
        Naming::Function => "New function".to_owned(),
        Naming::Macro => "New macro".to_owned(),
        Naming::EventGraph => "New event graph".to_owned(),
        Naming::Collapse => "Collapse the selection into a function named".to_owned(),
        Naming::CollapseMacro => "Collapse the selection into a macro named".to_owned(),
        Naming::Promote(pin, _) => format!("Promote `{}` to a variable named", pin.pin()),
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
    tab.naming = Some((naming.clone(), name.clone()));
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
        Naming::Macro => {
            let result = tab.doc.add_macro(name.trim());
            if let Some(section) = tab.report(result, "Added a macro") {
                tab.open_section(section);
            }
        }
        Naming::CollapseMacro => {
            let ids: Vec<NodeId> = tab.selection.iter().copied().collect();
            let result = tab
                .doc
                .collapse_to_macro(registry, &section, &ids, name.trim());
            if let Some(call) = tab.report(result, "Collapsed into a macro") {
                tab.selection = [call].into_iter().collect();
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
        Naming::Promote(pin, dir) => {
            let result = tab
                .doc
                .promote_to_variable(registry, &section, &pin, dir, name.trim());
            if let Some(node) = tab.report(result, "Promoted to a variable") {
                tab.selection = [node].into_iter().collect();
            }
        }
        Naming::Rename(kind) => {
            let Some(old) = tab.buffers.remove("renaming") else {
                return;
            };
            let result = match kind {
                RenameKind::Variable => tab.doc.rename_variable(&old, name.trim()),
                RenameKind::Function => tab.doc.rename_function(&old, name.trim()),
                RenameKind::Macro => tab.doc.rename_macro(&old, name.trim()),
            };
            if tab.report(result, "Renamed").is_some() {
                let new = name.trim().to_owned();
                if kind == RenameKind::Function && tab.section == Section::Function(old.clone()) {
                    tab.section = Section::Function(new);
                } else if kind == RenameKind::Macro && tab.section == Section::Macro(old) {
                    tab.section = Section::Macro(new);
                }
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
                if let Section::Macro(name) = &section {
                    response.context_menu(|ui| {
                        if ui.button("Rename").clicked() {
                            tab.buffers.insert("renaming".into(), name.clone());
                            tab.naming = Some((Naming::Rename(RenameKind::Macro), name.clone()));
                            ui.close();
                        }
                        if ui.button("Find References").clicked() {
                            tab.references =
                                tab.doc.find_references(&Reference::Macro(name.clone()));
                            ui.close();
                        }
                        if ui.button("Delete").clicked() {
                            let result = tab.doc.remove_macro(name);
                            tab.report(result, "Deleted the macro");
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
                if widgets::button(ui, Some(Icon::Plus), "Macro", ButtonKind::Quiet).clicked() {
                    tab.naming = Some((Naming::Macro, "NewMacro".into()));
                }
            });
        },
    );
}

/// A component's declared events (Phase 37f), and a `Types` asset's structs and enums (37g):
/// each renamed, its parameters, fields or values edited as a line of text, and removed; an
/// event's Emit node added to the open graph.
fn declarations(ui: &mut egui::Ui, tab: &mut GraphTab) {
    use ackee_editor_core::graph_editor::{
        enum_values_text, fields_text, text_enum_values, text_fields,
    };
    use ackee_engine::graph::GraphKind;
    let asset = tab.doc.asset().clone();
    match asset.kind {
        GraphKind::Component => widgets::card(
            ui,
            "Events",
            Icon::Bell,
            theme::GRAPH,
            "Events",
            None,
            |_| {},
            |ui| {
                ui.weak("Events this component raises, which other graphs, C++ and Rust hear.");
                for event in &asset.events {
                    let name = event.name.clone();
                    ui.horizontal(|ui| {
                        if let Some(new) = text_field(ui, tab, &format!("event name {name}"), &name)
                        {
                            let result = tab.doc.rename_event(&name, new.trim());
                            tab.report(result, "Renamed the event");
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Parameters");
                        let key = format!("event params {name}");
                        if let Some(text) = text_field(ui, tab, &key, &fields_text(&event.params)) {
                            let result = text_fields(&text)
                                .and_then(|params| tab.doc.set_event_params(&name, params));
                            tab.report(result, "Changed the parameters");
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .small_button("Emit")
                            .on_hover_text("Add a node that raises this event to the open graph")
                            .clicked()
                        {
                            let section = tab.section.clone();
                            let center = tab.rect.center();
                            let at = (center.to_vec2() - tab.rect.min.to_vec2()) / tab.view.zoom
                                + tab.view.offset;
                            let result = tab.doc.add_node(
                                &section,
                                &format!("event.Emit.{name}"),
                                [at.x, at.y],
                                Default::default(),
                            );
                            if let Some(id) = tab.report(result, "Added an Emit node") {
                                tab.selection = [id].into_iter().collect();
                            }
                        }
                        if ui.small_button("Delete").clicked() {
                            let result = tab.doc.remove_event(&name);
                            tab.report(result, "Deleted the event");
                        }
                    });
                    ui.separator();
                }
                if widgets::button(ui, Some(Icon::Plus), "Event", ButtonKind::Quiet).clicked() {
                    let taken: Vec<String> = asset.events.iter().map(|e| e.name.clone()).collect();
                    let result = tab.doc.add_event(&fresh(&taken, "NewEvent"));
                    tab.report(result, "Added an event");
                }
            },
        ),
        GraphKind::Types => {
            let taken: Vec<String> = asset
                .structs
                .iter()
                .map(|s| s.name.clone())
                .chain(asset.enums.iter().map(|e| e.name.clone()))
                .collect();
            widgets::card(
                ui,
                "Structs",
                Icon::Box,
                theme::GRAPH,
                "Structs",
                None,
                |_| {},
                |ui| {
                    for decl in &asset.structs {
                        let name = decl.name.clone();
                        ui.horizontal(|ui| {
                            if let Some(new) =
                                text_field(ui, tab, &format!("struct name {name}"), &name)
                            {
                                let result = tab.doc.rename_type(&name, new.trim());
                                tab.report(result, "Renamed the struct");
                            }
                            if ui.small_button("Delete").clicked() {
                                let result = tab.doc.remove_type(&name);
                                tab.report(result, "Deleted the struct");
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Fields");
                            let key = format!("struct fields {name}");
                            if let Some(text) =
                                text_field(ui, tab, &key, &fields_text(&decl.fields))
                            {
                                let result = text_fields(&text)
                                    .and_then(|fields| tab.doc.set_struct_fields(&name, fields));
                                tab.report(result, "Changed the fields");
                            }
                        });
                        ui.separator();
                    }
                    if widgets::button(ui, Some(Icon::Plus), "Struct", ButtonKind::Quiet).clicked()
                    {
                        let result = tab.doc.add_struct(&fresh(&taken, "NewStruct"));
                        tab.report(result, "Added a struct");
                    }
                },
            );
            widgets::card(
                ui,
                "Enums",
                Icon::Box,
                theme::GRAPH,
                "Enums",
                None,
                |_| {},
                |ui| {
                    ui.weak("Values as `Name = number`; the numbers are what saves and the network keep.");
                    for decl in &asset.enums {
                        let name = decl.name.clone();
                        ui.horizontal(|ui| {
                            if let Some(new) =
                                text_field(ui, tab, &format!("enum name {name}"), &name)
                            {
                                let result = tab.doc.rename_type(&name, new.trim());
                                tab.report(result, "Renamed the enum");
                            }
                            if ui.small_button("Delete").clicked() {
                                let result = tab.doc.remove_type(&name);
                                tab.report(result, "Deleted the enum");
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Values");
                            let key = format!("enum values {name}");
                            if let Some(text) =
                                text_field(ui, tab, &key, &enum_values_text(&decl.values))
                            {
                                let result = text_enum_values(&text)
                                    .and_then(|values| tab.doc.set_enum_values(&name, values));
                                tab.report(result, "Changed the values");
                            }
                        });
                        ui.separator();
                    }
                    if widgets::button(ui, Some(Icon::Plus), "Enum", ButtonKind::Quiet).clicked() {
                        let result = tab.doc.add_enum(&fresh(&taken, "NewEnum"));
                        tab.report(result, "Added an enum");
                    }
                },
            );
        }
        // A material graph's compile status, parameters and live preview (Phase 74).
        GraphKind::Material => super::material::material_card(ui, tab),
        _ => {}
    }
}

/// Parameters as one line of text: `name: type, name: type`.
fn params_text(params: &[ackee_engine::graph::Param]) -> String {
    params
        .iter()
        .map(|p| format!("{}: {}", p.name, p.ty))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Parameters from `name: type, ...`; a macro's may be `exec` or `wildcard`.
fn text_params(text: &str, pins: bool) -> Result<Vec<ackee_engine::graph::Param>, String> {
    text.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (name, ty) = part
                .split_once(':')
                .ok_or_else(|| format!("`{part}` needs a type: `name: type`"))?;
            let ty = if pins {
                ackee_engine::graph::PinType::parse(ty.trim()).map_err(|e| e.to_string())?
            } else {
                ackee_engine::graph::PinType::Value(
                    TypeExpr::parse(ty.trim()).map_err(|e| e.to_string())?,
                )
            };
            Ok(ackee_engine::graph::Param::new(name.trim(), ty))
        })
        .collect()
}

/// Locals as one line: `name: type = default, ...`.
fn locals_text(locals: &[ackee_engine::graph::Local]) -> String {
    locals
        .iter()
        .map(|l| match &l.default {
            Some(default) => format!("{}: {} = {}", l.name, l.ty, literal_to_text(Some(default))),
            None => format!("{}: {}", l.name, l.ty),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn text_locals(text: &str) -> Result<Vec<ackee_engine::graph::Local>, String> {
    text.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (declared, default) = match part.split_once('=') {
                Some((declared, default)) => (declared, text_to_literal(default)?),
                None => (part, None),
            };
            let (name, ty) = declared
                .split_once(':')
                .ok_or_else(|| format!("`{part}` needs a type: `name: type`"))?;
            Ok(ackee_engine::graph::Local {
                name: name.trim().to_owned(),
                ty: TypeExpr::parse(ty.trim()).map_err(|e| e.to_string())?,
                default,
            })
        })
        .collect()
}

/// The open function's inputs, outputs, flags and locals, or the open macro's pins (Phase
/// 38a), each edited as a line of `name: type` pairs.
fn signature(ui: &mut egui::Ui, tab: &mut GraphTab) {
    use ackee_engine::graph::FunctionFlag;
    let asset = tab.doc.asset().clone();
    match tab.section.clone() {
        Section::Function(name) => {
            let Some(function) = asset.function(&name) else {
                return;
            };
            egui::CollapsingHeader::new(format!("Signature of {name}"))
                .id_salt(("signature", &name))
                .default_open(true)
                .show(ui, |ui| {
                    for (label, outputs) in [("Inputs", false), ("Outputs", true)] {
                        ui.horizontal(|ui| {
                            ui.label(label);
                            let list = if outputs {
                                &function.outputs
                            } else {
                                &function.inputs
                            };
                            let key = format!("signature {name} {label}");
                            if let Some(text) = text_field(ui, tab, &key, &params_text(list)) {
                                let result = text_params(&text, false).and_then(|params| {
                                    tab.doc.set_function_signature(&name, |f| {
                                        if outputs {
                                            f.outputs = params;
                                        } else {
                                            f.inputs = params;
                                        }
                                    })
                                });
                                tab.report(result, "Changed the signature");
                            }
                        });
                    }
                    let has = |flag: FunctionFlag| function.flags.contains(&flag);
                    let mut pure = has(FunctionFlag::Pure);
                    let mut reliable = has(FunctionFlag::Reliable);
                    let rpc_kinds = [
                        ("Not an RPC", None),
                        ("Server", Some(FunctionFlag::RpcServer)),
                        ("Client", Some(FunctionFlag::RpcClient)),
                        ("Multicast", Some(FunctionFlag::RpcMulticast)),
                    ];
                    let mut rpc = rpc_kinds
                        .iter()
                        .position(|(_, flag)| flag.is_some_and(has))
                        .unwrap_or(0);
                    let mut changed = false;
                    ui.horizontal(|ui| {
                        changed |= ui.checkbox(&mut pure, "Pure").changed();
                        egui::ComboBox::from_id_salt(("rpc", &name))
                            .selected_text(rpc_kinds[rpc].0)
                            .show_ui(ui, |ui| {
                                for (i, (label, _)) in rpc_kinds.iter().enumerate() {
                                    changed |= ui.selectable_value(&mut rpc, i, *label).changed();
                                }
                            });
                        changed |= ui.checkbox(&mut reliable, "Reliable").changed();
                    });
                    if changed {
                        let mut flags = Vec::new();
                        if pure {
                            flags.push(FunctionFlag::Pure);
                        }
                        if let Some(flag) = rpc_kinds[rpc].1 {
                            flags.push(flag);
                        }
                        if reliable {
                            flags.push(FunctionFlag::Reliable);
                        }
                        let result = tab.doc.set_function_signature(&name, |f| f.flags = flags);
                        tab.report(result, "Changed the flags");
                    }
                    ui.horizontal(|ui| {
                        ui.label("Locals");
                        let key = format!("locals {name}");
                        if let Some(text) =
                            text_field(ui, tab, &key, &locals_text(&function.locals))
                        {
                            let result = text_locals(&text)
                                .and_then(|locals| tab.doc.set_locals(&name, locals));
                            tab.report(result, "Changed the locals");
                        }
                    });
                });
        }
        Section::Macro(name) => {
            let Some(def) = asset.macro_def(&name) else {
                return;
            };
            egui::CollapsingHeader::new(format!("Pins of {name}"))
                .id_salt(("signature", &name))
                .default_open(true)
                .show(ui, |ui| {
                    ui.weak("A pin's type is exec, wildcard or a value type.");
                    for (label, outputs) in [("Inputs", false), ("Outputs", true)] {
                        ui.horizontal(|ui| {
                            ui.label(label);
                            let list = if outputs { &def.outputs } else { &def.inputs };
                            let key = format!("pins {name} {label}");
                            if let Some(text) = text_field(ui, tab, &key, &params_text(list)) {
                                let result = text_params(&text, true).and_then(|params| {
                                    tab.doc.set_macro_signature(&name, |m| {
                                        if outputs {
                                            m.outputs = params;
                                        } else {
                                            m.inputs = params;
                                        }
                                    })
                                });
                                tab.report(result, "Changed the pins");
                            }
                        });
                    }
                });
        }
        _ => {}
    }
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

/// A behaviour graph's tree (Phase 45a): one row per node, indented under its parent, with the
/// running branch of the first agent in play that runs it highlighted; the selected node's
/// name, kind, decorators and completion edited as text.
fn behaviour_tree(ui: &mut egui::Ui, editor: &mut Editor, tab: &mut GraphTab) {
    use ackee_engine::graph::behaviour::TreeNodeKind;
    if !tab.doc.is_behaviour() {
        return;
    }
    let agents = editor.behaviour_agents(tab.doc.path());
    let branch = agents
        .first()
        .map(|agent| editor.behaviour_branch(*agent))
        .unwrap_or_default();
    egui::CollapsingHeader::new("Tree")
        .default_open(true)
        .show(ui, |ui| {
            if !agents.is_empty() {
                ui.label(
                    egui::RichText::new(format!(
                        "{} agent{} running it in play; the first one's branch is lit",
                        agents.len(),
                        if agents.len() == 1 { "" } else { "s" }
                    ))
                    .color(theme::TEXT_TERTIARY),
                );
            }
            let Some(tree) = tab.doc.tree().cloned() else {
                if ui.button("Add a root selector").clicked() {
                    let result = tab.doc.add_tree_node(None, TreeNodeKind::Selector);
                    tab.report(result, "Added the root");
                }
                return;
            };
            let selected = tab
                .buffers
                .get(TREE_SELECTION)
                .and_then(|s| s.parse::<u32>().ok())
                .map(NodeId);
            // Phase 87f: the tree on a canvas, or as rows.
            let mut canvas = tab.buffers.get(TREE_VIEW).is_none_or(|v| v == "canvas");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut canvas, true, "Canvas");
                ui.selectable_value(&mut canvas, false, "List");
            });
            tab.buffers.insert(
                TREE_VIEW.to_owned(),
                if canvas { "canvas" } else { "list" }.to_owned(),
            );
            if canvas {
                tree_canvas(ui, tab, &tree, &branch, selected);
            } else {
                tree_rows(ui, tab, &tree, 0, &branch, selected);
            }
            if let Some(node) = selected.and_then(|id| tree.find(id)) {
                tree_node_editor(ui, tab, node);
            }
        });
}

/// Where the tree panel keeps whether it shows the canvas or the list.
const TREE_VIEW: &str = "tree view";

/// The tree drawn as a tree (Phase 87f): a box a node, laid out by
/// [`ackee_editor_core::behaviour_tree::tree_layout`], joined to its parent, the running branch
/// lit and the selected node outlined. A click selects the node under it.
fn tree_canvas(
    ui: &mut egui::Ui,
    tab: &mut GraphTab,
    tree: &ackee_engine::graph::behaviour::TreeNode,
    branch: &[NodeId],
    selected: Option<NodeId>,
) {
    use ackee_editor_core::behaviour_tree::{TREE_BOX, node_at, tree_layout};
    const SCALE: f32 = 0.75;
    let layout = tree_layout(tree);
    let width = layout.iter().map(|b| b.x + TREE_BOX.0).fold(0.0, f32::max) * SCALE;
    let height = layout.iter().map(|b| b.y + TREE_BOX.1).fold(0.0, f32::max) * SCALE;
    egui::ScrollArea::horizontal()
        .id_salt("tree canvas")
        .show(ui, |ui| {
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2(width.max(1.0) + 8.0, height.max(1.0) + 8.0),
                egui::Sense::click(),
            );
            let origin = rect.min + egui::vec2(4.0, 4.0);
            let to_screen = |x: f32, y: f32| origin + egui::vec2(x * SCALE, y * SCALE);
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 4.0, theme::INSET);
            for b in &layout {
                if let Some(parent) = b.parent.and_then(|p| layout.iter().find(|x| x.id == p)) {
                    let from = to_screen(parent.x + TREE_BOX.0 * 0.5, parent.y + TREE_BOX.1);
                    let to = to_screen(b.x + TREE_BOX.0 * 0.5, b.y);
                    let lit = branch.contains(&b.id);
                    painter.line_segment(
                        [from, to],
                        egui::Stroke::new(
                            if lit { 2.0 } else { 1.0 },
                            if lit { theme::OK } else { theme::LINE },
                        ),
                    );
                }
            }
            for b in &layout {
                let Some(node) = tree.find(b.id) else {
                    continue;
                };
                let lit = branch.contains(&b.id);
                let r = egui::Rect::from_min_size(
                    to_screen(b.x, b.y),
                    egui::vec2(TREE_BOX.0 * SCALE, TREE_BOX.1 * SCALE),
                );
                painter.rect_filled(r, 4.0, if lit { theme::PLAY } else { theme::RAISED });
                if selected == Some(b.id) {
                    painter.rect_stroke(
                        r,
                        4.0,
                        egui::Stroke::new(2.0, theme::ACCENT),
                        egui::StrokeKind::Outside,
                    );
                }
                let kind = match &node.kind {
                    ackee_engine::graph::behaviour::TreeNodeKind::Selector => "?",
                    ackee_engine::graph::behaviour::TreeNodeKind::Sequence => "->",
                    ackee_engine::graph::behaviour::TreeNodeKind::Parallel(_) => "||",
                    ackee_engine::graph::behaviour::TreeNodeKind::Task(_) => "task",
                };
                painter.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{}\n{kind}  {}", node.label(), node.decorators.len()),
                    egui::FontId::proportional(11.0),
                    if lit { theme::ON_PLAY } else { theme::TEXT },
                );
            }
            if response.clicked()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                let local = (pointer - origin) / SCALE;
                if let Some(id) = node_at(&layout, local.x, local.y) {
                    tab.buffers
                        .insert(TREE_SELECTION.to_owned(), id.0.to_string());
                }
            }
        });
}

/// Where the state graph panel keeps the machine's text being edited.
const MACHINE_TEXT: &str = "machine text";

/// A state graph's machine (Phase 87a): its states and transitions, the state the first entity
/// in play running it is in lit, its last changes, and the machine edited as text.
fn state_graph(ui: &mut egui::Ui, editor: &mut Editor, tab: &mut GraphTab) {
    if !tab.doc.is_state_machine() {
        return;
    }
    let agents = editor.state_machine_agents(tab.doc.path());
    let current = agents.first().and_then(|agent| editor.state_of(*agent));
    let changes = agents
        .first()
        .map(|agent| editor.state_changes(*agent))
        .unwrap_or_default();
    egui::CollapsingHeader::new("Machine")
        .default_open(true)
        .show(ui, |ui| {
            let Some(machine) = tab.doc.machine().cloned() else {
                ui.weak("The graph has no machine.");
                return;
            };
            if !agents.is_empty() {
                ui.label(
                    egui::RichText::new(format!(
                        "{} running it in play; the first one's state is lit",
                        agents.len()
                    ))
                    .color(theme::TEXT_TERTIARY),
                );
            }
            for state in &machine.states {
                let lit = current.as_deref() == Some(state.name.as_str());
                let mut line = state.name.clone();
                if state.name == machine.entry {
                    line.push_str("  (entry)");
                }
                if !state.score.is_empty() {
                    line.push_str(&format!("  score {}", state.score));
                }
                ui.label(egui::RichText::new(line).color(if lit {
                    theme::OK
                } else {
                    theme::TEXT
                }));
            }
            ui.separator();
            for t in &machine.transitions {
                let mut line = format!("{} -> {}", t.from, t.to);
                if !t.on.is_empty() {
                    line.push_str(&format!("  on {}", t.on));
                }
                if !t.condition.is_empty() {
                    line.push_str(&format!("  if {}", t.condition));
                }
                if let Some(after) = t.after {
                    line.push_str(&format!("  after {after}s"));
                }
                ui.weak(line);
            }
            if !changes.is_empty() {
                ui.separator();
                for change in changes.iter().rev().take(8) {
                    ui.weak(format!(
                        "tick {}: {} -> {} ({:?})",
                        change.tick,
                        change.from.as_deref().unwrap_or("-"),
                        change.to,
                        change.reason
                    ));
                }
            }
            ui.separator();
            let pretty = ron::ser::PrettyConfig::new().struct_names(false);
            let text = tab
                .buffers
                .entry(MACHINE_TEXT.to_owned())
                .or_insert_with(|| {
                    ron::ser::to_string_pretty(&machine, pretty).unwrap_or_default()
                });
            ui.add(
                egui::TextEdit::multiline(text)
                    .code_editor()
                    .desired_rows(8)
                    .desired_width(f32::INFINITY),
            );
            if ui.button("Apply").clicked() {
                let text = tab.buffers.get(MACHINE_TEXT).cloned().unwrap_or_default();
                let result = ron::from_str::<ackee_engine::graph::state_graph::StateGraph>(&text)
                    .map_err(|e| e.to_string())
                    .and_then(|machine| tab.doc.set_machine(machine));
                tab.report(result, "Changed the machine");
            }
        });
}

/// Where the tree panel keeps the selected node, among the tab's text buffers.
const TREE_SELECTION: &str = "tree selection";

fn tree_rows(
    ui: &mut egui::Ui,
    tab: &mut GraphTab,
    node: &ackee_engine::graph::behaviour::TreeNode,
    depth: usize,
    branch: &[NodeId],
    selected: Option<NodeId>,
) {
    let running = branch.contains(&node.id);
    let text = egui::RichText::new(format!(
        "{}{}",
        "    ".repeat(depth),
        ackee_editor_core::behaviour_tree::describe(node)
    ))
    .color(if running { theme::OK } else { theme::TEXT });
    if ui
        .selectable_label(selected == Some(node.id), text)
        .clicked()
    {
        tab.buffers
            .insert(TREE_SELECTION.to_owned(), node.id.0.to_string());
    }
    for child in &node.children {
        tree_rows(ui, tab, child, depth + 1, branch, selected);
    }
}

fn tree_node_editor(
    ui: &mut egui::Ui,
    tab: &mut GraphTab,
    node: &ackee_engine::graph::behaviour::TreeNode,
) {
    use ackee_engine::graph::behaviour::{Task, TreeNodeKind};
    let id = node.id;
    ui.separator();
    ui.horizontal(|ui| {
        if !matches!(node.kind, TreeNodeKind::Task(_)) && ui.button("Add child").clicked() {
            let result = tab
                .doc
                .add_tree_node(Some(id), TreeNodeKind::Task(Task::Wait(1.0)));
            tab.report(result, "Added a child");
        }
        if ui.button("Up").clicked() {
            let result = tab.doc.move_tree_node(id, true);
            tab.report(result, "Moved it up");
        }
        if ui.button("Down").clicked() {
            let result = tab.doc.move_tree_node(id, false);
            tab.report(result, "Moved it down");
        }
        if ui.button("Remove").clicked() {
            let result = tab.doc.remove_tree_node(id);
            tab.report(result, "Removed it");
            tab.buffers.remove(TREE_SELECTION);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Name");
        if let Some(text) = text_field(ui, tab, &format!("tree name {id}"), &node.name) {
            let name = text.trim().to_owned();
            let result = tab.doc.set_tree_node(id, |n| n.name = name);
            tab.report(result, "Renamed it");
        }
    });
    ui.horizontal(|ui| {
        ui.label("Kind");
        let current = ron::to_string(&node.kind).unwrap_or_default();
        if let Some(text) = text_field(ui, tab, &format!("tree kind {id}"), &current) {
            let result = ron::from_str::<TreeNodeKind>(text.trim())
                .map_err(|e| e.to_string())
                .and_then(|kind| tab.doc.set_tree_node(id, |n| n.kind = kind));
            tab.report(result, "Changed its kind");
        }
    });
    ui.horizontal(|ui| {
        ui.label("Decorators");
        let current = ron::to_string(&node.decorators).unwrap_or_default();
        if let Some(text) = text_field(ui, tab, &format!("tree decorators {id}"), &current) {
            let result = ron::from_str(text.trim())
                .map_err(|e: ron::error::SpannedError| e.to_string())
                .and_then(|decorators| tab.doc.set_tree_node(id, |n| n.decorators = decorators));
            tab.report(result, "Changed its decorators");
        }
    });
    ui.horizontal(|ui| {
        ui.label("Completed");
        if let Some(text) = text_field(ui, tab, &format!("tree completed {id}"), &node.completed) {
            let completed = text.trim().to_owned();
            let result = tab.doc.set_tree_node(id, |n| n.completed = completed);
            tab.report(result, "Changed its completion");
        }
    });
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

fn variables(ui: &mut egui::Ui, editor: &mut Editor, tab: &mut GraphTab, registry: &NodeRegistry) {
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
                            let ty = variable.ty.resolve(&|n| registry.named_type(n)).ok();
                            if let Some(result) = typed_value(
                                ui,
                                tab,
                                &format!("default {name}"),
                                ty.as_ref(),
                                None,
                                variable.default.as_ref(),
                                variable.range,
                                variable.step,
                                editor.asset_root(),
                            ) {
                                let result = result.and_then(|value| {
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
                            if let Some(graph) = tab.type_name.clone() {
                                let data = ackee_editor_core::graph_debug::GraphDataBreakpoint {
                                    graph,
                                    variable: name.clone(),
                                };
                                let on = editor.graph_data_breakpoints().any(|d| *d == data);
                                if ui
                                    .selectable_label(on, "Break on write")
                                    .on_hover_text("Stop the game right after the graph writes this variable (reading it doesn't stop)")
                                    .clicked()
                                {
                                    editor.set_graph_data_breakpoint(data, !on);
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

/// A typed editor for a literal of `ty` (Phase 38b): a checkbox, number fields (refusing a
/// value outside `range`, or outside what an integer type holds, rather than clamping it),
/// vector fields, a rotation in degrees, a colour picker, an enum's names or the asset files of
/// the type the pin's node loads. Returns the new literal when it changed; text and unknown
/// types keep the RON text field.
#[allow(clippy::too_many_arguments)]
fn typed_value(
    ui: &mut egui::Ui,
    tab: &mut GraphTab,
    key: &str,
    ty: Option<&ackee_engine::reflect::TypeDesc>,
    asset_type: Option<ackee_engine::graph::AssetType>,
    current: Option<&PropertyLiteral>,
    range: Option<(f64, f64)>,
    step: Option<f64>,
    assets: &std::path::Path,
) -> Option<Result<Option<PropertyLiteral>, String>> {
    use ackee_editor_core::pin_values::{self, PinEditor};
    let Some(ty) = ty else {
        let text = literal_to_text(current);
        return text_field(ui, tab, key, &text).map(|t| text_to_literal(&t));
    };
    let number_of = |literal: Option<&PropertyLiteral>| match literal {
        Some(PropertyLiteral::Number(n)) => *n,
        _ => 0.0,
    };
    let vector_of = |literal: Option<&PropertyLiteral>, n: usize| match literal {
        Some(PropertyLiteral::Vector(v)) if v.len() == n => v.clone(),
        _ => vec![0.0; n],
    };
    let speed = step.unwrap_or(0.05);
    match pin_values::editor_for(ty, asset_type) {
        PinEditor::Checkbox => {
            let mut on = matches!(current, Some(PropertyLiteral::Bool(true)));
            ui.checkbox(&mut on, "")
                .changed()
                .then_some(Ok(Some(PropertyLiteral::Bool(on))))
        }
        PinEditor::Number { integer, bounds } => {
            let mut value = number_of(current);
            let field = egui::DragValue::new(&mut value).speed(if integer { 1.0 } else { speed });
            let field = if integer {
                field.fixed_decimals(0)
            } else {
                field
            };
            // An unsigned pin says so beside its field; a value it can't hold is refused with
            // the reason, not clamped.
            let unsigned = bounds.is_some_and(|(min, _)| min == 0.0);
            let response = ui.add(field);
            if unsigned {
                ui.weak("≥ 0");
            }
            response
                .changed()
                .then(|| pin_values::typed_number(value, ty, range).map(Some))
        }
        PinEditor::Vector(n) => {
            let mut values = vector_of(current, n);
            let mut changed = false;
            for value in &mut values {
                changed |= ui.add(egui::DragValue::new(value).speed(speed)).changed();
            }
            changed.then(|| pin_values::vector(&values, range).map(Some))
        }
        PinEditor::Rotation => {
            let mut angles = current.map_or([0.0; 3], pin_values::euler_degrees);
            let mut changed = false;
            for (angle, label) in angles.iter_mut().zip(["pitch", "yaw", "roll"]) {
                changed |= ui
                    .add(egui::DragValue::new(angle).speed(1.0).suffix("°"))
                    .on_hover_text(label)
                    .changed();
            }
            changed.then(|| Ok(Some(pin_values::rotation(angles))))
        }
        PinEditor::Colour => {
            let v = vector_of(current, 4);
            let mut rgba = [v[0] as f32, v[1] as f32, v[2] as f32, v[3] as f32];
            ui.color_edit_button_rgba_unmultiplied(&mut rgba)
                .changed()
                .then(|| Ok(Some(pin_values::colour(rgba))))
        }
        PinEditor::Enum(names) => {
            let selected = match current {
                Some(PropertyLiteral::Text(name)) => name.clone(),
                _ => names.first().cloned().unwrap_or_default(),
            };
            let mut choice = selected.clone();
            egui::ComboBox::from_id_salt(key)
                .selected_text(&choice)
                .show_ui(ui, |ui| {
                    for name in &names {
                        ui.selectable_value(&mut choice, name.clone(), name);
                    }
                });
            (choice != selected).then(|| pin_values::enum_value(&names, &choice).map(Some))
        }
        PinEditor::Asset(asset_type) => {
            let selected = match current {
                Some(PropertyLiteral::Text(path)) => path.clone(),
                _ => String::new(),
            };
            let mut choice = selected.clone();
            let response = egui::ComboBox::from_id_salt(key)
                .selected_text(if choice.is_empty() { "(none)" } else { &choice })
                .show_ui(ui, |ui| {
                    for path in pin_values::assets_of(assets, asset_type) {
                        ui.selectable_value(&mut choice, path.clone(), &path);
                    }
                });
            if let Some(asset_type) = asset_type {
                response
                    .response
                    .on_hover_text(format!("A {} file", asset_type.label()));
            }
            (choice != selected).then(|| pin_values::asset(assets, &choice, asset_type).map(Some))
        }
        PinEditor::Entity => {
            ui.weak("none")
                .on_hover_text("A graph can't name one of a scene's entities; wire one in.");
            None
        }
        PinEditor::Text => {
            if matches!(ty, ackee_engine::reflect::TypeDesc::String) {
                let text = match current {
                    Some(PropertyLiteral::Text(t)) => t.clone(),
                    _ => String::new(),
                };
                text_field(ui, tab, key, &text).map(|t| Ok(Some(PropertyLiteral::Text(t))))
            } else {
                let text = literal_to_text(current);
                text_field(ui, tab, key, &text).map(|t| text_to_literal(&t))
            }
        }
    }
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
                // A split struct input shows a value for each field (Phase 38c).
                let inputs: Vec<_> = ackee_editor_core::graph_arrange::shown_pins(&node, def)
                    .0
                    .into_iter()
                    .filter(|p| p.dir == PinDir::In && !p.kind.is_exec())
                    .filter(|p| body.links_to(id, &p.name).next().is_none())
                    .collect();
                if !inputs.is_empty() {
                    ui.label("Pin values");
                }
                // A variable's Set takes the variable's range and step.
                let variable = node
                    .key
                    .strip_prefix("self.set.")
                    .and_then(|name| asset.variable(name));
                let assets = editor.asset_root().to_path_buf();
                for pin in inputs {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} ({})", pin.name, pin.kind));
                        let ty = match &pin.kind {
                            ackee_engine::graph::PinKind::Value(ty) => Some(ty),
                            _ => None,
                        };
                        let (range, step) = match variable {
                            Some(v) if pin.name == "Value" => (v.range, v.step),
                            _ => (None, None),
                        };
                        if let Some(result) = typed_value(
                            ui,
                            tab,
                            &format!("pin {id} {}", pin.name),
                            ty,
                            pin.asset,
                            node.pins.get(&pin.name),
                            range,
                            step,
                            &assets,
                        ) {
                            let result = result.and_then(|value| {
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
            // A custom event's name and parameters as a signature is written (Phase 38).
            let custom = tab.doc.custom_event(&section, id);
            if let Some((event, params)) = &custom {
                use ackee_editor_core::graph_editor::{fields_text, text_fields};
                ui.horizontal(|ui| {
                    ui.label("Name");
                    if let Some(text) = text_field(ui, tab, &format!("custom name {id}"), event) {
                        let result = tab.doc.set_custom_event(&section, id, text.trim(), params);
                        tab.report(result, "Renamed the event");
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Parameters");
                    let key = format!("custom params {id}");
                    if let Some(text) = text_field(ui, tab, &key, &fields_text(params)) {
                        let result = text_fields(&text).and_then(|params| {
                            tab.doc.set_custom_event(&section, id, event, &params)
                        });
                        tab.report(result, "Changed the parameters");
                    }
                });
            }
            for (setting, value) in &node.settings {
                if custom.is_some() && matches!(setting.as_str(), "name" | "params") {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.label(setting);
                    // Text settings (a handler's name, an action's) are edited as they read,
                    // without the quotes their RON has.
                    let plain = matches!(value, PropertyLiteral::Text(_));
                    let current = match value {
                        PropertyLiteral::Text(text) => text.clone(),
                        other => literal_to_text(Some(other)),
                    };
                    if let Some(text) =
                        text_field(ui, tab, &format!("setting {id} {setting}"), &current)
                    {
                        let value = if plain {
                            Ok(Some(PropertyLiteral::Text(text)))
                        } else {
                            text_to_literal(&text)
                        };
                        let result = value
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
