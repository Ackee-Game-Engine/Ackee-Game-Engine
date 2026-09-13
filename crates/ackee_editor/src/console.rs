//! The console: engine log messages and build output.

use egui::{Color32, RichText};

use crate::app::UiState;

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut state.console_filter)
                .hint_text("Filter")
                .desired_width(200.0),
        );
        if ui.button("Clear").clicked() {
            state.log.clear();
        }
    });
    ui.separator();
    let filter = state.console_filter.to_lowercase();
    let lines = state.log.lines();
    egui::ScrollArea::both()
        .auto_shrink(false)
        .stick_to_bottom(true)
        .show(ui, |ui| {
            for line in lines
                .iter()
                .filter(|l| filter.is_empty() || l.to_lowercase().contains(&filter))
            {
                let color = if line.contains("ERROR") || line.contains("error") {
                    Color32::from_rgb(240, 110, 100)
                } else if line.contains("WARN") || line.contains("warning") {
                    Color32::from_rgb(230, 190, 90)
                } else if line.starts_with("[build]") {
                    Color32::from_rgb(150, 190, 230)
                } else {
                    ui.visuals().text_color()
                };
                ui.label(RichText::new(line).monospace().size(12.0).color(color));
            }
        });
}
