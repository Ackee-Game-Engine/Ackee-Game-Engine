//! The history panel: the scene's undo steps, newest first, with the undone ones above the
//! current state. Clicking a step undoes or redoes as far as it. Steps an attached assistant
//! made carry its mark, so its edits are as visible as the user's own.

use ackee_editor_core::Editor;
use egui::{Align2, CornerRadius, FontId, Rect, Sense, Vec2};

use crate::app::UiState;
use crate::icons::{self, Icon};
use crate::theme;

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    if !editor.is_editing() {
        crate::widgets::empty_state(
            ui,
            Icon::History,
            "History is paused while playing",
            "Changes to the running game are not recorded.",
        );
        return;
    }
    let undo: Vec<(u64, String)> = editor
        .history()
        .undo_steps()
        .rev()
        .map(|(id, label)| (id, label.to_owned()))
        .collect();
    let redo: Vec<(u64, String)> = editor
        .history()
        .redo_steps()
        .map(|(id, label)| (id, label.to_owned()))
        .collect();
    if undo.is_empty() && redo.is_empty() {
        // The keys as the user bound them, in the platform's words (Cmd+Z on a Mac).
        let key = |command| crate::keymap::shown(&state.prefs.keys, command);
        let hint = format!(
            "Every change to the scene lists here. {} undoes, {} redoes.",
            key(crate::palette::Command::Undo),
            key(crate::palette::Command::Redo)
        );
        crate::widgets::empty_state(ui, Icon::History, "No edits yet", &hint);
        return;
    }

    // How many steps to undo (negative: redo) to reach the clicked row.
    let mut travel: Option<i32> = None;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            // Undone steps, the furthest redo at the top.
            for (index, (id, label)) in redo.iter().enumerate().rev() {
                if row(ui, label, state.assistant_made(*id), Place::Undone).clicked() {
                    travel = Some(-(index as i32 + 1));
                }
            }
            for (index, (id, label)) in undo.iter().enumerate() {
                let place = if index == 0 {
                    Place::Current
                } else {
                    Place::Done
                };
                if row(ui, label, state.assistant_made(*id), place).clicked() && index > 0 {
                    travel = Some(index as i32);
                }
            }
            let opened = row(
                ui,
                "Scene opened",
                false,
                if undo.is_empty() {
                    Place::Current
                } else {
                    Place::Done
                },
            );
            if opened.clicked() && !undo.is_empty() {
                travel = Some(undo.len() as i32);
            }
        });

    match travel {
        Some(steps) if steps > 0 => {
            for _ in 0..steps {
                let result = editor.undo();
                if state.report(result).is_none() {
                    break;
                }
            }
        }
        Some(steps) => {
            for _ in 0..-steps {
                let result = editor.redo();
                if state.report(result).is_none() {
                    break;
                }
            }
        }
        None => {}
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Undone: above the current state, waiting to be redone.
    Undone,
    Current,
    Done,
}

fn row(ui: &mut egui::Ui, label: &str, assistant: bool, place: Place) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), theme::ROW), Sense::click());
    let radius = CornerRadius::same(theme::RADIUS);
    if place == Place::Current {
        ui.painter().rect_filled(rect, radius, theme::ACCENT_TINT);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, radius, theme::HOVER);
    }
    let color = match place {
        Place::Current => theme::TEXT,
        Place::Done => theme::TEXT_SECONDARY,
        Place::Undone => theme::TEXT_DISABLED,
    };
    let (icon, tint) = if assistant {
        (Icon::Spark, theme::ACCENT)
    } else if place == Place::Undone {
        (Icon::Redo, theme::TEXT_DISABLED)
    } else {
        (Icon::Undo, theme::TEXT_TERTIARY)
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            egui::pos2(rect.left() + 14.0, rect.center().y),
            Vec2::splat(12.0),
        ),
        icon,
        tint,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 28.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        color,
    );
    if assistant {
        ui.painter().text(
            egui::pos2(rect.right() - 8.0, rect.center().y),
            Align2::RIGHT_CENTER,
            "assistant",
            FontId::monospace(10.0),
            theme::TEXT_TERTIARY,
        );
    }
    response.on_hover_text(match place {
        Place::Undone => "Redo to here",
        Place::Current => "The scene as it is now",
        Place::Done => "Undo back to here",
    })
}
