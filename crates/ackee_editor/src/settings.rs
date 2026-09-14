//! Scene settings (environment and globals, saved in the scene) and project settings
//! (saved in `ackee.toml`).

use ackee_editor_core::Editor;
use ackee_engine::scene::format::{AmbientOcclusionDesc, AntiAliasingDesc};
use egui::RichText;

use crate::app::{UiState, scene_files};

pub fn scene_settings(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    ui.add_enabled_ui(editing, |ui| {
        ui.label(RichText::new("Environment").strong());
        let mut environment = editor.environment();
        let before = environment.clone();
        egui::Grid::new("environment")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("Sky").on_hover_text(
                    "An equirectangular .hdr image in the asset directory: the sky, and the light it gives",
                );
                let mut sky = environment.skybox.clone().unwrap_or_default();
                if ui
                    .add(egui::TextEdit::singleline(&mut sky).hint_text("sky/day.hdr"))
                    .lost_focus()
                {
                    environment.skybox = (!sky.trim().is_empty()).then(|| sky.trim().to_owned());
                }
                ui.end_row();
                ui.label("Sky intensity");
                ui.add(egui::Slider::new(&mut environment.sky_intensity, 0.0..=4.0));
                ui.end_row();
                ui.label("Exposure");
                ui.add(egui::Slider::new(&mut environment.exposure, 0.1..=4.0));
                ui.end_row();
                ui.label("Bloom threshold");
                ui.add(egui::Slider::new(
                    &mut environment.bloom_threshold,
                    0.0..=4.0,
                ));
                ui.end_row();
                ui.label("Bloom intensity");
                ui.add(egui::Slider::new(
                    &mut environment.bloom_intensity,
                    0.0..=2.0,
                ));
                ui.end_row();
                ui.label("Anti-aliasing").on_hover_text(
                    "FXAA is cheap and slightly soft; TAA smooths edges and shimmer best",
                );
                egui::ComboBox::from_id_salt("anti_aliasing")
                    .selected_text(format!("{:?}", environment.anti_aliasing))
                    .show_ui(ui, |ui| {
                        for mode in [
                            AntiAliasingDesc::None,
                            AntiAliasingDesc::Fxaa,
                            AntiAliasingDesc::Taa,
                        ] {
                            ui.selectable_value(
                                &mut environment.anti_aliasing,
                                mode,
                                format!("{mode:?}"),
                            );
                        }
                    });
                ui.end_row();
                ui.label("Ambient occlusion").on_hover_text(
                    "Screen-space ambient occlusion: darker creases and contact areas",
                );
                let mut occlusion = environment.ambient_occlusion.is_some();
                if ui.checkbox(&mut occlusion, "").changed() {
                    environment.ambient_occlusion =
                        occlusion.then(AmbientOcclusionDesc::default);
                }
                ui.end_row();
                if let Some(settings) = &mut environment.ambient_occlusion {
                    ui.label("Occlusion radius");
                    ui.add(egui::Slider::new(&mut settings.radius, 0.05..=4.0).suffix(" m"));
                    ui.end_row();
                    ui.label("Occlusion intensity");
                    ui.add(egui::Slider::new(&mut settings.intensity, 0.0..=4.0));
                    ui.end_row();
                }
                ui.label("Gravity");
                ui.horizontal(|ui| {
                    for component in &mut environment.gravity {
                        ui.add(egui::DragValue::new(component).speed(0.05).max_decimals(2));
                    }
                });
                ui.end_row();
            });
        if environment != before {
            let result = editor.set_environment(environment, Some("environment".into()));
            state.report(result);
        }

        ui.add_space(8.0);
        ui.label(RichText::new("Globals").strong())
            .on_hover_text("Named numbers gameplay code reads and writes (score, flags, ...)");
    });
    let mut globals = editor.globals();
    let before = globals.clone();
    let mut remove = None;
    egui::Grid::new("globals").num_columns(3).show(ui, |ui| {
        for (name, value) in &mut globals {
            ui.label(name);
            ui.add_enabled(editing, egui::DragValue::new(value).speed(0.1));
            if editing && ui.small_button("x").clicked() {
                remove = Some(name.clone());
            }
            ui.end_row();
        }
    });
    if editing {
        ui.horizontal(|ui| {
            let id = egui::Id::new("new_global_name");
            let mut name: String = ui.data_mut(|d| d.get_temp(id).unwrap_or_default());
            ui.add(
                egui::TextEdit::singleline(&mut name)
                    .hint_text("new global")
                    .desired_width(120.0),
            );
            if ui
                .add_enabled(
                    !name.trim().is_empty() && !globals.contains_key(name.trim()),
                    egui::Button::new("Add"),
                )
                .clicked()
            {
                globals.insert(name.trim().to_owned(), 0.0);
                name.clear();
            }
            ui.data_mut(|d| d.insert_temp(id, name));
        });
    } else {
        ui.label(RichText::new("Live values while playing").small().weak());
    }
    if let Some(name) = remove {
        globals.remove(&name);
    }
    if editing && globals != before {
        let result = editor.set_globals(globals);
        state.report(result);
    }
}

pub fn project_settings(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let asset_scenes = scene_files(editor.asset_root());
    let Some(project) = editor.project_mut() else {
        ui.label("No project is open.");
        return;
    };
    let dir = project.dir.clone();
    let manifest = &mut project.manifest;
    egui::Grid::new("project_settings")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Project");
            ui.label(format!(
                "{} ({})",
                manifest.project.name,
                manifest.project.language.display_name()
            ));
            ui.end_row();

            let game = manifest.game.get_or_insert_with(Default::default);
            ui.label("Startup scene");
            egui::ComboBox::from_id_salt("startup_scene")
                .selected_text(if game.scene.is_empty() {
                    "(none)"
                } else {
                    &game.scene
                })
                .show_ui(ui, |ui| {
                    for scene in &asset_scenes {
                        let relative = relative_path(scene, &dir);
                        let label = relative.clone();
                        ui.selectable_value(&mut game.scene, relative, label);
                    }
                });
            ui.end_row();

            ui.label("Input map");
            let mut input = game.input.clone().unwrap_or_default();
            if ui.text_edit_singleline(&mut input).changed() {
                game.input = (!input.trim().is_empty()).then(|| input.trim().to_owned());
            }
            ui.end_row();

            let window = &mut manifest.window;
            ui.label("Window title");
            let mut title = window.title.clone().unwrap_or_default();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut title)
                        .hint_text(manifest.project.name.as_str()),
                )
                .changed()
            {
                window.title = (!title.is_empty()).then_some(title);
            }
            ui.end_row();
            ui.label("Window size");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut window.width).range(320..=7680));
                ui.label("x");
                ui.add(egui::DragValue::new(&mut window.height).range(240..=4320));
            });
            ui.end_row();
            ui.label("V-sync");
            ui.checkbox(&mut window.vsync, "");
            ui.end_row();
        });
    if manifest.game.as_ref().is_some_and(|g| g.scene.is_empty()) {
        manifest.game = None;
    }
    ui.add_space(6.0);
    if ui.button("Save to ackee.toml").clicked() {
        match editor.save_project_settings() {
            Ok(()) => state.notify("Saved project settings"),
            Err(error) => state.error(error),
        }
    }
}

/// `path` relative to `base` (with `..` when outside it), using forward slashes.
fn relative_path(path: &std::path::Path, base: &std::path::Path) -> String {
    let path_parts: Vec<_> = path.components().collect();
    let base_parts: Vec<_> = base.components().collect();
    let common = path_parts
        .iter()
        .zip(&base_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut parts: Vec<String> =
        std::iter::repeat_n("..".to_owned(), base_parts.len() - common).collect();
    parts.extend(
        path_parts[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::relative_path;
    use std::path::Path;

    #[test]
    fn relative_paths_climb_out_of_the_base() {
        assert_eq!(
            relative_path(
                Path::new("/r/samples/demo_assets/level.ron"),
                Path::new("/r/samples/demo_rust")
            ),
            "../demo_assets/level.ron"
        );
        assert_eq!(
            relative_path(Path::new("/r/game/a.ron"), Path::new("/r/game")),
            "a.ron"
        );
    }
}
