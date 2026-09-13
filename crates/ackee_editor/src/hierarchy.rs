//! The hierarchy: every entity in the scene, for selecting, renaming, reordering,
//! duplicating and deleting.

use ackee_editor_core::{Editor, EntityKind, Preset};
use egui::{Color32, RichText};

use crate::app::UiState;

/// Dragged within the hierarchy to reorder.
#[derive(Debug, Clone, Copy)]
struct RowPayload(usize);

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    ui.horizontal(|ui| {
        ui.add_enabled_ui(editing, |ui| {
            ui.menu_button("+ Create", |ui| {
                for preset in Preset::ALL {
                    if ui.button(preset.label()).clicked() {
                        let mut desc = preset.entity();
                        if !matches!(preset, Preset::DirectionalLight | Preset::Camera) {
                            desc.transform.translation = editor.placement_point().to_array();
                        }
                        let result = editor.create(desc, &format!("Create {}", preset.label()));
                        state.report(result);
                    }
                }
            });
        });
        ui.add(
            egui::TextEdit::singleline(&mut state.hierarchy_filter)
                .hint_text("Filter")
                .desired_width(f32::INFINITY),
        );
    });
    if !editing {
        ui.label(
            RichText::new("Playing: showing the live game world")
                .small()
                .weak(),
        );
    }
    ui.separator();

    let filter = state.hierarchy_filter.to_lowercase();
    let rows = editor.hierarchy();
    let selection = editor.selection();
    let mut reorder = None;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            for row in rows {
                if !filter.is_empty() && !row.label.to_lowercase().contains(&filter) {
                    continue;
                }
                if let Some((entity, name)) = &mut state.renaming
                    && *entity == row.entity
                {
                    let response = ui.text_edit_singleline(name);
                    response.request_focus();
                    if response.lost_focus() {
                        let (entity, name) = state.renaming.take().expect("renaming");
                        if !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            let result = editor.rename(entity, &name);
                            state.report(result);
                        }
                    }
                    continue;
                }

                let (icon, color) = match row.kind {
                    EntityKind::Camera => ("C", Color32::from_rgb(150, 200, 255)),
                    EntityKind::Light => ("L", Color32::from_rgb(255, 214, 90)),
                    EntityKind::Mesh => ("M", Color32::from_rgb(180, 180, 190)),
                    EntityKind::Sprite => ("I", Color32::from_rgb(240, 170, 120)),
                    EntityKind::Particles => ("*", Color32::from_rgb(255, 150, 60)),
                    EntityKind::Physics => ("P", Color32::from_rgb(140, 220, 150)),
                    EntityKind::Script => ("S", Color32::from_rgb(220, 150, 240)),
                    EntityKind::Empty => ("-", Color32::GRAY),
                };
                let mut text = egui::text::LayoutJob::default();
                text.append(
                    icon,
                    0.0,
                    egui::TextFormat::simple(egui::FontId::monospace(12.0), color),
                );
                let label_color = if row.prefab.is_some() {
                    Color32::from_rgb(120, 190, 255)
                } else {
                    ui.visuals().text_color()
                };
                text.append(
                    &row.label,
                    8.0,
                    egui::TextFormat::simple(egui::FontId::proportional(14.0), label_color),
                );
                let response = ui
                    .add(egui::Button::selectable(
                        selection == Some(row.entity),
                        text,
                    ))
                    .on_hover_text(match &row.prefab {
                        Some(prefab) => format!("Instance of {prefab}"),
                        None => "Scene entity".to_owned(),
                    });
                let response = match row.index {
                    Some(index) if editing => {
                        response.dnd_set_drag_payload(RowPayload(index));
                        if let Some(from) = response.dnd_release_payload::<RowPayload>() {
                            reorder = Some((from.0, index));
                        }
                        response
                    }
                    _ => response,
                };
                if response.clicked() {
                    editor.select(Some(row.entity));
                }
                if response.double_clicked() && editing {
                    state.renaming = Some((row.entity, row.label.clone()));
                }
                response.context_menu(|ui| {
                    editor.select(Some(row.entity));
                    if ui
                        .add_enabled(editing, egui::Button::new("Rename"))
                        .clicked()
                    {
                        state.renaming = Some((row.entity, row.label.clone()));
                        ui.close();
                    }
                    if ui
                        .add_enabled(editing, egui::Button::new("Duplicate"))
                        .clicked()
                    {
                        let result = editor.duplicate(row.entity);
                        state.report(result);
                        ui.close();
                    }
                    if ui
                        .add_enabled(editing, egui::Button::new("Delete"))
                        .clicked()
                    {
                        let result = editor.delete(row.entity);
                        state.report(result);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Frame in View").clicked() {
                        editor.frame_selection();
                        ui.close();
                    }
                });
            }
            // Clicking empty space clears the selection.
            let rest = ui.allocate_response(
                ui.available_size().max(egui::vec2(0.0, 20.0)),
                egui::Sense::click(),
            );
            if rest.clicked() {
                editor.select(None);
            }
        });
    if let Some((from, to)) = reorder
        && from != to
    {
        let result = editor.reorder(from, to);
        state.report(result);
    }
}
