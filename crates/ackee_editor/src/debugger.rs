//! The graph debugger's panel: where a paused graph stopped and who called it, what its
//! variables hold, the breakpoints, and the nodes it ran on the way there, with the buttons
//! that step it. The canvas still draws all this over the nodes; the panel is the same state
//! as lists, which is what a call stack and a set of variables are.

use ackee_editor_core::graph_debug::GraphBreakpoint;
use ackee_editor_core::graph_editor::section_name;
use ackee_editor_core::{Editor, PlayState};
use ackee_engine::graph::vm::StepMode;
use ackee_engine::graph::{NodeId, Section};
use egui::{Align2, CornerRadius, FontId, RichText, Sense};

use crate::app::{PendingAction, UiState};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// A row that goes to a node when it is clicked.
struct NodeRow {
    graph: String,
    section: Section,
    node: NodeId,
    title: Option<String>,
}

impl NodeRow {
    fn label(&self) -> String {
        match &self.title {
            Some(title) => title.clone(),
            None => format!("node {}", self.node.0),
        }
    }

    fn place(&self) -> String {
        // The section by its own name: the row already says it is a place in a graph.
        let section = match &self.section {
            Section::EventGraph(name) | Section::Function(name) | Section::Macro(name) => {
                name.clone()
            }
            other => section_name(other),
        };
        format!("{} / {section}", short(&self.graph))
    }
}

/// `module.Type` without its module, which every row of one game shares.
fn short(type_name: &str) -> &str {
    type_name.rsplit('.').next().unwrap_or(type_name)
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let pause = editor.graph_pause().cloned();
    header(ui, editor, pause.as_ref().map(|p| p.type_name.as_str()));

    // Everything the lists name, resolved against the open graphs in one go.
    let mut stack: Vec<NodeRow> = Vec::new();
    let mut trace: Vec<NodeRow> = Vec::new();
    let mut variables: Vec<(String, String, String)> = Vec::new();
    if let Some(pause) = &pause {
        stack = pause
            .stack
            .iter()
            .map(|frame| NodeRow {
                graph: pause.type_name.clone(),
                section: frame.section.clone(),
                node: frame.node,
                title: None,
            })
            .collect();
        trace = editor
            .graph_trace(pause.entity, &pause.type_name)
            .into_iter()
            .rev()
            .take(12)
            .map(|entry| NodeRow {
                graph: pause.type_name.clone(),
                section: entry.section,
                node: entry.node,
                title: None,
            })
            .collect();
        // A graph's variables are its component's reflected properties, live while playing.
        variables = editor
            .components(pause.entity)
            .into_iter()
            .find(|component| {
                component.qualified.as_deref() == Some(pause.type_name.as_str())
                    || component.type_name == pause.type_name
            })
            .map(|component| {
                component
                    .properties
                    .into_iter()
                    .map(|p| (p.name, p.ty.to_string(), p.value.to_string()))
                    .collect()
            })
            .unwrap_or_default();
    }
    let mut breakpoints: Vec<(GraphBreakpoint, NodeRow)> = editor
        .graph_breakpoints()
        .map(|breakpoint| {
            (
                breakpoint.clone(),
                NodeRow {
                    graph: breakpoint.graph.clone(),
                    section: breakpoint.section.to_section(),
                    node: NodeId(breakpoint.node),
                    title: None,
                },
            )
        })
        .collect();
    for row in stack
        .iter_mut()
        .chain(trace.iter_mut())
        .chain(breakpoints.iter_mut().map(|(_, row)| row))
    {
        row.title = state
            .graphs
            .node_title(editor, &row.graph, &row.section, row.node);
    }

    let mut go_to: Option<&NodeRow> = None;
    let mut remove: Option<GraphBreakpoint> = None;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            // Side by side where the dock is wide (it opens along the bottom), stacked where
            // it has been moved to a side.
            let wide = ui.available_width() > 720.0;
            let mut sections = |columns: &mut [egui::Ui]| {
                let last = columns.len() - 1;
                let ui = &mut columns[0];
                widgets::card(
                    ui,
                    "debug stack",
                    Icon::History,
                    theme::graph::PAUSED,
                    "Call stack",
                    None,
                    |_| {},
                    |ui| {
                        if stack.is_empty() {
                            hint(ui, "When a graph stops at a breakpoint, the node it stopped on and the nodes that called it list here.");
                        }
                        for (index, row) in stack.iter().enumerate() {
                            let mark = if index == 0 {
                                theme::graph::PAUSED
                            } else {
                                theme::graph::CALLER
                            };
                            if node_row(ui, row, mark, index == 0).clicked() {
                                go_to = Some(row);
                            }
                        }
                    },
                );
                if !trace.is_empty() {
                    widgets::card(
                        ui,
                        "debug trace",
                        Icon::Check,
                        theme::graph::TRACED,
                        "Ran before it",
                        None,
                        |_| {},
                        |ui| {
                            for row in &trace {
                                if node_row(ui, row, theme::graph::TRACED, false).clicked() {
                                    go_to = Some(row);
                                }
                            }
                        },
                    );
                }

                let ui = &mut columns[1.min(last)];
                widgets::card(
                    ui,
                    "debug variables",
                    Icon::Box,
                    theme::TEXT_SECONDARY,
                    "Variables",
                    None,
                    |_| {},
                    |ui| {
                        if variables.is_empty() {
                            hint(ui, "The paused graph's variables and what they hold right now.");
                        }
                        for (name, ty, value) in &variables {
                            variable_row(ui, name, ty, value);
                        }
                    },
                );

                let ui = &mut columns[last];
                widgets::card(
                    ui,
                    "debug breakpoints",
                    Icon::Stop,
                    theme::graph::BREAKPOINT,
                    &format!("Breakpoints ({})", breakpoints.len()),
                    None,
                    |_| {},
                    |ui| {
                        if breakpoints.is_empty() {
                            hint(ui, "Select a node in a graph and press F9. Breakpoints are kept in .ackee/user.ron, yours alone.");
                        }
                        for (breakpoint, row) in &breakpoints {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                if widgets::icon_button(ui, Icon::Close, "Remove this breakpoint")
                                    .clicked()
                                {
                                    remove = Some(breakpoint.clone());
                                }
                                if node_row(ui, row, theme::graph::BREAKPOINT, false).clicked() {
                                    go_to = Some(row);
                                }
                            });
                        }
                    },
                );
            };
            if wide {
                ui.columns(3, |columns| sections(columns));
            } else {
                ui.columns(1, |columns| sections(columns));
            }
        });

    if let Some(row) = go_to {
        state.pending = Some(PendingAction::ShowGraphNode {
            graph: row.graph.clone(),
            section: row.section.clone(),
            node: row.node,
        });
    }
    if let Some(breakpoint) = remove {
        editor.set_graph_breakpoint(breakpoint, false);
    }
}

/// What the debugger is doing, and the buttons that move a paused graph on.
fn header(ui: &mut egui::Ui, editor: &mut Editor, paused_in: Option<&str>) {
    ui.horizontal(|ui| {
        let (color, text) = match (editor.state(), paused_in) {
            (_, Some(graph)) => (theme::graph::PAUSED, format!("Paused in {}", short(graph))),
            (PlayState::Editing, None) => (
                theme::TEXT_DISABLED,
                "Not playing: breakpoints take effect when the game runs".to_owned(),
            ),
            (_, None) => (theme::OK, "Running: no graph is stopped".to_owned()),
        };
        ui.spacing_mut().item_spacing.x = 6.0;
        widgets::dot(ui, color);
        ui.label(RichText::new(text).color(if paused_in.is_some() {
            theme::TEXT
        } else {
            theme::TEXT_SECONDARY
        }));

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled_ui(paused_in.is_some(), |ui| {
                // Right to left, so Continue reads first.
                for (label, tip, mode) in [
                    ("Step out", "Shift+F11", StepMode::Out),
                    ("Step into", "F11", StepMode::Into),
                    ("Step over", "F10", StepMode::Over),
                ] {
                    if widgets::button(ui, None, label, ButtonKind::Normal)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        editor.graph_step(mode);
                    }
                }
                if widgets::button(ui, Some(Icon::Play), "Continue", ButtonKind::Accent)
                    .on_hover_text("F5")
                    .clicked()
                {
                    editor.graph_step(StepMode::Continue);
                }
            });
        });
    });
    ui.add_space(2.0);
}

fn hint(ui: &mut egui::Ui, text: &str) {
    // Columns justify their contents, which spreads a wrapped sentence's words apart.
    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
        ui.label(RichText::new(text).size(11.0).color(theme::TEXT_TERTIARY));
    });
}

/// A node by name, with the graph and section it is in; `current` lights the row.
fn node_row(
    ui: &mut egui::Ui,
    row: &NodeRow,
    mark: egui::Color32,
    current: bool,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), theme::ROW), Sense::click());
    let radius = CornerRadius::same(theme::RADIUS);
    if current {
        ui.painter().rect_filled(rect, radius, theme::ACCENT_TINT);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, radius, theme::HOVER);
    }
    let painter = ui.painter().with_clip_rect(rect);
    painter.circle_filled(egui::pos2(rect.left() + 10.0, rect.center().y), 3.5, mark);
    let title = painter.text(
        egui::pos2(rect.left() + 22.0, rect.center().y),
        Align2::LEFT_CENTER,
        row.label(),
        FontId::proportional(12.5),
        if current {
            theme::TEXT
        } else {
            theme::TEXT_SECONDARY
        },
    );
    painter.text(
        egui::pos2(title.right() + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        row.place(),
        FontId::monospace(10.0),
        theme::TEXT_TERTIARY,
    );
    response.on_hover_text("Show this node in its graph")
}

fn variable_row(ui: &mut egui::Ui, name: &str, ty: &str, value: &str) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), theme::ROW), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    let shown = painter.text(
        egui::pos2(rect.left() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(12.5),
        theme::TEXT_SECONDARY,
    );
    painter.text(
        egui::pos2(shown.right() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        ty,
        FontId::monospace(10.0),
        theme::TEXT_TERTIARY,
    );
    painter.text(
        egui::pos2(rect.right() - 8.0, rect.center().y),
        Align2::RIGHT_CENTER,
        value,
        FontId::monospace(11.5),
        theme::LIVE,
    );
}
