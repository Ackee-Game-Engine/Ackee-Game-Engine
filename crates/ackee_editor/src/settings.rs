//! Scene settings (environment and globals, saved in the scene) and project settings
//! (saved in `ackee.toml`).

use ackee_editor_core::Editor;
use ackee_engine::render::RenderVolume;
use ackee_engine::render_volumes::blended_settings_at;
use ackee_engine::scene::format::{AutoExposureDesc, ExposureModeDesc};
use egui::RichText;

use crate::app::{UiState, scene_files};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// What the renderer is actually being given, and why.
///
/// The environment grid above is what the scene *says*; this is what the volumes containing
/// the viewpoint blended it into. Where they differ, the volume that last moved a value is
/// named beside it — which is the answer to "why is it dark in here", and the reason volume
/// blending is worth having a panel for at all.
fn settings_in_force(ui: &mut egui::Ui, editor: &Editor) {
    let viewpoint = editor.camera.transform().translation;
    let Some(active) = blended_settings_at(editor.world(), Some(viewpoint)) else {
        return;
    };
    let volumes = editor.world().query_ref::<&RenderVolume>().count();
    widgets::card(
        ui,
        "settings in force",
        Icon::Eye,
        theme::gizmo::VOLUME,
        "In force at the camera",
        None,
        |_| {},
        |ui| {
            if volumes == 0 {
                ui.label(
                    RichText::new("No render volumes: the scene's environment, as written.")
                        .small()
                        .weak(),
                );
                return;
            }
            let settings = &active.settings;
            egui::Grid::new("settings in force")
                .num_columns(3)
                .show(ui, |ui| {
                    let mut row = |name: &'static str, label: &str, value: String| {
                        ui.label(label);
                        ui.label(value);
                        match active.sources.get(name) {
                            Some(source) => {
                                ui.label(RichText::new(source).small().weak());
                            }
                            None => {
                                ui.label(RichText::new("scene").small().weak());
                            }
                        }
                        ui.end_row();
                    };
                    row(
                        "sky_intensity",
                        "Sky intensity",
                        format!("{:.3}", settings.sky_intensity),
                    );
                    row(
                        "exposure",
                        "Exposure",
                        match settings.exposure_mode {
                            None => format!("{:.3}", settings.exposure),
                            Some(ExposureModeDesc::Physical) => "physical".to_owned(),
                            Some(ExposureModeDesc::Auto(_)) => "metered".to_owned(),
                        },
                    );
                    row(
                        "bloom_threshold",
                        "Bloom threshold",
                        format!("{:.3}", settings.bloom_threshold),
                    );
                    row(
                        "bloom_intensity",
                        "Bloom intensity",
                        format!("{:.3}", settings.bloom_intensity),
                    );
                    row(
                        "tonemapping",
                        "Tonemapping",
                        settings.tonemapping.to_string(),
                    );
                    row(
                        "anti_aliasing",
                        "Anti-aliasing",
                        format!("{:?}", settings.anti_aliasing),
                    );
                    row(
                        "ambient_occlusion",
                        "Ambient occlusion",
                        settings.ambient_occlusion.is_some().to_string(),
                    );
                    row(
                        "reflections",
                        "Reflections",
                        settings.reflections.is_some().to_string(),
                    );
                    row(
                        "depth_of_field",
                        "Depth of field",
                        settings.depth_of_field.is_some().to_string(),
                    );
                    row(
                        "motion_blur",
                        "Motion blur",
                        settings.motion_blur.is_some().to_string(),
                    );
                    row("dynamic_gi", "Dynamic GI", settings.dynamic_gi.to_string());
                });
        },
    );
}

pub fn scene_settings(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    ui.add_enabled_ui(editing, |ui| {
        let mut environment = editor.environment();
        let before = environment.clone();
        widgets::card(ui, "scene environment", Icon::Sun, theme::ACCENT, "Environment", None, |_| {}, |ui| {
        // Every field of `EnvironmentDesc`, out of its own description: the labels, tooltips
        // and limits are the attributes on the struct, so a setting added to the scene format
        // is editable here without anyone remembering to add a row for it. That is the point
        // of doing it this way -- `tonemapping` and `seed` had been in the format for years
        // and in this panel never.
        //
        // Two fields are not rows and are drawn below instead: `grading`, which is long
        // enough to want a section, and `exposure_mode`, an enum carrying a struct.
        crate::inspector::reflected_ui_except(
            ui,
            "environment",
            &mut environment,
            editor.asset_root(),
            &["grading"],
        );
        egui::Grid::new("exposure").num_columns(2).show(ui, |ui| {
            ui.label("Exposure").on_hover_text(
                "The multiplier above, the camera's own aperture and shutter, or metered from                  the frame",
            );
            let mut mode = match environment.exposure_mode {
                None => 0,
                Some(ExposureModeDesc::Physical) => 1,
                Some(ExposureModeDesc::Auto(_)) => 2,
            };
            egui::ComboBox::from_id_salt("exposure_mode")
                .selected_text(["Manual", "Physical", "Auto"][mode])
                .show_ui(ui, |ui| {
                    for (index, label) in ["Manual", "Physical", "Auto"].into_iter().enumerate() {
                        ui.selectable_value(&mut mode, index, label);
                    }
                });
            ui.end_row();
            environment.exposure_mode = match (mode, environment.exposure_mode) {
                (1, _) => Some(ExposureModeDesc::Physical),
                (2, Some(ExposureModeDesc::Auto(auto))) => Some(ExposureModeDesc::Auto(auto)),
                (2, _) => Some(ExposureModeDesc::Auto(AutoExposureDesc::default())),
                _ => None,
            };
            match &mut environment.exposure_mode {
                None => {}
                Some(ExposureModeDesc::Physical) => {
                    ui.label("");
                    ui.label(
                        RichText::new("From the active camera's physical settings")
                            .small()
                            .weak(),
                    );
                    ui.end_row();
                }
                Some(ExposureModeDesc::Auto(auto)) => {
                    ui.label("Darkest (EV)")
                        .on_hover_text("The darkest scene the meter will open up for");
                    ui.add(egui::Slider::new(&mut auto.min_ev, -8.0..=20.0));
                    ui.end_row();
                    ui.label("Brightest (EV)");
                    ui.add(egui::Slider::new(&mut auto.max_ev, -8.0..=20.0));
                    ui.end_row();
                    ui.label("Adapt faster")
                        .on_hover_text("Stopping down, as the scene brightens");
                    ui.add(egui::Slider::new(&mut auto.speed_up, 0.1..=10.0));
                    ui.end_row();
                    ui.label("Adapt slower")
                        .on_hover_text("Opening up, as the scene darkens");
                    ui.add(egui::Slider::new(&mut auto.speed_down, 0.1..=10.0));
                    ui.end_row();
                    ui.label("Compensation (EV)");
                    ui.add(egui::Slider::new(&mut auto.compensation, -4.0..=4.0));
                    ui.end_row();
                }
            }
        });
        egui::CollapsingHeader::new(RichText::new("Grading").strong())
            .id_salt("grading")
            .default_open(false)
            .show(ui, |ui| {
                crate::inspector::reflected_ui(
                    ui,
                    "grading",
                    &mut environment.grading,
                    editor.asset_root(),
                );
            });
        });

        if environment != before {
            let result = editor.set_environment(environment, Some("environment".into()));
            state.report(result);
        }
    });

    settings_in_force(ui, editor);

    let mut globals = editor.globals();
    let before = globals.clone();
    let mut remove = None;
    widgets::card(
        ui,
        "scene globals",
        Icon::Code,
        theme::TEXT_SECONDARY,
        "Globals",
        None,
        |_| {},
        |ui| {
            ui.label(
                RichText::new("Named numbers gameplay code reads and writes: a score, a flag.")
                    .size(11.0)
                    .color(theme::TEXT_TERTIARY),
            );
            egui::Grid::new("globals").num_columns(3).show(ui, |ui| {
                for (name, value) in &mut globals {
                    ui.label(name);
                    ui.add_enabled(editing, egui::DragValue::new(value).speed(0.1));
                    if editing
                        && widgets::icon_button(ui, Icon::Close, "Remove this global").clicked()
                    {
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
                    let addable = !name.trim().is_empty() && !globals.contains_key(name.trim());
                    if ui
                        .add_enabled_ui(addable, |ui| {
                            widgets::button(ui, Some(Icon::Plus), "Add", ButtonKind::Normal)
                        })
                        .inner
                        .clicked()
                    {
                        globals.insert(name.trim().to_owned(), 0.0);
                        name.clear();
                    }
                    ui.data_mut(|d| d.insert_temp(id, name));
                });
            } else {
                ui.label(
                    RichText::new("Live values while playing")
                        .size(11.0)
                        .color(theme::LIVE),
                );
            }
        },
    );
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
    ui.add_space(10.0);
    collision_layers(ui, editor, state);
    ui.add_space(6.0);
    if ui.button("Save to ackee.toml").clicked() {
        match editor.save_project_settings() {
            Ok(()) => state.notify("Saved project settings"),
            Err(error) => state.error(error),
        }
    }
}

/// The project's collision layers: add, rename and remove layers, and tick which pairs collide.
/// Changes apply to the open scene right away; "Save to ackee.toml" keeps them.
fn collision_layers(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    use ackee_engine::physics::{CollisionLayers, MAX_LAYERS};

    ui.heading("Collision layers");
    let layers = match editor.collision_layers() {
        Ok(layers) => layers,
        Err(error) => {
            ui.colored_label(
                theme::ERROR,
                format!("[physics.layers] in ackee.toml is invalid: {error}"),
            );
            return;
        }
    };
    let mut names = layers.names().to_vec();
    let count = names.len();
    // Rows of names (the first, `default`, can't be renamed or removed).
    let mut remove = None;
    egui::Grid::new("collision_layer_names")
        .num_columns(3)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            for (index, name) in names.iter_mut().enumerate() {
                ui.label(format!("{index}"));
                if index == 0 {
                    ui.label(name.as_str());
                } else {
                    ui.add(egui::TextEdit::singleline(name).desired_width(120.0));
                    if ui
                        .small_button("x")
                        .on_hover_text("Remove this layer")
                        .clicked()
                    {
                        remove = Some(index);
                    }
                }
                ui.end_row();
            }
        });
    if count < MAX_LAYERS && ui.button("Add layer").clicked() {
        let mut number = count;
        while names.contains(&format!("layer{number}")) {
            number += 1;
        }
        names.push(format!("layer{number}"));
    }

    // The matrix: a cell per pair, upper triangle, ticked when the pair collides.
    let mut table = layers.clone();
    ui.add_space(4.0);
    ui.label("Collides with:");
    egui::ScrollArea::horizontal()
        .id_salt("collision_matrix")
        .show(ui, |ui| {
            egui::Grid::new("collision_matrix_grid")
                .spacing([2.0, 2.0])
                .show(ui, |ui| {
                    ui.label("");
                    for column in (0..count).rev() {
                        ui.label(egui::RichText::new(&layers.names()[column]).small())
                            .on_hover_text(&layers.names()[column]);
                    }
                    ui.end_row();
                    for row in 0..count {
                        ui.label(&layers.names()[row]);
                        for column in (0..count).rev() {
                            if column < row {
                                ui.label("");
                                continue;
                            }
                            let mut value = table.collides(row, column);
                            if ui
                                .checkbox(&mut value, "")
                                .on_hover_text(format!(
                                    "{} and {}",
                                    layers.names()[row],
                                    layers.names()[column]
                                ))
                                .changed()
                            {
                                table.set_collides(row, column, value);
                            }
                        }
                        ui.end_row();
                    }
                });
        });

    // Rebuild from the edited names and ticks, dropping a removed layer.
    let kept: Vec<usize> = (0..names.len()).filter(|&i| Some(i) != remove).collect();
    let ignore: Vec<[String; 2]> = kept
        .iter()
        .flat_map(|&a| kept.iter().map(move |&b| (a, b)))
        .filter(|&(a, b)| a <= b && a < count && b < count && !table.collides(a, b))
        .map(|(a, b)| [names[a].clone(), names[b].clone()])
        .collect();
    let listed: Vec<String> = kept.iter().skip(1).map(|&i| names[i].clone()).collect();
    if listed == layers.names()[1..] && ignore == layers.ignored_pairs() {
        return;
    }
    // Wait for a valid table while a name is being typed (empty or a duplicate).
    if let Ok(edited) = CollisionLayers::new(&listed, &ignore)
        && let Err(error) = editor.set_collision_layers(&edited)
    {
        state.error(error);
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
