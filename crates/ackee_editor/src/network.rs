//! Networked play in the editor: the Network panel (how Play plays the scene, the simulated
//! conditions, and every world's stats while playing) and a viewport per client world.

use std::time::Duration;

use ackee_editor_core::pie::MAX_CLIENTS;
use ackee_editor_core::{Editor, NetPlayMode, NetPlayStats, PlayState};
use egui::{Color32, Pos2, Rect};

use crate::app::{ClientView, UiState};
use crate::theme;

/// The Network panel.
pub fn panel(ui: &mut egui::Ui, editor: &mut Editor, _state: &mut UiState) {
    let editing = editor.is_editing();
    ui.add_enabled_ui(editing, |ui| {
        egui::Grid::new("net_play_settings")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("Play as");
                egui::ComboBox::from_id_salt("net_play_mode")
                    .selected_text(editor.net_play.mode.label())
                    .show_ui(ui, |ui| {
                        for mode in NetPlayMode::ALL {
                            ui.selectable_value(&mut editor.net_play.mode, mode, mode.label());
                        }
                    });
                ui.end_row();

                let networked = editor.net_play.mode != NetPlayMode::Standalone;
                ui.label("Clients");
                ui.add_enabled(
                    networked,
                    egui::Slider::new(&mut editor.net_play.clients, 1..=MAX_CLIENTS),
                );
                ui.end_row();

                let conditions = &mut editor.net_play.conditions;
                let millis = |ui: &mut egui::Ui, label: &str, value: &mut Duration, max| {
                    ui.label(label);
                    let mut ms = value.as_millis() as u32;
                    if ui
                        .add_enabled(networked, egui::Slider::new(&mut ms, 0..=max).suffix(" ms"))
                        .changed()
                    {
                        *value = Duration::from_millis(u64::from(ms));
                    }
                    ui.end_row();
                };
                millis(ui, "Latency", &mut conditions.latency, 500);
                millis(ui, "Jitter", &mut conditions.jitter, 100);
                let percent = |ui: &mut egui::Ui, label: &str, value: &mut f32| {
                    ui.label(label);
                    let mut shown = *value * 100.0;
                    if ui
                        .add_enabled(
                            networked,
                            egui::Slider::new(&mut shown, 0.0..=50.0).suffix(" %"),
                        )
                        .changed()
                    {
                        *value = shown / 100.0;
                    }
                    ui.end_row();
                };
                percent(ui, "Packet loss", &mut conditions.loss);
                percent(ui, "Duplicates", &mut conditions.duplicate);
                percent(ui, "Reordered", &mut conditions.reorder);
            });
    });
    if !editing && editor.play_clients() == 0 && editor.net_play.mode != NetPlayMode::Standalone {
        ui.colored_label(
            theme::WARNING,
            "Networked play did not start; see the console.",
        );
    }
    let stats = editor.net_stats();
    if stats.is_empty() {
        if editing {
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("Settings apply the next time you press Play.")
                    .size(11.0)
                    .color(theme::TEXT_TERTIARY),
            );
        }
        return;
    }
    ui.separator();
    egui::Grid::new("net_play_stats")
        .striped(true)
        .num_columns(7)
        .show(ui, |ui| {
            for header in ["", "RTT", "Loss", "Up", "Down", "Snapshot", "Mispredicted"] {
                ui.strong(header);
            }
            ui.end_row();
            for row in &stats {
                ui.label(&row.label);
                ui.label(format!("{} ms", row.rtt.as_millis()));
                ui.label(format!("{:.1} %", row.packet_loss * 100.0));
                ui.label(format!("{:.1} kbit/s", row.kbps_sent));
                ui.label(format!("{:.1} kbit/s", row.kbps_received));
                ui.label(format!("{:.0} B", row.snapshot_bytes));
                ui.label(row.mispredictions.to_string());
                ui.end_row();
            }
        });
}

/// The stats overlay's lines for one world.
pub fn overlay_lines(stats: &NetPlayStats) -> Vec<String> {
    let mut lines = vec![match (stats.clients, stats.connected) {
        (clients, _) if stats.role.is_server() => {
            format!(
                "{} ({clients} client{})",
                stats.label,
                if clients == 1 { "" } else { "s" }
            )
        }
        (_, true) => format!("{}: joined", stats.label),
        (_, false) => format!("{}: connecting...", stats.label),
    }];
    lines.push(format!(
        "RTT {} ms   loss {:.1} %",
        stats.rtt.as_millis(),
        stats.packet_loss * 100.0
    ));
    lines.push(format!(
        "{:.1} kbit/s up   {:.1} kbit/s down",
        stats.kbps_sent, stats.kbps_received
    ));
    lines.push(format!("snapshot {:.0} B", stats.snapshot_bytes));
    if !stats.role.is_server() {
        lines.push(format!("mispredicted {}", stats.mispredictions));
    }
    lines
}

/// Draws a stats overlay in the top-right corner of a view.
pub fn draw_overlay(painter: &egui::Painter, rect: Rect, stats: &NetPlayStats) {
    let lines = overlay_lines(stats);
    let text = lines.join("\n");
    let font = egui::FontId::monospace(11.0);
    let galley = painter.layout_no_wrap(text, font, Color32::from_white_alpha(210));
    let size = galley.size() + egui::vec2(12.0, 8.0);
    let min = Pos2::new(rect.right() - size.x - 6.0, rect.top() + 6.0);
    painter.rect_filled(
        Rect::from_min_size(min, size),
        4.0,
        Color32::from_black_alpha(150),
    );
    painter.galley(min + egui::vec2(6.0, 4.0), galley, Color32::WHITE);
}

/// A client world's view: its game camera, its stats, and a click to give it the keyboard.
pub fn client_view(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, index: usize) {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, egui::Sense::hover());
    if state.client_views.len() <= index {
        state
            .client_views
            .resize_with(index + 1, ClientView::default);
    }
    let pixels_per_point = ui.ctx().pixels_per_point();
    let view = &mut state.client_views[index];
    view.pixels = Some([
        (rect.width() * pixels_per_point).round().max(1.0) as u32,
        (rect.height() * pixels_per_point).round().max(1.0) as u32,
    ]);
    view.rect = Some([
        rect.left() * pixels_per_point,
        rect.top() * pixels_per_point,
        rect.width() * pixels_per_point,
        rect.height() * pixels_per_point,
    ]);
    let painter = ui.painter_at(rect);
    match view.texture {
        Some(texture) if index < editor.play_clients() => {
            painter.image(
                texture,
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        _ => {
            painter.rect_filled(rect, 0.0, theme::INSET);
        }
    }
    if index >= editor.play_clients() {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "This client is not playing",
            egui::FontId::proportional(13.0),
            Color32::from_white_alpha(150),
        );
        return;
    }
    let focused = editor.focused_play_client() == Some(index) && state.game_has_focus;
    if let Some(stats) = editor.net_stats().get(index + 1) {
        draw_overlay(&painter, rect, stats);
    }
    painter.text(
        rect.left_top() + egui::vec2(8.0, 6.0),
        egui::Align2::LEFT_TOP,
        if focused {
            "Has the keyboard (click another view to switch)"
        } else {
            "Click to play as this client"
        },
        egui::FontId::proportional(12.0),
        Color32::from_white_alpha(150),
    );
    if focused {
        painter.rect_stroke(
            rect.shrink(1.0),
            0.0,
            egui::Stroke::new(2.0, theme::ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    if editor.state() == PlayState::Playing
        && ui.rect_contains_pointer(rect)
        && ui.input(|i| i.pointer.primary_pressed())
    {
        editor.focus_play_client(Some(index));
        state.game_has_focus = true;
    }
}
