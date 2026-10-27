//! The Procedural panel (Phase 79c): the scene's point-graph volumes, a volume's graph on a
//! canvas (nodes in columns by what they read, wires between them, the selected node's settings
//! as text), live regeneration inside the volume's box, and the hand edits its output keeps.
//!
//! Generated instances are the volume's children in the hierarchy, named with their point's
//! key: move or delete them like any entity, and the next regeneration remembers it.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ackee_editor_core::Editor;
use ackee_editor_core::procedural::ProceduralReport;
use ackee_engine::ecs::Entity;
use ackee_engine::pcg::graph::{Node, Op, PointGraph, catalog};
use ackee_engine::scene::format::{EntityDesc, ProceduralDesc};
use egui::{Color32, Pos2, RichText, Sense, Stroke, pos2, vec2};

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets;

/// How often live volumes are checked for changes.
const LIVE_EVERY: Duration = Duration::from_millis(250);

/// The panel's state.
#[derive(Debug, Default)]
pub struct ProceduralPanel {
    volume: Option<Entity>,
    /// The open graph: its file and what it holds.
    graph: Option<(PathBuf, PointGraph)>,
    selected: Option<String>,
    /// The selected node's op, as RON being edited.
    op_text: String,
    /// The node to add, by its place in the catalog.
    new_kind: usize,
    message: Option<(String, bool)>,
    last: Option<ProceduralReport>,
    last_live: Option<Instant>,
}

/// Regenerates the live volumes whose section, place or graph changed, a few times a second.
pub fn tick(editor: &mut Editor, ui: &mut UiState) {
    let panel = &mut ui.procedural;
    if panel.last_live.is_some_and(|t| t.elapsed() < LIVE_EVERY) {
        return;
    }
    panel.last_live = Some(Instant::now());
    for (entity, result) in editor.update_live_procedural() {
        match result {
            Ok(report) => {
                if panel.volume == Some(entity) {
                    panel.volume = Some(report.entity);
                    panel.last = Some(report);
                    // The file may have changed under the canvas.
                    panel.graph = None;
                }
            }
            Err(error) => panel.message = Some((error, true)),
        }
    }
}

fn depths(graph: &PointGraph) -> Vec<usize> {
    let mut depth = vec![0usize; graph.nodes.len()];
    if let Ok(order) = graph.order() {
        for i in order {
            for input in &graph.nodes[i].inputs {
                if let Some(j) = graph.nodes.iter().position(|n| &n.id == input) {
                    depth[i] = depth[i].max(depth[j] + 1);
                }
            }
        }
    }
    depth
}

/// The canvas: a box a node, in columns by depth, wires from what each node reads; the GPU's
/// nodes outlined in blue, spawns in the accent.
fn canvas(ui: &mut egui::Ui, graph: &PointGraph, selected: &mut Option<String>) -> bool {
    let depth = depths(graph);
    let columns = depth.iter().copied().max().unwrap_or(0) + 1;
    let mut rows = vec![0usize; columns];
    let mut at: Vec<(usize, usize)> = Vec::new();
    for &d in &depth {
        at.push((d, rows[d]));
        rows[d] += 1;
    }
    let tallest = rows.iter().copied().max().unwrap_or(1).max(1);
    let size = vec2(
        ui.available_width(),
        (tallest as f32 * 26.0 + 12.0).min(360.0),
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::INSET);
    let column_width = (rect.width() - 12.0) / columns as f32;
    let box_size = vec2((column_width - 14.0).clamp(48.0, 130.0), 20.0);
    let position = |i: usize| -> Pos2 {
        let (c, r) = at[i];
        pos2(
            rect.left() + 6.0 + c as f32 * column_width,
            rect.top() + 6.0 + r as f32 * 26.0,
        )
    };
    for (i, node) in graph.nodes.iter().enumerate() {
        for input in &node.inputs {
            if let Some(j) = graph.nodes.iter().position(|n| &n.id == input) {
                let from = position(j) + vec2(box_size.x, box_size.y * 0.5);
                let to = position(i) + vec2(0.0, box_size.y * 0.5);
                let bend = vec2((to.x - from.x).abs() * 0.5, 0.0);
                painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                    [from, from + bend, to - bend, to],
                    false,
                    Color32::TRANSPARENT,
                    Stroke::new(1.2, theme::GRAPH.gamma_multiply(0.7)),
                ));
            }
        }
    }
    let mut clicked = false;
    for (i, node) in graph.nodes.iter().enumerate() {
        let r = egui::Rect::from_min_size(position(i), box_size);
        let is_selected = selected.as_deref() == Some(node.id.as_str());
        painter.rect_filled(
            r,
            3.0,
            if is_selected {
                theme::ACCENT_TINT
            } else {
                theme::RAISED
            },
        );
        let outline = match &node.op {
            Op::Spawn { .. } => theme::ACCENT,
            op if op.on_gpu() => theme::BLUE,
            _ => theme::LINE,
        };
        painter.rect_stroke(r, 3.0, Stroke::new(1.0, outline), egui::StrokeKind::Inside);
        painter.text(
            r.left_center() + vec2(4.0, 0.0),
            egui::Align2::LEFT_CENTER,
            format!("{} · {}", node.id, node.op.kind()),
            egui::FontId::proportional(10.5),
            theme::TEXT,
        );
        if response.clicked()
            && let Some(pointer) = response.interact_pointer_pos()
            && r.contains(pointer)
        {
            *selected = Some(node.id.clone());
            clicked = true;
        }
    }
    clicked
}

fn write_graph(path: &PathBuf, graph: &PointGraph) -> Result<(), String> {
    graph.validate()?;
    std::fs::write(path, graph.to_ron())
        .map_err(|e| format!("cannot write `{}`: {e}", path.display()))
}

/// The panel.
pub fn panel(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let panel = &mut state.procedural;
    let volumes = editor.procedural_volumes();
    if panel.volume.is_some_and(|v| !volumes.contains(&v)) {
        panel.volume = None;
        panel.graph = None;
    }
    if panel.volume.is_none()
        && let Some(selected) = editor.selected().first().copied()
        && volumes.contains(&selected)
    {
        panel.volume = Some(selected);
    }
    widgets::card(
        ui,
        "procedural_volumes",
        Icon::Box,
        theme::GRAPH,
        "Volumes",
        None,
        |_| {},
        |ui| {
            if volumes.is_empty() {
                ui.label(
                    RichText::new("No point-graph volumes in the scene.")
                        .color(theme::TEXT_TERTIARY),
                );
            }
            for &entity in &volumes {
                let label = editor
                    .description(entity)
                    .and_then(|d| d.name)
                    .unwrap_or_else(|| "Volume".into());
                if ui
                    .selectable_label(panel.volume == Some(entity), label)
                    .clicked()
                {
                    panel.volume = Some(entity);
                    panel.graph = None;
                    panel.selected = None;
                    editor.select(Some(entity));
                }
            }
            if ui.button("New volume").clicked() {
                let graph = "pcg/volume.pcg.ron".to_string();
                let made = match editor.asset_root().join(&graph).exists() {
                    true => Ok(()),
                    false => editor.new_point_graph(&graph),
                };
                let created = made.and_then(|_| {
                    editor.create(
                        EntityDesc {
                            name: Some("Procedural volume".into()),
                            procedural: Some(ProceduralDesc {
                                graph,
                                ..Default::default()
                            }),
                            ..Default::default()
                        },
                        "New procedural volume",
                    )
                });
                match created {
                    Ok(entity) => panel.volume = Some(entity),
                    Err(error) => panel.message = Some((error, true)),
                }
            }
        },
    );
    let Some(volume) = panel.volume else {
        return;
    };
    let Some(section) = editor.description(volume).and_then(|d| d.procedural) else {
        return;
    };
    widgets::card(
        ui,
        "procedural_volume",
        Icon::Cube,
        theme::GRAPH,
        "Volume",
        section.runtime.then_some(("runtime", theme::INFO)),
        |_| {},
        |ui| {
            ui.label(RichText::new(&section.graph).color(theme::TEXT_SECONDARY));
            let mut live = section.live;
            let mut seed = section.seed.unwrap_or(0);
            let mut own_seed = section.seed.is_some();
            ui.horizontal(|ui| {
                let changed_live = ui.checkbox(&mut live, "Live").changed();
                let changed_own = ui.checkbox(&mut own_seed, "Own seed").changed();
                let changed_seed = own_seed && ui.add(egui::DragValue::new(&mut seed)).changed();
                if changed_live || changed_own || changed_seed {
                    let _ = editor.modify(
                        volume,
                        "Procedural volume",
                        Some("procedural-volume".into()),
                        |d| {
                            if let Some(p) = d.procedural.as_mut() {
                                p.live = live;
                                p.seed = own_seed.then_some(seed);
                            }
                        },
                    );
                }
            });
            ui.horizontal(|ui| {
                if !section.runtime && ui.button("Regenerate").clicked() {
                    match editor.regenerate_procedural(volume) {
                        Ok(report) => {
                            panel.volume = Some(report.entity);
                            panel.last = Some(report);
                            panel.message = None;
                        }
                        Err(error) => panel.message = Some((error, true)),
                    }
                }
                ui.label(format!("{} hand edits", section.edits.len()));
                if !section.edits.is_empty() && ui.button("Forget edits").clicked() {
                    match editor.clear_procedural_edits(volume) {
                        Ok(Some(report)) => {
                            panel.volume = Some(report.entity);
                            panel.last = Some(report);
                        }
                        Ok(None) => {}
                        Err(error) => panel.message = Some((error, true)),
                    }
                }
            });
            if let Some(report) = &panel.last {
                ui.label(
                    RichText::new(format!(
                        "{} instances in {} cells, {} edits ({} without their point), {:.1} ms ({:.0} fps)",
                        report.instances,
                        report.cells,
                        report.edits,
                        report.orphaned,
                        report.ms,
                        1000.0 / report.ms.max(1e-3)
                    ))
                    .color(theme::TEXT_TERTIARY),
                );
            }
            if section.runtime {
                ui.label(
                    RichText::new(format!(
                        "Generated by the game around its streaming sources: {} cells a frame within {} m.",
                        section.budget, section.radius
                    ))
                    .color(theme::TEXT_TERTIARY),
                );
            }
            if let Some((message, error)) = &panel.message {
                ui.label(RichText::new(message).color(if *error {
                    theme::ERROR
                } else {
                    theme::OK
                }));
            }
        },
    );
    // The graph, read when the volume is picked or the file changed.
    let path = editor.asset_root().join(&section.graph);
    if panel.graph.as_ref().is_none_or(|(p, _)| *p != path) {
        panel.graph = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| PointGraph::parse(&text).ok())
            .map(|g| (path.clone(), g));
    }
    let Some((path, graph)) = panel.graph.as_mut() else {
        ui.label(RichText::new("The graph file is missing or does not parse.").color(theme::ERROR));
        return;
    };
    let mut changed = false;
    widgets::card(
        ui,
        "procedural_graph",
        Icon::Spark,
        theme::GRAPH,
        "Graph",
        None,
        |_| {},
        |ui| {
            if canvas(ui, graph, &mut panel.selected) {
                panel.op_text = panel
                    .selected
                    .as_deref()
                    .and_then(|id| graph.node(id))
                    .map(|n| n.op.to_ron())
                    .unwrap_or_default();
            }
            ui.horizontal(|ui| {
                let kinds = catalog();
                egui::ComboBox::from_id_salt("procedural_new_kind")
                    .selected_text(kinds[panel.new_kind.min(kinds.len() - 1)].0.kind())
                    .show_ui(ui, |ui| {
                        for (k, (op, about)) in kinds.iter().enumerate() {
                            ui.selectable_value(&mut panel.new_kind, k, op.kind())
                                .on_hover_text(*about);
                        }
                    });
                if ui.button("Add node").clicked() {
                    let op = kinds[panel.new_kind.min(kinds.len() - 1)].0.clone();
                    let id = graph.fresh_id(&op.kind().to_lowercase());
                    let inputs = match (op.arity().0, panel.selected.clone()) {
                        (n, Some(from)) if n >= 1 => vec![from],
                        _ => Vec::new(),
                    };
                    graph.nodes.push(Node {
                        id: id.clone(),
                        op,
                        inputs,
                        at: None,
                    });
                    panel.selected = Some(id);
                    changed = true;
                }
                if let Some(id) = panel.selected.clone()
                    && ui.button("Remove node").clicked()
                {
                    graph.remove(&id);
                    panel.selected = None;
                    changed = true;
                }
            });
            let ids: Vec<String> = graph.nodes.iter().map(|n| n.id.clone()).collect();
            if let Some(id) = panel.selected.clone()
                && let Some(node) = graph.node_mut(&id)
            {
                ui.label(RichText::new(format!("{id} reads")).color(theme::TEXT_SECONDARY));
                let mut remove = None;
                for (k, input) in node.inputs.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt(("procedural_input", k))
                            .selected_text(input.as_str())
                            .show_ui(ui, |ui| {
                                for other in ids.iter().filter(|o| **o != id) {
                                    if ui.selectable_label(input == other, other).clicked() {
                                        *input = other.clone();
                                        changed = true;
                                    }
                                }
                            });
                        if ui.small_button("×").clicked() {
                            remove = Some(k);
                        }
                    });
                }
                if let Some(k) = remove {
                    node.inputs.remove(k);
                    changed = true;
                }
                if node.inputs.len() < node.op.arity().1
                    && let Some(first) = ids.iter().find(|o| **o != id)
                    && ui.small_button("Read another").clicked()
                {
                    node.inputs.push(first.clone());
                    changed = true;
                }
                ui.label(RichText::new("Settings").color(theme::TEXT_SECONDARY));
                ui.add(
                    egui::TextEdit::multiline(&mut panel.op_text)
                        .code_editor()
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                );
                if ui.button("Apply settings").clicked() {
                    match Op::parse(&panel.op_text) {
                        Ok(op) => {
                            node.op = op;
                            changed = true;
                        }
                        Err(error) => panel.message = Some((error, true)),
                    }
                }
            }
        },
    );
    if changed {
        // Written to the file: a live volume regenerates from it.
        match write_graph(path, graph) {
            Ok(()) => panel.message = Some(("Graph saved".into(), false)),
            Err(error) => {
                panel.message = Some((error, true));
                panel.graph = None;
            }
        }
    }
}
