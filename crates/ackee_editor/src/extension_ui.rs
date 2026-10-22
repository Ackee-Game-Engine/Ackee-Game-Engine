//! Editor extensions in the window (Phase 47e): their panels as tabs, their inspectors in the
//! Inspector, their menu items under Tools. What they draw is `ackee_editor_core`'s
//! [`Widget`]s; what a person does to them goes back as an [`Interaction`] for the next frame.

use ackee_editor_core::Editor;
use ackee_editor_core::extensions::{Interaction, Widget};
use ackee_engine::ecs::Entity;
use egui::RichText;

/// Shows widgets; what was done to them.
fn widgets(ui: &mut egui::Ui, widgets: &[Widget]) -> Option<Interaction> {
    let mut done = Interaction::default();
    for (index, widget) in widgets.iter().enumerate() {
        match widget {
            Widget::Label(text) => {
                ui.label(text);
            }
            Widget::Button(text) => {
                if ui.button(text).clicked() {
                    done.clicked.push(index);
                }
            }
            Widget::Checkbox { text, value } => {
                let mut value = *value;
                if ui.checkbox(&mut value, text).changed() {
                    done.checked.push((index, value));
                }
            }
            Widget::Slider {
                text,
                value,
                min,
                max,
            } => {
                let mut value = *value;
                if ui
                    .add(egui::Slider::new(&mut value, *min..=*max).text(text))
                    .changed()
                {
                    done.slid.push((index, value));
                }
            }
            Widget::Separator => {
                ui.separator();
            }
        }
    }
    (done != Interaction::default()).then_some(done)
}

/// An extension's panel in its tab; `index` is its place in [`Editor::extension_panels`].
pub fn panel(ui: &mut egui::Ui, editor: &mut Editor, index: u32) {
    let Some(title) = editor.extension_panels().get(index as usize).cloned() else {
        ui.label(RichText::new("The extension that drew this panel is no longer loaded.").weak());
        return;
    };
    let Some(drawn) = editor.extension_panel(&title) else {
        return;
    };
    if let Some(done) = widgets(ui, &drawn) {
        editor.interact_extension(&format!("panel:{title}"), done);
        ui.ctx().request_repaint();
    }
}

/// The extensions' inspectors for the entity.
pub fn inspectors(ui: &mut egui::Ui, editor: &mut Editor, entity: Entity) {
    for (key, component, drawn) in editor.extension_inspectors(entity) {
        egui::CollapsingHeader::new(RichText::new(&component).strong())
            .id_salt(("extension inspector", &key))
            .default_open(true)
            .show(ui, |ui| {
                if let Some(done) = widgets(ui, &drawn) {
                    editor.interact_extension(&key, done);
                    ui.ctx().request_repaint();
                }
            });
    }
}

/// The Tools menu: the extensions' menu items, `/` making submenus.
pub fn tools_menu(ui: &mut egui::Ui, editor: &mut Editor) {
    let items = editor.extension_menu_items();
    if items.is_empty() {
        return;
    }
    ui.menu_button("Tools", |ui| {
        for path in items {
            let label = path.replace('/', " ▸ ");
            if ui.button(label).clicked() {
                editor.run_extension_menu_item(&path);
                ui.close();
            }
        }
    });
}
