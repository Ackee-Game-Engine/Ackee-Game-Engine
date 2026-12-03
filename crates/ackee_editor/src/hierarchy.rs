//! The hierarchy: the scene's entities as a tree, for selecting (Ctrl+click adds and
//! removes, Shift+click selects a range), renaming (double-click or F2), duplicating and
//! deleting, hiding and locking (the eye and lock at the end of a row), and dragging entities
//! onto other entities to reparent them or between them to reorder them.

use ackee_editor_core::{DropTarget, Editor, EntityKind, HierarchyRow, Preset};
use ackee_engine::ecs::Entity;
use egui::{Color32, Stroke};

use crate::app::UiState;
use crate::icons::{self, Icon};
use crate::theme;
use crate::widgets;

/// A hierarchy row being dragged (onto other rows, or onto entity fields in the inspector).
#[derive(Debug, Clone, Copy)]
pub struct RowPayload(pub Entity);

/// Pixels of indentation per level.
const INDENT: f32 = 14.0;

/// The icon an entity of this kind wears in the hierarchy and the inspector, and its color.
pub fn kind_icon(kind: EntityKind) -> (Icon, Color32) {
    match kind {
        EntityKind::Camera => (Icon::Camera, Color32::from_rgb(0x8C, 0xC3, 0xF5)),
        EntityKind::Light => (Icon::Sun, theme::ACCENT),
        EntityKind::Mesh => (Icon::Cube, theme::TEXT_SECONDARY),
        EntityKind::Sprite => (Icon::Image, Color32::from_rgb(0xF0, 0x96, 0x6E)),
        EntityKind::Particles => (Icon::Particles, Color32::from_rgb(0xFF, 0x96, 0x3C)),
        EntityKind::Physics => (Icon::Capsule, Color32::from_rgb(0x8F, 0xD6, 0x94)),
        EntityKind::Script => (Icon::Code, Color32::from_rgb(0xE2, 0xA0, 0xF0)),
        EntityKind::Empty => (Icon::Empty, theme::TEXT_TERTIARY),
    }
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    ui.horizontal(|ui| {
        ui.add_enabled_ui(editing, |ui| {
            let create =
                widgets::button(ui, Some(Icon::Plus), "Create", widgets::ButtonKind::Normal);
            egui::Popup::menu(&create).show(|ui| {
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
        let width = ui.available_width();
        widgets::filter_field(ui, &mut state.hierarchy_filter, "Filter entities", width);
    });
    if editing && !editor.sub_levels().is_empty() {
        level_picker(ui, editor, state);
    }
    if !editing {
        egui::Frame::new()
            .fill(theme::STOP.gamma_multiply(0.18))
            .corner_radius(theme::RADIUS)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new("Live world: what the running game has made of the scene")
                        .size(11.5)
                        .color(theme::LIVE),
                );
            });
    }
    ui.add_space(2.0);

    let filter = state.hierarchy_filter.to_lowercase();
    let rows = editor.hierarchy();
    // A new primary selection (from the scene view, say) opens its parents so it shows.
    let primary = editor.selection();
    let follow = primary.filter(|&p| state.hierarchy_follow != Some(p));
    state.hierarchy_follow = primary;
    if let Some(entity) = follow {
        let mut parent = editor.parent_of(entity);
        while let Some(p) = parent {
            state.collapsed.remove(&p);
            parent = editor.parent_of(p);
        }
        state.hierarchy_scroll = Some((entity, 10));
    }
    let mut dropped = None;
    let mut shown = 0;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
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
                shown += 1;
                let top = ui.cursor().top();
                if let Some(drop) = show_row(ui, editor, state, row, depth, editing) {
                    dropped = Some(drop);
                }
                // Scroll a newly selected row into sight, only as far as that takes.
                if let Some((entity, tries)) = state.hierarchy_scroll
                    && entity == row.entity
                {
                    let rect = egui::Rect::from_x_y_ranges(
                        ui.max_rect().x_range(),
                        top..=ui.cursor().top(),
                    );
                    state.hierarchy_scroll = if ui.clip_rect().contains_rect(rect) || tries == 0 {
                        None
                    } else {
                        ui.scroll_to_rect_animation(
                            rect,
                            None,
                            egui::style::ScrollAnimation::none(),
                        );
                        Some((entity, tries - 1))
                    };
                }
            }
            if shown == 0 {
                if rows.is_empty() {
                    widgets::empty_state(
                        ui,
                        Icon::Empty,
                        "The scene is empty",
                        "Create an entity, or drag a prefab or a model into the viewport.",
                    );
                } else {
                    widgets::empty_state(
                        ui,
                        Icon::Search,
                        "No entity matches the filter",
                        "Clear it to see the whole scene.",
                    );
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

/// The level new entities go to, for a scene with sub-levels: the persistent scene or one of
/// its sub-levels.
fn level_picker(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("New entities go to")
                .size(11.5)
                .color(theme::TEXT_SECONDARY),
        );
        let active = editor.active_level();
        egui::ComboBox::from_id_salt("active_level")
            .selected_text(editor.level_name(active))
            .show_ui(ui, |ui| {
                for level in 0..=editor.sub_levels().len() as u32 {
                    let name = if level == 0 {
                        format!("{} (persistent)", editor.level_name(0))
                    } else {
                        editor.level_name(level)
                    };
                    if ui.selectable_label(level == active, name).clicked() {
                        let result = editor.set_active_level(level);
                        state.report(result);
                    }
                }
            });
    });
}

fn drop_color() -> Color32 {
    theme::INFO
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
        // The row's background runs the panel's width, behind the arrow and the label.
        let band = egui::Rect::from_min_size(
            egui::pos2(ui.max_rect().left(), ui.cursor().top()),
            egui::vec2(ui.max_rect().width(), theme::ROW),
        );
        let selected = editor.is_selected(row.entity);
        if selected {
            ui.painter()
                .rect_filled(band, theme::RADIUS, theme::ACCENT_TINT);
        } else if ui.rect_contains_pointer(band) {
            ui.painter().rect_filled(band, theme::RADIUS, theme::HOVER);
        }
        // A rule down from each ancestor's arrow, so a deep tree shows whose child a row is
        // without counting spaces. It runs through the gap between rows to meet the next.
        let gap = ui.spacing().item_spacing.y * 0.5;
        for level in 0..depth {
            let x = band.left() + 4.0 + level as f32 * INDENT + INDENT * 0.5;
            ui.painter().vline(
                x,
                (band.top() - gap)..=(band.bottom() + gap),
                egui::Stroke::new(1.0, theme::LINE_SOFT),
            );
        }
        ui.add_space(4.0 + depth as f32 * INDENT);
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

        let (icon, tint) = kind_icon(row.kind);
        // Children a prefab defines are part of their instance: shown, not editable alone.
        let inherited = editing && row.path.is_none();
        let hidden = editing && editor.is_hidden(row.entity);
        let label_color = if selected {
            theme::TEXT
        } else if row.prefab.is_some() {
            theme::BLUE
        } else if inherited {
            theme::TEXT_TERTIARY
        } else {
            Color32::from_rgb(0xD9, 0xD1, 0xC3)
        };
        // Hidden entities fade, and so do their children.
        let (label_color, tint) = if hidden {
            (label_color.gamma_multiply(0.45), tint.gamma_multiply(0.45))
        } else {
            (label_color, tint)
        };
        let movable = editing && !inherited;
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), theme::ROW),
            if movable {
                egui::Sense::click_and_drag()
            } else {
                egui::Sense::click()
            },
        );
        icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(
                egui::pos2(rect.left() + 9.0, rect.center().y),
                egui::Vec2::splat(13.0),
            ),
            icon,
            if selected { theme::ACCENT } else { tint },
        );
        // A top-level entity of a scene with sub-levels names its level, before the eye.
        let tag_width = if editing && row.depth == 0 && !editor.sub_levels().is_empty() {
            let tag = editor.level_name(row.level);
            let galley = ui.painter().layout_no_wrap(
                tag,
                egui::FontId::proportional(10.5),
                if row.level == editor.active_level() {
                    theme::ACCENT
                } else {
                    theme::TEXT_TERTIARY
                },
            );
            let width = galley.size().x + 8.0;
            ui.painter().galley(
                egui::pos2(
                    rect.right() - 48.0 - width,
                    rect.center().y - galley.size().y / 2.0,
                ),
                galley,
                theme::TEXT_TERTIARY,
            );
            width + 4.0
        } else {
            0.0
        };
        // The label stops short of the level, the eye and the lock.
        let label_clip =
            rect.with_max_x(rect.right() - if editing { 44.0 } else { 0.0 } - tag_width);
        ui.painter().with_clip_rect(label_clip).text(
            egui::pos2(rect.left() + 22.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            &row.label,
            egui::FontId::proportional(12.5),
            label_color,
        );
        if editing {
            visibility_toggles(ui, editor, row.entity, rect);
        }
        let response = response.on_hover_text(match (&row.prefab, inherited) {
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
                .add_enabled(movable, egui::Button::new("Make Prefab"))
                .on_hover_text(
                    "Write it and its children to prefabs/ and make it an instance of the file",
                )
                .clicked()
            {
                let path = editor.prefab_path_for(row.entity);
                let result = editor.make_prefab(row.entity, &path, true, false);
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
            if movable && row.depth == 0 && !editor.sub_levels().is_empty() {
                ui.menu_button("Move to Level", |ui| {
                    for level in 0..=editor.sub_levels().len() as u32 {
                        let name = editor.level_name(level);
                        if ui
                            .add_enabled(level != row.level, egui::Button::new(name))
                            .clicked()
                        {
                            let result = editor.move_to_level(row.entity, level);
                            state.report(result);
                            ui.close();
                        }
                    }
                });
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
            crate::level::clipboard_items(ui, editor, state, None);
            ui.separator();
            ui.menu_button("Select", |ui| {
                crate::level::select_menu(ui, editor, &state.prefs.keys.clone())
            });
            crate::level::entity_menu(ui, editor, state);
        });
    });
    dropped
}

/// The eye and the lock at the end of a row: shown while the row is hovered, and always
/// when the entity is hidden or locked. On a selected row they change the whole selection.
fn visibility_toggles(ui: &mut egui::Ui, editor: &mut Editor, entity: Entity, row: egui::Rect) {
    let hovered = ui.rect_contains_pointer(row);
    let hidden = editor.is_hidden_itself(entity);
    let locked = editor.is_locked_itself(entity);
    let targets = if editor.is_selected(entity) {
        editor.selected()
    } else {
        vec![entity]
    };
    let eye = egui::Rect::from_center_size(
        egui::pos2(row.right() - 12.0, row.center().y),
        egui::Vec2::splat(14.0),
    );
    let lock = eye.translate(egui::vec2(-20.0, 0.0));
    let toggle = |at: egui::Rect, on: bool, faces: (Icon, Icon), tip: &str, salt: &str| {
        if !(hovered || on) {
            return false;
        }
        let response = ui
            .interact(
                at.expand(3.0),
                ui.id().with((salt, entity)),
                egui::Sense::click(),
            )
            .on_hover_text(tip);
        let color = if response.hovered() {
            theme::TEXT
        } else if on {
            theme::ACCENT
        } else {
            theme::TEXT_TERTIARY
        };
        icons::paint(ui.painter(), at, if on { faces.1 } else { faces.0 }, color);
        response.clicked()
    };
    if toggle(
        eye,
        hidden,
        (Icon::Eye, Icon::EyeOff),
        if hidden {
            "Show in the scene view"
        } else {
            "Hide in the scene view (H)"
        },
        "eye",
    ) {
        editor.set_hidden(&targets, !hidden);
    }
    if toggle(
        lock,
        locked,
        (Icon::Unlock, Icon::Lock),
        &if locked {
            "Unlock: let the scene view pick and move it".to_owned()
        } else {
            crate::keymap::platform_text("Lock: the scene view won't pick or move it (Ctrl+L)")
        },
        "lock",
    ) {
        editor.set_locked(&targets, !locked);
    }
}

/// A triangle pointing right (collapsed) or down (expanded).
fn collapse_toggle(ui: &mut egui::Ui, collapsed: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(INDENT, theme::ROW), egui::Sense::click());
    let color = if response.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_TERTIARY
    };
    let c = rect.center();
    let r = 3.5;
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
