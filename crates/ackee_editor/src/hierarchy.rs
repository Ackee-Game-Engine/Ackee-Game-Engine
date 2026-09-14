//! The hierarchy: the scene's entities as a tree, for selecting (Ctrl+click adds and
//! removes, Shift+click selects a range), renaming, duplicating and deleting, and dragging
//! entities onto other entities to reparent them or between them to reorder them.

use ackee_editor_core::{DropTarget, Editor, EntityKind, HierarchyRow, Preset};
use ackee_engine::ecs::Entity;
use egui::{Color32, RichText, Stroke};

use crate::app::UiState;

/// A hierarchy row being dragged (onto other rows, or onto entity fields in the inspector).
#[derive(Debug, Clone, Copy)]
pub struct RowPayload(pub Entity);

/// Pixels of indentation per level.
const INDENT: f32 = 14.0;

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    ui.horizontal(|ui| {
        ui.add_enabled_ui(editing, |ui| {
            ui.menu_button("+ Create", |ui| {
                for preset in Preset::ALL {
                    if ui.button(preset.label()).clicked() {
                        let mut desc = preset.entity();
                        if !matches!(preset, Preset::DirectionalLight | Preset::Camera) {
                            // Presets like lights sit above the point they're placed at.
                            let offset =
                                ackee_engine::prelude::Vec3::from(desc.transform.translation);
                            desc.transform.translation =
                                (editor.placement_point() + offset).to_array();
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
    let mut dropped = None;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            // Rows deeper than this belong to a collapsed entity.
            let mut collapsed_below: Option<usize> = None;
            for row in &rows {
                if filter.is_empty() {
                    match collapsed_below {
                        Some(depth) if row.depth > depth => continue,
                        _ => collapsed_below = None,
                    }
                    if row.has_children && state.collapsed.contains(&row.entity) {
                        collapsed_below = Some(row.depth);
                    }
                } else if !row.label.to_lowercase().contains(&filter) {
                    continue;
                }
                let depth = if filter.is_empty() { row.depth } else { 0 };
                if let Some(drop) = show_row(ui, editor, state, row, depth, editing) {
                    dropped = Some(drop);
                }
            }
            // Clicking empty space clears the selection; dropping there moves entities to
            // the end of the scene.
            let rest = ui.allocate_response(
                ui.available_size().max(egui::vec2(0.0, 20.0)),
                egui::Sense::click(),
            );
            if rest.clicked() {
                editor.select(None);
            }
            if editing && rest.dnd_hover_payload::<RowPayload>().is_some() {
                ui.painter().hline(
                    rest.rect.x_range(),
                    rest.rect.top() + 1.0,
                    Stroke::new(2.0, drop_color()),
                );
            }
            if editing && let Some(payload) = rest.dnd_release_payload::<RowPayload>() {
                dropped = Some((payload.0, DropTarget::Into(None)));
            }
        });

    if let Some((dragged, target)) = dropped {
        // Dragging a selected entity moves the whole selection.
        let moving = if editor.is_selected(dragged) {
            editor.selected()
        } else {
            vec![dragged]
        };
        let result = editor.reparent(&moving, target);
        state.report(result);
    }
}

fn drop_color() -> Color32 {
    Color32::from_rgb(120, 200, 255)
}

/// Draws one row. Returns a drop of a dragged row onto this one.
fn show_row(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    row: &HierarchyRow,
    depth: usize,
    editing: bool,
) -> Option<(Entity, DropTarget)> {
    let mut dropped = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.add_space(depth as f32 * INDENT);
        if row.has_children {
            let collapsed = state.collapsed.contains(&row.entity);
            if collapse_toggle(ui, collapsed)
                .on_hover_text(if collapsed { "Expand" } else { "Collapse" })
                .clicked()
                && !state.collapsed.remove(&row.entity)
            {
                state.collapsed.insert(row.entity);
            }
        } else {
            ui.add_space(INDENT);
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
            return;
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
        // Children a prefab defines are part of their instance: shown, not editable alone.
        let inherited = editing && row.path.is_none();
        let mut text = egui::text::LayoutJob::default();
        text.append(
            icon,
            0.0,
            egui::TextFormat::simple(egui::FontId::monospace(12.0), color),
        );
        let label_color = if row.prefab.is_some() {
            Color32::from_rgb(120, 190, 255)
        } else if inherited {
            ui.visuals().weak_text_color()
        } else {
            ui.visuals().text_color()
        };
        text.append(
            &row.label,
            8.0,
            egui::TextFormat::simple(egui::FontId::proportional(14.0), label_color),
        );
        let movable = editing && !inherited;
        let response = ui
            .add(egui::Button::selectable(
                editor.is_selected(row.entity),
                text,
            ))
            .interact(if movable {
                egui::Sense::click_and_drag()
            } else {
                egui::Sense::click()
            })
            .on_hover_text(match (&row.prefab, inherited) {
                (Some(prefab), _) => format!("Instance of {prefab}"),
                (None, true) => "Defined by the parent's prefab".to_owned(),
                (None, false) => "Scene entity".to_owned(),
            });

        if movable {
            response.dnd_set_drag_payload(RowPayload(row.entity));
            if response.dnd_hover_payload::<RowPayload>().is_some()
                && let Some(pointer) = ui.input(|i| i.pointer.interact_pos())
            {
                let target = drop_target(response.rect, pointer.y, row.entity);
                let painter = ui.painter();
                let stroke = Stroke::new(2.0, drop_color());
                match target {
                    DropTarget::Before(_) => {
                        painter.hline(response.rect.x_range(), response.rect.top(), stroke);
                    }
                    DropTarget::After(_) => {
                        painter.hline(response.rect.x_range(), response.rect.bottom(), stroke);
                    }
                    DropTarget::Into(_) => {
                        painter.rect_stroke(response.rect, 2.0, stroke, egui::StrokeKind::Inside);
                    }
                }
                if let Some(payload) = response.dnd_release_payload::<RowPayload>() {
                    dropped = Some((payload.0, target));
                }
            }
        }

        if response.clicked() {
            let modifiers = ui.input(|i| i.modifiers);
            if modifiers.command {
                editor.toggle_selected(row.entity);
            } else if modifiers.shift {
                editor.select_range(row.entity);
            } else {
                editor.select(Some(row.entity));
            }
        }
        if response.double_clicked() && movable {
            state.renaming = Some((row.entity, row.label.clone()));
        }
        response.context_menu(|ui| {
            if !editor.is_selected(row.entity) {
                editor.select(Some(row.entity));
            }
            ui.add_enabled_ui(movable, |ui| {
                ui.menu_button("Create Child", |ui| {
                    for preset in Preset::ALL {
                        if ui.button(preset.label()).clicked() {
                            let result = editor.create_in(
                                Some(row.entity),
                                preset.entity(),
                                &format!("Create {}", preset.label()),
                            );
                            state.report(result);
                            ui.close();
                        }
                    }
                });
            });
            if ui
                .add_enabled(movable, egui::Button::new("Rename"))
                .clicked()
            {
                state.renaming = Some((row.entity, row.label.clone()));
                ui.close();
            }
            if ui
                .add_enabled(movable, egui::Button::new("Duplicate"))
                .clicked()
            {
                let result = editor.duplicate_selection();
                state.report(result);
                ui.close();
            }
            if ui
                .add_enabled(movable, egui::Button::new("Delete"))
                .clicked()
            {
                let result = editor.delete_selection();
                state.report(result);
                ui.close();
            }
            if ui
                .add_enabled(movable && row.depth > 0, egui::Button::new("Unparent"))
                .on_hover_text("Move to the top level, keeping the world transform")
                .clicked()
            {
                let selected = editor.selected();
                let result = editor.reparent(&selected, DropTarget::Into(None));
                state.report(result);
                ui.close();
            }
            ui.separator();
            if ui.button("Frame in View").clicked() {
                editor.frame_selection();
                ui.close();
            }
        });
    });
    dropped
}

/// A triangle pointing right (collapsed) or down (expanded).
fn collapse_toggle(ui: &mut egui::Ui, collapsed: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(INDENT, 18.0), egui::Sense::click());
    let color = if response.hovered() {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let c = rect.center();
    let r = 4.0;
    let points = if collapsed {
        vec![
            c + egui::vec2(-r * 0.6, -r),
            c + egui::vec2(r * 0.8, 0.0),
            c + egui::vec2(-r * 0.6, r),
        ]
    } else {
        vec![
            c + egui::vec2(-r, -r * 0.6),
            c + egui::vec2(r, -r * 0.6),
            c + egui::vec2(0.0, r * 0.8),
        ]
    };
    ui.painter()
        .add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    response
}

/// Dropping on the top or bottom quarter of a row places entities before or after it;
/// anywhere else makes them its children.
fn drop_target(rect: egui::Rect, pointer_y: f32, entity: Entity) -> DropTarget {
    let fraction = (pointer_y - rect.top()) / rect.height().max(1.0);
    if fraction < 0.25 {
        DropTarget::Before(entity)
    } else if fraction > 0.75 {
        DropTarget::After(entity)
    } else {
        DropTarget::Into(Some(entity))
    }
}
