//! The terrain panel's generator graph and scatter editors (Phase 51h): a generator's nodes on
//! a small canvas, wired as they read each other, the selected node's settings, its seed, and
//! a live preview of any node over the whole terrain (evaluated on the GPU in the background,
//! held to the CPU); and a scatter's layers with their samplers and the scene's objects to keep
//! clear of. Edits go into the file in memory with its own undo; Apply writes it and rebuilds
//! the tiles it reaches.

use std::sync::mpsc::{Receiver, channel};

use ackee_editor_core::Editor;
use ackee_editor_core::terrain_files::{
    TerrainPreview, add_node, default_op, node_kinds, op_kind, preview_graph, remove_node,
    rename_node,
};
use ackee_engine::ecs::Entity;
use ackee_engine::terragen::graph::{Graph, Op};
use ackee_engine::terragen::scatter::{Place, Sampler, Scatter, ScatterLayer};
use ackee_engine::terrain::StackSource;
use egui::{Color32, Pos2, RichText, Sense, Stroke, Vec2, pos2, vec2};

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// A change to the generator graph, made once the panel has finished drawing.
type GraphEdit = Box<dyn FnOnce(&mut Graph) -> Result<(), String>>;

/// The editors' state in the terrain panel.
#[derive(Default)]
pub struct GeneratorPanel {
    /// The generator file being edited, as the stack names it.
    pub file: Option<String>,
    pub selected: Option<String>,
    pub new_kind: String,
    pub rename: String,
    /// The node the preview shows (the height output by default).
    pub preview_node: Option<String>,
    preview: Option<(TerrainPreview, egui::TextureHandle)>,
    pending: Option<Receiver<Result<TerrainPreview, String>>>,
    /// The graph the last preview was asked for, so an edit asks again.
    previewed: Option<(Graph, String)>,
    /// The scatter file being edited, and its selected layer.
    pub scatter_file: Option<String>,
    pub scatter_layer: usize,
}

impl std::fmt::Debug for GeneratorPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeneratorPanel")
            .field("file", &self.file)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl Clone for GeneratorPanel {
    fn clone(&self) -> Self {
        Self {
            file: self.file.clone(),
            selected: self.selected.clone(),
            new_kind: self.new_kind.clone(),
            rename: self.rename.clone(),
            preview_node: self.preview_node.clone(),
            scatter_file: self.scatter_file.clone(),
            scatter_layer: self.scatter_layer,
            ..Default::default()
        }
    }
}

/// Each node's column: how many reads lie between it and a node that reads nothing.
fn depths(graph: &Graph) -> Vec<usize> {
    let mut depth = vec![0usize; graph.nodes.len()];
    for (i, node) in graph.nodes.iter().enumerate() {
        for input in Graph::node_inputs(&node.op) {
            if let Some(j) = graph.nodes.iter().position(|n| n.name == input) {
                depth[i] = depth[i].max(depth[j] + 1);
            }
        }
    }
    depth
}

/// The canvas: a box a node, in columns by depth, wires from what a node reads.
fn canvas(ui: &mut egui::Ui, graph: &Graph, selected: &mut Option<String>) {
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
        (tallest as f32 * 26.0 + 12.0).min(320.0),
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::INSET);
    let column_width = (rect.width() - 12.0) / columns as f32;
    let box_size = vec2((column_width - 14.0).clamp(40.0, 120.0), 20.0);
    let position = |i: usize| -> Pos2 {
        let (c, r) = at[i];
        pos2(
            rect.left() + 6.0 + c as f32 * column_width,
            rect.top() + 6.0 + r as f32 * 26.0,
        )
    };
    for (i, node) in graph.nodes.iter().enumerate() {
        for input in Graph::node_inputs(&node.op) {
            if let Some(j) = graph.nodes.iter().position(|n| n.name == input) {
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
    let outputs = &graph.outputs;
    for (i, node) in graph.nodes.iter().enumerate() {
        let min = position(i);
        let r = egui::Rect::from_min_size(min, box_size);
        let is_selected = selected.as_deref() == Some(node.name.as_str());
        let is_output = outputs.height == node.name
            || outputs.splat.iter().any(|s| s.mask == node.name)
            || outputs.density.as_deref() == Some(&node.name)
            || outputs.biome.as_deref() == Some(&node.name)
            || outputs.flow.as_deref() == Some(&node.name);
        painter.rect_filled(
            r,
            3.0,
            if is_selected {
                theme::ACCENT_TINT
            } else {
                theme::RAISED
            },
        );
        painter.rect_stroke(
            r,
            3.0,
            Stroke::new(
                1.0,
                if is_output {
                    theme::ACCENT
                } else {
                    theme::LINE
                },
            ),
            egui::StrokeKind::Inside,
        );
        painter.text(
            r.left_center() + vec2(4.0, 0.0),
            egui::Align2::LEFT_CENTER,
            &node.name,
            egui::FontId::proportional(10.5),
            theme::TEXT,
        );
        if response.clicked()
            && let Some(pointer) = response.interact_pointer_pos()
            && r.contains(pointer)
        {
            *selected = Some(node.name.clone());
        }
    }
}

/// A node's settings: numbers as drag values, inputs as the earlier nodes' names. Returns
/// whether anything changed.
fn node_settings(ui: &mut egui::Ui, op: &mut Op, earlier: &[String]) -> bool {
    let mut changed = false;
    fn number(ui: &mut egui::Ui, label: &str, value: &mut f32, speed: f64) -> bool {
        ui.label(label);
        let changed = ui.add(egui::DragValue::new(value).speed(speed)).changed();
        ui.end_row();
        changed
    }
    let mut changed_inputs = false;
    {
        let inputs = ackee_engine::terragen::graph::Graph::inputs_mut(op);
        for (k, input) in inputs.into_iter().enumerate() {
            ui.label(format!("input {}", k + 1));
            egui::ComboBox::from_id_salt(("terrain_node_input", k))
                .selected_text(input.as_str())
                .show_ui(ui, |ui| {
                    for name in earlier {
                        if ui.selectable_label(input == name, name).clicked() {
                            *input = name.clone();
                            changed_inputs = true;
                        }
                    }
                });
            ui.end_row();
        }
    }
    use Op::*;
    match op {
        Fbm {
            frequency,
            octaves,
            lacunarity,
            gain,
        }
        | Ridged {
            frequency,
            octaves,
            lacunarity,
            gain,
        }
        | Billow {
            frequency,
            octaves,
            lacunarity,
            gain,
        } => {
            changed |= number(ui, "frequency", frequency, 0.05);
            ui.label("octaves");
            changed |= ui
                .add(egui::DragValue::new(octaves).range(1..=12))
                .changed();
            ui.end_row();
            changed |= number(ui, "lacunarity", lacunarity, 0.01);
            changed |= number(ui, "gain", gain, 0.01);
        }
        Worley { frequency, jitter } => {
            changed |= number(ui, "frequency", frequency, 0.05);
            changed |= number(ui, "jitter", jitter, 0.01);
        }
        DomainWarp {
            frequency,
            strength,
            curl,
            ..
        } => {
            changed |= number(ui, "frequency", frequency, 0.05);
            changed |= number(ui, "strength", strength, 0.0005);
            ui.label("curl");
            changed |= ui.checkbox(curl, "").changed();
            ui.end_row();
        }
        Constant(value) => changed |= number(ui, "value", value, 0.01),
        Ramp { from, to } => {
            changed |= number(ui, "from x", &mut from.0, 0.01);
            changed |= number(ui, "from z", &mut from.1, 0.01);
            changed |= number(ui, "to x", &mut to.0, 0.01);
            changed |= number(ui, "to z", &mut to.1, 0.01);
        }
        IslandFalloff { radius, power } => {
            changed |= number(ui, "radius", radius, 0.005);
            changed |= number(ui, "power", power, 0.05);
        }
        Mountain {
            center,
            radius,
            height,
        } => {
            changed |= number(ui, "centre x", &mut center.0, 0.005);
            changed |= number(ui, "centre z", &mut center.1, 0.005);
            changed |= number(ui, "radius", radius, 0.005);
            changed |= number(ui, "height", height, 0.01);
        }
        Crater {
            center,
            radius,
            depth,
            rim,
        } => {
            changed |= number(ui, "centre x", &mut center.0, 0.005);
            changed |= number(ui, "centre z", &mut center.1, 0.005);
            changed |= number(ui, "radius", radius, 0.005);
            changed |= number(ui, "depth", depth, 0.005);
            changed |= number(ui, "rim", rim, 0.005);
        }
        Plateau {
            height, sharpness, ..
        } => {
            changed |= number(ui, "height", height, 0.01);
            changed |= number(ui, "sharpness", sharpness, 0.05);
        }
        Scale { scale, offset, .. } => {
            changed |= number(ui, "scale", scale, 0.01);
            changed |= number(ui, "offset", offset, 0.01);
        }
        Terrace {
            steps, sharpness, ..
        } => {
            ui.label("steps");
            changed |= ui.add(egui::DragValue::new(steps).range(1..=64)).changed();
            ui.end_row();
            changed |= number(ui, "sharpness", sharpness, 0.01);
        }
        Blur { radius, .. } => {
            ui.label("radius");
            changed |= ui.add(egui::DragValue::new(radius).range(0..=32)).changed();
            ui.end_row();
        }
        Clamp { min, max, .. } => {
            changed |= number(ui, "min", min, 0.01);
            changed |= number(ui, "max", max, 0.01);
        }
        Level {
            in_min,
            in_max,
            out_min,
            out_max,
            ..
        } => {
            changed |= number(ui, "in min", in_min, 0.01);
            changed |= number(ui, "in max", in_max, 0.01);
            changed |= number(ui, "out min", out_min, 0.01);
            changed |= number(ui, "out max", out_max, 0.01);
        }
        HydraulicErosion { settings, .. } => {
            ui.label("iterations");
            changed |= ui
                .add(egui::DragValue::new(&mut settings.iterations).range(0..=400))
                .changed();
            ui.end_row();
            changed |= number(ui, "rain", &mut settings.rain, 0.001);
            changed |= number(ui, "evaporation", &mut settings.evaporation, 0.001);
            changed |= number(ui, "capacity", &mut settings.capacity, 0.001);
            changed |= number(ui, "dissolve", &mut settings.dissolve, 0.01);
            changed |= number(ui, "deposit", &mut settings.deposit, 0.01);
        }
        ThermalErosion {
            iterations, angle, ..
        } => {
            ui.label("iterations");
            changed |= ui
                .add(egui::DragValue::new(iterations).range(0..=200))
                .changed();
            ui.end_row();
            changed |= number(ui, "angle", angle, 0.5);
        }
        DropletErosion {
            droplets,
            lifetime,
            rounds,
            ..
        } => {
            ui.label("drops a tile");
            changed |= ui.add(egui::DragValue::new(droplets)).changed();
            ui.end_row();
            ui.label("lifetime");
            changed |= ui
                .add(egui::DragValue::new(lifetime).range(1..=200))
                .changed();
            ui.end_row();
            ui.label("rounds");
            changed |= ui.add(egui::DragValue::new(rounds).range(1..=8)).changed();
            ui.end_row();
        }
        RiverCarve {
            threshold, depth, ..
        } => {
            changed |= number(ui, "threshold", threshold, 0.005);
            changed |= number(ui, "depth", depth, 0.0005);
        }
        Slope {
            min, max, blend, ..
        }
        | Height {
            min, max, blend, ..
        } => {
            changed |= number(ui, "min", min, 0.1);
            changed |= number(ui, "max", max, 0.1);
            changed |= number(ui, "blend", blend, 0.05);
        }
        _ => {
            ui.label(RichText::new("edited as text").color(theme::TEXT_TERTIARY));
            ui.end_row();
        }
    }
    changed || changed_inputs
}

/// The generator card, for a terrain whose stack has a generator.
pub fn generator_card(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, entity: Entity) {
    let Ok(stack) = editor.terrain_stack(entity) else {
        return;
    };
    let files: Vec<String> = stack
        .iter()
        .filter_map(|layer| match &layer.source {
            StackSource::Generator { graph } => Some(graph.clone()),
            _ => None,
        })
        .collect();
    if files.is_empty() {
        return;
    }
    let panel = &mut state.terrain.generator;
    if panel.file.as_ref().is_none_or(|f| !files.contains(f)) {
        panel.file = files.first().cloned();
    }
    let Some(name) = panel.file.clone() else {
        return;
    };
    let manifest_dir = editor
        .terrain_desc(entity)
        .map(|desc| editor.asset_root().join(desc.asset))
        .and_then(|path| path.parent().map(std::path::Path::to_path_buf))
        .unwrap_or_default();
    let (graph, can_undo, can_redo, dirty) = match editor.terrain_graph_file(entity, &name) {
        Ok(file) => (
            file.value().clone(),
            file.can_undo(),
            file.can_redo(),
            file.dirty(),
        ),
        Err(error) => {
            ui.colored_label(theme::ERROR, error);
            return;
        }
    };
    let mut edit: Option<GraphEdit> = None;
    let (mut undo, mut redo, mut apply) = (false, false, false);
    widgets::card(
        ui,
        "terrain generator",
        Icon::Graph,
        theme::GRAPH,
        "Generator",
        dirty.then_some(("edited", theme::WARNING)),
        |_| {},
        |ui| {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("terrain_generator_file")
                    .selected_text(&name)
                    .show_ui(ui, |ui| {
                        for file in &files {
                            ui.selectable_value(&mut panel.file, Some(file.clone()), file);
                        }
                    });
                ui.label("seed");
                let mut seed = graph.seed;
                if ui.add(egui::DragValue::new(&mut seed)).changed() {
                    edit = Some(Box::new(move |g: &mut Graph| {
                        g.seed = seed;
                        Ok(())
                    }));
                }
            });
            ui.horizontal(|ui| {
                undo = ui
                    .add_enabled(can_undo, egui::Button::new("Undo"))
                    .clicked();
                redo = ui
                    .add_enabled(can_redo, egui::Button::new("Redo"))
                    .clicked();
                apply = ui
                    .add_enabled(dirty, egui::Button::new("Apply"))
                    .on_hover_text("Write the graph and rebuild the terrain from it")
                    .clicked();
            });
            canvas(ui, &graph, &mut panel.selected);
            // The selected node.
            if let Some(selected) = panel.selected.clone()
                && let Some(index) = graph.nodes.iter().position(|n| n.name == selected)
            {
                let node = &graph.nodes[index];
                ui.label(
                    RichText::new(format!("{} — {}", node.name, op_kind(&node.op)))
                        .size(12.0)
                        .color(theme::TEXT),
                );
                let earlier: Vec<String> = graph.nodes[..index]
                    .iter()
                    .map(|n| n.name.clone())
                    .collect();
                let mut op = node.op.clone();
                egui::Grid::new("terrain_node_settings")
                    .num_columns(2)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        if node_settings(ui, &mut op, &earlier) {
                            let target = selected.clone();
                            edit = Some(Box::new(move |g: &mut Graph| {
                                if let Some(n) = g.nodes.iter_mut().find(|n| n.name == target) {
                                    n.op = op;
                                }
                                Ok(())
                            }));
                        }
                    });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut panel.rename)
                            .hint_text("new name")
                            .desired_width(110.0),
                    );
                    if ui.button("Rename").clicked() && !panel.rename.trim().is_empty() {
                        let (from, to) = (selected.clone(), panel.rename.trim().to_owned());
                        panel.selected = Some(to.clone());
                        edit = Some(Box::new(move |g: &mut Graph| rename_node(g, &from, &to)));
                    }
                    if ui.button("Height output").clicked() {
                        let target = selected.clone();
                        edit = Some(Box::new(move |g: &mut Graph| {
                            g.outputs.height = target;
                            Ok(())
                        }));
                    }
                    if ui.button("Remove").clicked() {
                        let target = selected.clone();
                        panel.selected = None;
                        edit = Some(Box::new(move |g: &mut Graph| remove_node(g, &target)));
                    }
                });
            }
            // A new node, reading the selected one.
            ui.horizontal(|ui| {
                if panel.new_kind.is_empty() {
                    panel.new_kind = "Fbm".into();
                }
                egui::ComboBox::from_id_salt("terrain_new_node")
                    .selected_text(panel.new_kind.as_str())
                    .show_ui(ui, |ui| {
                        for kind in node_kinds() {
                            ui.selectable_value(&mut panel.new_kind, (*kind).to_owned(), *kind);
                        }
                    });
                if widgets::button(ui, Some(Icon::Plus), "Add node", ButtonKind::Normal).clicked() {
                    let reads = panel
                        .selected
                        .clone()
                        .unwrap_or_else(|| graph.outputs.height.clone());
                    if let Some(op) = default_op(&panel.new_kind, &reads, &reads) {
                        let kind = panel.new_kind.to_ascii_lowercase();
                        edit = Some(Box::new(move |g: &mut Graph| {
                            add_node(g, &kind, op);
                            Ok(())
                        }));
                    }
                }
            });
            // The preview: of the selected node, or the height.
            let node = panel
                .selected
                .clone()
                .unwrap_or_else(|| graph.outputs.height.clone());
            if panel.pending.is_none()
                && panel
                    .previewed
                    .as_ref()
                    .is_none_or(|(g, n)| *g != graph || *n != node)
            {
                let (send, receive) = channel();
                let (g, dir, n) = (graph.clone(), manifest_dir.clone(), node.clone());
                std::thread::spawn(move || {
                    let _ = send.send(preview_graph(&g, &dir, &n, 192));
                });
                panel.pending = Some(receive);
                panel.previewed = Some((graph.clone(), node.clone()));
            }
            if let Some(receive) = &panel.pending {
                match receive.try_recv() {
                    Ok(Ok(preview)) => {
                        let image = egui::ColorImage::from_rgba_unmultiplied(
                            [preview.width as usize, preview.height as usize],
                            &preview.image.rgba8,
                        );
                        let texture = ui.ctx().load_texture(
                            "terrain generator preview",
                            image,
                            egui::TextureOptions::LINEAR,
                        );
                        panel.preview = Some((preview, texture));
                        panel.pending = None;
                    }
                    Ok(Err(error)) => {
                        ui.colored_label(theme::ERROR, error);
                        panel.pending = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        ui.ctx().request_repaint();
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => panel.pending = None,
                }
            }
            if let Some((preview, texture)) = &panel.preview {
                let side = ui.available_width().min(260.0);
                let aspect = preview.height as f32 / preview.width.max(1) as f32;
                ui.image((texture.id(), Vec2::new(side, side * aspect)));
                ui.label(
                    RichText::new(format!(
                        "`{}` on the {} in {:.2} s{}",
                        preview.node,
                        if preview.gpu { "GPU" } else { "CPU" },
                        preview.seconds,
                        if panel.pending.is_some() {
                            ", updating"
                        } else {
                            ""
                        }
                    ))
                    .size(10.5)
                    .color(theme::TEXT_TERTIARY),
                );
            }
        },
    );
    if let Ok(file) = editor.terrain_graph_file(entity, &name) {
        if let Some(change) = edit {
            let result = file.edit(change);
            state.report(result);
        }
        if undo {
            file.undo();
        }
        if redo {
            file.redo();
        }
    }
    if apply {
        let result = editor.apply_terrain_files(entity);
        if let Some(rebuilt) = state.report(result) {
            state.notify(format!("applied `{name}`: {} tiles rebuilt", rebuilt.len()));
        }
    }
}

/// The scatter card, for a terrain whose stack has a scatter.
pub fn scatter_card(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, entity: Entity) {
    let Ok(stack) = editor.terrain_stack(entity) else {
        return;
    };
    let files: Vec<String> = stack
        .iter()
        .filter_map(|layer| match &layer.source {
            StackSource::Scatter { scatter } => Some(scatter.clone()),
            _ => None,
        })
        .collect();
    if files.is_empty() {
        return;
    }
    let panel = &mut state.terrain.generator;
    if panel
        .scatter_file
        .as_ref()
        .is_none_or(|f| !files.contains(f))
    {
        panel.scatter_file = files.first().cloned();
    }
    let Some(name) = panel.scatter_file.clone() else {
        return;
    };
    let (scatter, dirty) = match editor.terrain_scatter_file(entity, &name) {
        Ok(file) => (file.value().clone(), file.dirty()),
        Err(error) => {
            ui.colored_label(theme::ERROR, error);
            return;
        }
    };
    let mut next: Option<Scatter> = None;
    let (mut apply, mut keep_clear, mut undo) = (false, false, false);
    widgets::card(
        ui,
        "terrain scatter",
        Icon::Particles,
        theme::OK,
        "Scatter",
        dirty.then_some(("edited", theme::WARNING)),
        |_| {},
        |ui| {
            let mut edited = scatter.clone();
            let mut changed = false;
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("terrain_scatter_file")
                    .selected_text(&name)
                    .show_ui(ui, |ui| {
                        for file in &files {
                            ui.selectable_value(&mut panel.scatter_file, Some(file.clone()), file);
                        }
                    });
                ui.label("seed");
                changed |= ui.add(egui::DragValue::new(&mut edited.seed)).changed();
                ui.label("cell");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut edited.cell)
                            .range(4.0..=1024.0)
                            .suffix(" m"),
                    )
                    .changed();
            });
            ui.horizontal(|ui| {
                for (i, layer) in scatter.layers.iter().enumerate() {
                    if widgets::chip(ui, panel.scatter_layer == i, &layer.name).clicked() {
                        panel.scatter_layer = i;
                    }
                }
                if ui.small_button("+").clicked() {
                    edited.layers.push(ScatterLayer {
                        name: format!("layer {}", edited.layers.len() + 1),
                        place: Place::Tree(0),
                        radius: 4.0,
                        density: 1.0,
                        slope: None,
                        height: None,
                        biomes: Vec::new(),
                        splat: None,
                        scale: (0.8, 1.2),
                        tilt: 0.0,
                        runtime: false,
                        sampler: Sampler::Surface,
                        impostor: None,
                        tags: Default::default(),
                    });
                    panel.scatter_layer = edited.layers.len() - 1;
                    changed = true;
                }
            });
            if let Some(layer) = edited.layers.get_mut(panel.scatter_layer) {
                egui::Grid::new("terrain_scatter_layer")
                    .num_columns(2)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        ui.label("name");
                        changed |= ui.text_edit_singleline(&mut layer.name).changed();
                        ui.end_row();
                        ui.label("places");
                        match &mut layer.place {
                            Place::Tree(index) => {
                                ui.horizontal(|ui| {
                                    ui.label("tree layer");
                                    changed |= ui.add(egui::DragValue::new(index)).changed();
                                });
                            }
                            Place::Prefab(path) => {
                                changed |= ui.text_edit_singleline(path).changed();
                            }
                        }
                        ui.end_row();
                        for (label, value, speed) in [
                            ("radius", &mut layer.radius, 0.1),
                            ("density", &mut layer.density, 0.01),
                            ("tilt", &mut layer.tilt, 0.5),
                        ] {
                            ui.label(label);
                            changed |= ui.add(egui::DragValue::new(value).speed(speed)).changed();
                            ui.end_row();
                        }
                        ui.label("slope");
                        let mut slope = layer.slope.unwrap_or((0.0, 90.0));
                        ui.horizontal(|ui| {
                            changed |= ui
                                .add(egui::DragValue::new(&mut slope.0).suffix("°"))
                                .changed();
                            changed |= ui
                                .add(egui::DragValue::new(&mut slope.1).suffix("°"))
                                .changed();
                        });
                        if slope != (0.0, 90.0) || layer.slope.is_some() {
                            layer.slope = Some(slope);
                        }
                        ui.end_row();
                        ui.label("runtime");
                        changed |= ui
                            .checkbox(&mut layer.runtime, "grown by the game")
                            .changed();
                        ui.end_row();
                        ui.label("tags").on_hover_text(
                            "Only where the tags of the areas a point falls in match, \
                             as in Ground.Wet, !Area.Village",
                        );
                        let mut text = layer.tags.to_string();
                        if ui.text_edit_singleline(&mut text).changed() {
                            layer.tags =
                                ackee_engine::gameplay::rules::tags::TagQuery::parse(&text);
                            changed = true;
                        }
                        ui.end_row();
                        ui.label("sampler");
                        let current = match &layer.sampler {
                            Sampler::Surface => "surface",
                            Sampler::Spline { .. } => "spline",
                            Sampler::Volume { .. } => "volume",
                        };
                        let mut choice = current;
                        egui::ComboBox::from_id_salt("terrain_scatter_sampler")
                            .selected_text(choice)
                            .show_ui(ui, |ui| {
                                for option in ["surface", "spline", "volume"] {
                                    ui.selectable_value(&mut choice, option, option);
                                }
                            });
                        if choice != current {
                            layer.sampler = match choice {
                                "spline" => Sampler::Spline {
                                    spline: "road.spline.ron".into(),
                                    spacing: 8.0,
                                    offset: 4.0,
                                    jitter: 0.5,
                                },
                                "volume" => Sampler::Volume {
                                    min: [0.0, 0.0, 0.0],
                                    max: [100.0, 1000.0, 100.0],
                                },
                                _ => Sampler::Surface,
                            };
                            changed = true;
                        }
                        ui.end_row();
                        match &mut layer.sampler {
                            Sampler::Spline {
                                spline,
                                spacing,
                                offset,
                                jitter,
                            } => {
                                ui.label("spline");
                                changed |= ui.text_edit_singleline(spline).changed();
                                ui.end_row();
                                for (label, value) in
                                    [("spacing", spacing), ("offset", offset), ("jitter", jitter)]
                                {
                                    ui.label(label);
                                    changed |=
                                        ui.add(egui::DragValue::new(value).speed(0.1)).changed();
                                    ui.end_row();
                                }
                            }
                            Sampler::Volume { min, max } => {
                                for (label, corner) in [("min", min), ("max", max)] {
                                    ui.label(label);
                                    ui.horizontal(|ui| {
                                        for v in corner.iter_mut() {
                                            changed |= ui.add(egui::DragValue::new(v)).changed();
                                        }
                                    });
                                    ui.end_row();
                                }
                            }
                            Sampler::Surface => {}
                        }
                    });
                if ui.button("Remove layer").clicked() {
                    edited.layers.remove(panel.scatter_layer);
                    panel.scatter_layer = panel.scatter_layer.saturating_sub(1);
                    changed = true;
                }
            }
            ui.label(
                RichText::new(format!(
                    "{} placed objects kept clear of, {} tagged areas",
                    edited.obstacles.len(),
                    edited.areas.len()
                ))
                .size(11.0)
                .color(theme::TEXT_TERTIARY),
            );
            ui.horizontal(|ui| {
                keep_clear = ui
                    .button("Keep clear of the scene")
                    .on_hover_text(
                        "Take every collider on the terrain as an obstacle, and every tagged \
                         trigger as an area",
                    )
                    .clicked();
                undo = ui.button("Undo").clicked();
                apply = ui.add_enabled(dirty, egui::Button::new("Apply")).clicked();
            });
            if changed {
                next = Some(edited);
            }
        },
    );
    if keep_clear {
        let result = editor
            .terrain_obstacles(entity)
            .and_then(|found| Ok((found, editor.terrain_tag_areas(entity)?)));
        if let Some((found, areas)) = state.report(result) {
            let mut edited = next.take().unwrap_or_else(|| scatter.clone());
            edited.obstacles = found;
            edited.areas = areas;
            next = Some(edited);
        }
    }
    if let Ok(file) = editor.terrain_scatter_file(entity, &name) {
        if let Some(edited) = next {
            let result = file.edit(move |s| {
                *s = edited;
                Ok(())
            });
            state.report(result);
        }
        if undo {
            file.undo();
        }
    }
    if apply {
        let result = editor.apply_terrain_files(entity);
        if let Some(rebuilt) = state.report(result) {
            state.notify(format!("applied `{name}`: {} tiles rebuilt", rebuilt.len()));
        }
    }
}
