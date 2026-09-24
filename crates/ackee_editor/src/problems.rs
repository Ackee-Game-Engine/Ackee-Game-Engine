//! The problems panel: what is wrong, in one durable list. Every open graph's compile
//! errors and warnings, each a link to its node; imported models whose source has changed,
//! with a button to reimport them; the warnings of this session's imports and what a walk of
//! the asset directory finds (no licence, a texture too large for a tier or not a multiple of
//! four, a missing map), each a link to its asset; and the errors the log has seen, which the
//! status bar shows for six seconds and the console scrolls away.

use ackee_editor_core::Editor;
use ackee_editor_core::graph_editor::section_name;
use ackee_engine::graph::{NodeId, Section};
use egui::{Align2, CornerRadius, FontId, Sense};

use crate::app::{PendingAction, Tab, UiState};
use crate::icons::Icon;
use crate::theme::{self, Severity};
use crate::widgets::{self, ButtonKind};

/// How many of the log's latest errors are listed.
const LOG_ERRORS: usize = 30;

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let graphs = state.graphs.tabs.len();
    let mut compile_all = false;
    ui.horizontal(|ui| {
        ui.add_enabled_ui(graphs > 0, |ui| {
            compile_all = widgets::button(
                ui,
                Some(Icon::Check),
                "Compile open graphs",
                ButtonKind::Normal,
            )
            .on_hover_text("Graphs also compile when they are saved")
            .clicked();
        });
    });
    if compile_all {
        state.graphs.compile_all(editor);
    }
    ui.add_space(2.0);

    // (tab, title, section, node, message, is an error)
    let mut rows: Vec<(u32, String, Section, Option<NodeId>, String, bool)> = Vec::new();
    for tab in &state.graphs.tabs {
        for diagnostic in &tab.diagnostics {
            rows.push((
                tab.id,
                tab.title().trim_end_matches('*').to_owned(),
                diagnostic.location.section.clone(),
                diagnostic.location.node,
                diagnostic.message.clone(),
                diagnostic.is_error(),
            ));
        }
    }
    // Errors lead: a warning can wait, a graph that does not compile cannot run.
    rows.sort_by_key(|row| !row.5);
    let log_errors: Vec<String> = state
        .log
        .lines()
        .into_iter()
        .filter(|line| Severity::of(line) == Severity::Error)
        .rev()
        .take(LOG_ERRORS)
        .collect();

    let root = editor.asset_root().to_path_buf();
    state.asset.scan_problems(ui.ctx(), &root);
    let asset_rows = !editor.pending_source_changes().is_empty()
        || !state.import_warnings.is_empty()
        || !state.asset.problems.is_empty();
    if rows.is_empty() && log_errors.is_empty() && !asset_rows {
        widgets::empty_state(
            ui,
            Icon::Check,
            "No problems",
            "Compile errors and warnings from open graphs list here and jump to their node, and so do import problems, changed sources and the errors the log has seen.",
        );
        return;
    }

    let mut go_to = None;
    let mut open_console = false;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for (index, (_, graph, section, _, message, error)) in rows.iter().enumerate() {
                let place = format!("{graph} / {}", section_name(section));
                let color = if *error { theme::ERROR } else { theme::WARNING };
                if row(ui, color, message, &place).clicked() {
                    go_to = Some(index);
                }
            }
            if asset_rows {
                if !rows.is_empty() {
                    ui.add_space(6.0);
                }
                crate::asset::problems(ui, editor, state);
            }
            if !log_errors.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("FROM THE LOG")
                        .monospace()
                        .size(9.5)
                        .color(theme::TEXT_TERTIARY),
                );
                for line in &log_errors {
                    if row(ui, theme::ERROR, line, "console").clicked() {
                        open_console = true;
                    }
                }
            }
        });

    if let Some(index) = go_to {
        let (tab, _, section, node, _, _) = rows.swap_remove(index);
        state.pending = Some(PendingAction::FocusGraphNode { tab, section, node });
    }
    if open_console {
        state.pending = Some(PendingAction::ShowTab(Tab::Console));
    }
}

/// One problem: its severity's dot, what it says, and where it is.
pub(crate) fn row(
    ui: &mut egui::Ui,
    color: egui::Color32,
    message: &str,
    place: &str,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), theme::ROW), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(theme::RADIUS), theme::HOVER);
    }
    let painter = ui.painter().with_clip_rect(rect);
    painter.circle_filled(egui::pos2(rect.left() + 10.0, rect.center().y), 3.5, color);
    let place_rect = painter.text(
        egui::pos2(rect.right() - 8.0, rect.center().y),
        Align2::RIGHT_CENTER,
        place,
        FontId::monospace(10.0),
        theme::TEXT_TERTIARY,
    );
    ui.painter()
        .with_clip_rect(egui::Rect::from_min_max(
            rect.min,
            egui::pos2(place_rect.left() - 10.0, rect.bottom()),
        ))
        .text(
            egui::pos2(rect.left() + 22.0, rect.center().y),
            Align2::LEFT_CENTER,
            message,
            FontId::proportional(12.5),
            theme::TEXT_SECONDARY,
        );
    response.on_hover_text(message)
}
