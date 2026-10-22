//! The terrain panel's layer stack (Phase 51h): the layers top first, each shown or hidden, its
//! opacity and blend, moved, removed or selected for sculpting; new layers of every kind; and
//! collapsing the stack. Every change is one undo step that rebuilds the tiles it reaches.

use ackee_editor_core::Editor;
use ackee_engine::ecs::Entity;
use ackee_engine::terrain::{StackBlend, StackLayer, StackSource};
use egui::RichText;

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// What a layer is, for its tag.
fn kind(layer: &StackLayer) -> (&'static str, egui::Color32) {
    match &layer.source {
        StackSource::Paint { .. } => ("paint", theme::ACCENT),
        StackSource::Generator { .. } => ("generator", theme::GRAPH),
        StackSource::Spline { .. } => ("spline", theme::BLUE),
        StackSource::Rules { .. } => ("rules", theme::WARNING),
        StackSource::Scatter { .. } => ("scatter", theme::OK),
        StackSource::Water { .. } => ("water", theme::INFO),
    }
}

/// The file a layer names, if it names one.
pub fn file(layer: &StackLayer) -> Option<&str> {
    match &layer.source {
        StackSource::Paint { .. } => None,
        StackSource::Generator { graph } => Some(graph),
        StackSource::Spline { spline } => Some(spline),
        StackSource::Rules { rules } => Some(rules),
        StackSource::Scatter { scatter } => Some(scatter),
        StackSource::Water { body, .. } => Some(body),
    }
}

pub fn card(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, entity: Entity) {
    let stack = match editor.terrain_stack(entity) {
        Ok(stack) => stack,
        Err(error) => {
            ui.colored_label(theme::ERROR, error);
            return;
        }
    };
    let selected = editor.selected_terrain_layer();
    let mut changed: Option<(Vec<StackLayer>, String)> = None;
    let mut select = None;
    let mut collapse = false;
    let mut rebuild = false;
    let panel = &mut state.terrain;
    widgets::card(
        ui,
        "terrain layers",
        Icon::Views,
        theme::TEXT_SECONDARY,
        "Layers",
        Some((&format!("{}", stack.len()), theme::TEXT_TERTIARY)),
        |_| {},
        |ui| {
            if stack.is_empty() {
                ui.label(
                    RichText::new(
                        "The terrain is its tiles. Add a layer to build it from a stack: \
                         generators, roads, rules and scatters, with sculpting kept apart.",
                    )
                    .size(11.0)
                    .color(theme::TEXT_TERTIARY),
                );
            }
            // Top first, as an editor shows layers.
            for index in (0..stack.len()).rev() {
                let layer = &stack[index];
                let (tag, tint) = kind(layer);
                ui.horizontal(|ui| {
                    let mut visible = layer.visible;
                    if ui
                        .checkbox(&mut visible, "")
                        .on_hover_text("Show or hide the layer")
                        .changed()
                    {
                        let mut next = stack.clone();
                        next[index].visible = visible;
                        let verb = if visible { "Show" } else { "Hide" };
                        changed = Some((next, format!("{verb} terrain layer {}", layer.name)));
                    }
                    let paint = matches!(layer.source, StackSource::Paint { .. });
                    let label = RichText::new(&layer.name).size(12.0);
                    let response = ui.selectable_label(selected == Some(index), label);
                    if response.clicked() && paint {
                        select = Some(Some(index));
                    }
                    response.on_hover_text(match paint {
                        true => "Sculpting and painting go into the selected paint layer",
                        false => "Only paint layers take strokes",
                    });
                    ui.label(RichText::new(tag).size(10.0).color(tint));
                    if let Some(file) = file(layer) {
                        ui.label(RichText::new(file).size(10.0).color(theme::TEXT_TERTIARY));
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    let mut opacity = layer.opacity;
                    let slider = ui.add(
                        egui::Slider::new(&mut opacity, 0.0..=1.0)
                            .show_value(true)
                            .text("opacity"),
                    );
                    if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                        let mut next = stack.clone();
                        next[index].opacity = opacity;
                        changed = Some((next, format!("Terrain layer {} opacity", layer.name)));
                    }
                    let mut blend = layer.blend;
                    egui::ComboBox::from_id_salt(("terrain_layer_blend", index))
                        .width(72.0)
                        .selected_text(blend.label())
                        .show_ui(ui, |ui| {
                            for option in StackBlend::ALL {
                                ui.selectable_value(&mut blend, option, option.label());
                            }
                        });
                    if blend != layer.blend {
                        let mut next = stack.clone();
                        next[index].blend = blend;
                        changed = Some((next, format!("Terrain layer {} blend", layer.name)));
                    }
                    let up = ui
                        .add_enabled(index + 1 < stack.len(), egui::Button::new("▲").small())
                        .on_hover_text("Move up");
                    let down = ui
                        .add_enabled(index > 0, egui::Button::new("▼").small())
                        .on_hover_text("Move down");
                    if up.clicked() || down.clicked() {
                        let mut next = stack.clone();
                        let to = if up.clicked() { index + 1 } else { index - 1 };
                        next.swap(index, to);
                        changed = Some((next, format!("Move terrain layer {}", layer.name)));
                    }
                    if ui
                        .add(egui::Button::new("✕").small())
                        .on_hover_text("Remove the layer")
                        .clicked()
                    {
                        let mut next = stack.clone();
                        next.remove(index);
                        changed = Some((next, format!("Remove terrain layer {}", layer.name)));
                    }
                });
            }
            ui.separator();
            // A new layer: its kind, and the file it names (beside the manifest).
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("terrain_new_layer_kind")
                    .width(96.0)
                    .selected_text(panel.new_layer_kind.as_str())
                    .show_ui(ui, |ui| {
                        for option in ["paint", "generator", "spline", "rules", "scatter"] {
                            ui.selectable_value(
                                &mut panel.new_layer_kind,
                                option.to_owned(),
                                option,
                            );
                        }
                    });
                if panel.new_layer_kind != "paint" {
                    ui.add(
                        egui::TextEdit::singleline(&mut panel.new_layer_file)
                            .hint_text("valley.terraingen.ron")
                            .desired_width(150.0),
                    );
                }
                if widgets::button(ui, Some(Icon::Plus), "Add", ButtonKind::Normal).clicked() {
                    let file = panel.new_layer_file.trim().to_owned();
                    let source = match panel.new_layer_kind.as_str() {
                        "generator" => Some(StackSource::Generator { graph: file }),
                        "spline" => Some(StackSource::Spline { spline: file }),
                        "rules" => Some(StackSource::Rules { rules: file }),
                        "scatter" => Some(StackSource::Scatter { scatter: file }),
                        _ => Some(StackSource::Paint { tiles: Vec::new() }),
                    };
                    if let Some(source) = source {
                        let mut next = stack.clone();
                        let name = format!("{} {}", panel.new_layer_kind, next.len() + 1);
                        next.push(StackLayer {
                            name: name.clone(),
                            visible: true,
                            opacity: 1.0,
                            blend: match panel.new_layer_kind.as_str() {
                                "paint" => StackBlend::Add,
                                _ => StackBlend::Alpha,
                            },
                            source,
                        });
                        changed = Some((next, format!("Add terrain layer {name}")));
                    }
                }
            });
            ui.horizontal(|ui| {
                collapse = ui
                    .add_enabled(!stack.is_empty(), egui::Button::new("Collapse"))
                    .on_hover_text("Flatten the stack into one paint layer holding what it gives")
                    .clicked();
                rebuild = ui
                    .add_enabled(!stack.is_empty(), egui::Button::new("Rebuild"))
                    .on_hover_text("Read the stack's files again and rebuild every tile")
                    .clicked();
            });
        },
    );
    if let Some(layer) = select {
        editor.select_terrain_layer(layer);
    }
    if let Some((next, label)) = changed {
        let first = stack.is_empty();
        let result = if first {
            // A terrain without a stack keeps its tiles as a base layer under the new one.
            match next.into_iter().last() {
                Some(layer) => editor.add_terrain_layer(entity, layer, None),
                None => Ok(Vec::new()),
            }
        } else {
            editor.set_terrain_stack(entity, next, &label)
        };
        if let Some(rebuilt) = state.report(result) {
            state.notify(format!("{label}: {} tiles rebuilt", rebuilt.len()));
        }
    }
    if collapse {
        let result = editor.collapse_terrain_stack(entity);
        if state.report(result).is_some() {
            state.notify("collapsed the terrain's layers");
        }
    }
    if rebuild {
        let result = editor.rebuild_terrain_stack(entity);
        if let Some(rebuilt) = state.report(result) {
            state.notify(format!("rebuilt {} tiles", rebuilt.len()));
        }
    }
}
