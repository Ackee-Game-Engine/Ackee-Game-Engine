//! The Graphics menu: what the project draws with, a switch for each thing.
//!
//! A scene's Scene Settings say what that scene asks the renderer for, row by row among two
//! dozen others, and a project of several scenes has that many places to turn reflections
//! off. This menu is one place, on the toolbar: each row is a switch laid over every scene
//! (`[graphics]` in `ackee.toml`, [`ackee_project::graphics`]), in force in the view from the
//! next frame and in the game from its first. A row left at **Scene** is each scene's own.

use ackee_editor_core::Editor;
use ackee_project::graphics::{GraphicsSection, PRESETS, SWITCHES};
use egui::RichText;

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// The toolbar's Graphics button, and the menu it opens.
pub fn menu_button(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let section = editor.graphics().clone();
    // The button says what is chosen, so the toolbar answers "what is on" without a click.
    let label = match (section.preset(), section.is_empty()) {
        (Some(preset), _) => format!("Graphics: {}", preset.title),
        (None, true) => "Graphics".to_owned(),
        (None, false) => "Graphics: custom".to_owned(),
    };
    let button = widgets::button(ui, Some(Icon::Spark), &label, ButtonKind::Normal)
        .on_hover_text("What the project draws with: switches laid over every scene");
    if std::mem::take(&mut state.open_graphics_menu) {
        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&button));
    }
    let saved = editor.project().is_some();
    let mut changed = None;
    egui::Popup::menu(&button)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| changed = menu(ui, &section, saved));
    if let Some(graphics) = changed {
        let result = editor.set_graphics(graphics);
        state.report(result);
    }
}

/// The menu's body. Returns the switches as they are after a click, when one changed them.
pub fn menu(ui: &mut egui::Ui, section: &GraphicsSection, saved: bool) -> Option<GraphicsSection> {
    let mut next = section.clone();
    ui.set_min_width(340.0);
    ui.label(
        RichText::new("Graphics")
            .font(theme::semibold(13.0))
            .color(theme::TEXT),
    );
    ui.label(
        RichText::new("What is drawn in every scene, here and in the game.")
            .size(11.0)
            .color(theme::TEXT_TERTIARY),
    );
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if widgets::chip(ui, section.is_empty(), "Scenes' own")
            .on_hover_text("Every scene draws with what its own Scene Settings say")
            .clicked()
        {
            next = GraphicsSection::default();
        }
        for preset in &PRESETS {
            if widgets::chip(ui, section.preset() == Some(preset), preset.title)
                .on_hover_text(preset.description)
                .clicked()
            {
                next = GraphicsSection::from_preset(preset);
            }
        }
    });
    ui.add_space(8.0);
    egui::Grid::new("ackee_graphics_switches")
        .num_columns(2)
        .spacing([14.0, 6.0])
        .show(ui, |ui| {
            for switch in &SWITCHES {
                ui.label(switch.title).on_hover_text(switch.description);
                // The value's index, or `None` for the scene's own.
                let mut value = next.get(switch.name).map(|value| value as u8);
                let was = value;
                if switch.is_choice() {
                    let names: Vec<String> = switch
                        .choices
                        .iter()
                        .map(|choice| match *choice {
                            "off" => "Off".to_owned(),
                            other => other.to_uppercase(),
                        })
                        .collect();
                    let mut options: Vec<(Option<u8>, &str)> = vec![(None, "Scene")];
                    options.extend(
                        names
                            .iter()
                            .enumerate()
                            .map(|(index, name)| (Some(index as u8), name.as_str())),
                    );
                    widgets::segmented(ui, &mut value, &options);
                } else {
                    widgets::segmented(
                        ui,
                        &mut value,
                        &[(None, "Scene"), (Some(0), "Off"), (Some(1), "On")],
                    );
                }
                if value != was {
                    // The names and values are the table's own, so this cannot be refused.
                    let _ = next.set(switch.name, value.map(f32::from));
                }
                ui.end_row();
            }
        });
    ui.add_space(6.0);
    ui.label(
        RichText::new(if saved {
            "Saved in ackee.toml under [graphics]. Scene: as each scene's Scene Settings say."
        } else {
            "No project is open, so these last until the editor closes."
        })
        .size(11.0)
        .color(theme::TEXT_TERTIARY),
    );
    (next != *section).then_some(next)
}
