//! Scene settings (environment and globals, saved in the scene) and project settings
//! (saved in `ackee.toml`).

use ackee_editor_core::Editor;
use ackee_engine::render::RenderVolume;
use ackee_engine::render_volumes::blended_settings_at;
use ackee_engine::scene::format::{
    AmbientOcclusionDesc, AntiAliasingDesc, AutoExposureDesc, DepthOfFieldDesc, ExposureModeDesc,
    MotionBlurDesc, ReflectionModeDesc, ReflectionResolutionDesc, ReflectionsDesc, TonemapperDesc,
};
use egui::RichText;

use crate::app::{UiState, scene_files};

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
    egui::CollapsingHeader::new(RichText::new("In force").strong())
        .id_salt("settings in force")
        .default_open(volumes > 0)
        .show(ui, |ui| {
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
        });
}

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
                ui.label("Exposure").on_hover_text(
                    "A multiplier, the camera's own aperture and shutter, or metered from                      the frame",
                );
                let mut mode = match environment.exposure_mode {
                    None => 0,
                    Some(ExposureModeDesc::Physical) => 1,
                    Some(ExposureModeDesc::Auto(_)) => 2,
                };
                egui::ComboBox::from_id_salt("exposure_mode")
                    .selected_text(["Manual", "Physical", "Auto"][mode])
                    .show_ui(ui, |ui| {
                        for (index, label) in ["Manual", "Physical", "Auto"].into_iter().enumerate()
                        {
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
                    None => {
                        ui.label("Exposure multiplier");
                        ui.add(egui::Slider::new(&mut environment.exposure, 0.1..=4.0));
                        ui.end_row();
                    }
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
                ui.label("Dynamic GI").on_hover_text(
                    "Indirect light that follows the scene: probes tracing a voxel clipmap                      around the camera. Full-tier GPUs only; WebGL2-class ones keep the baked                      light probe volumes",
                );
                ui.checkbox(&mut environment.dynamic_gi, "");
                ui.end_row();
                ui.label("Reflections").on_hover_text(
                    "Reflections on smooth surfaces, over the reflection probes and the sky.                      Full-tier GPUs only",
                );
                let mut reflections = environment.reflections.is_some();
                if ui.checkbox(&mut reflections, "").changed() {
                    environment.reflections = reflections.then(ReflectionsDesc::default);
                }
                ui.end_row();
                if let Some(settings) = &mut environment.reflections {
                    ui.label("Reflection mode").on_hover_text(
                        "Auto traces the scene wherever the GPU has ray queries and marches                          the screen where it doesn't; the other two say which",
                    );
                    egui::ComboBox::from_id_salt("reflection_mode")
                        .selected_text(format!("{:?}", settings.mode))
                        .show_ui(ui, |ui| {
                            for mode in [
                                ReflectionModeDesc::Auto,
                                ReflectionModeDesc::ScreenSpace,
                                ReflectionModeDesc::RayTraced,
                            ] {
                                ui.selectable_value(
                                    &mut settings.mode,
                                    mode,
                                    format!("{mode:?}"),
                                );
                            }
                        });
                    ui.end_row();
                    ui.label("Reflection rays")
                        .on_hover_text("Ray traced only: rays per pixel");
                    egui::ComboBox::from_id_salt("reflection_resolution")
                        .selected_text(format!("{:?}", settings.resolution))
                        .show_ui(ui, |ui| {
                            for resolution in [
                                ReflectionResolutionDesc::Half,
                                ReflectionResolutionDesc::Full,
                            ] {
                                ui.selectable_value(
                                    &mut settings.resolution,
                                    resolution,
                                    format!("{resolution:?}"),
                                );
                            }
                        });
                    ui.end_row();
                    ui.label("Reflection distance").on_hover_text(
                        "Ray traced only: how far a ray goes, and how far from the camera a                          mesh joins the ray scene",
                    );
                    ui.add(egui::Slider::new(&mut settings.distance, 10.0..=1000.0).suffix(" m"));
                    ui.end_row();
                    ui.label("Reflection roughness").on_hover_text(
                        "The roughness a surface stops taking the trace at. The ray-traced                          path reaches further than this on its own",
                    );
                    ui.add(egui::Slider::new(&mut settings.max_roughness, 0.0..=1.0));
                    ui.end_row();
                }
                ui.label("Depth of field").on_hover_text(
                    "The lens's own blur. Where the focus plane is comes from the active                      camera's physical settings, not from here",
                );
                let mut dof = environment.depth_of_field.is_some();
                if ui.checkbox(&mut dof, "").changed() {
                    environment.depth_of_field = dof.then(DepthOfFieldDesc::default);
                }
                ui.end_row();
                if let Some(settings) = &mut environment.depth_of_field {
                    ui.label("Blur radius")
                        .on_hover_text("The largest circle of confusion, in pixels");
                    ui.add(egui::Slider::new(&mut settings.max_radius, 2.0..=64.0).suffix(" px"));
                    ui.end_row();
                    ui.label("Blur samples");
                    ui.add(egui::Slider::new(&mut settings.samples, 4..=64));
                    ui.end_row();
                }
                ui.label("Motion blur")
                    .on_hover_text("Smears what moved, along this frame's motion vectors");
                let mut blur = environment.motion_blur.is_some();
                if ui.checkbox(&mut blur, "").changed() {
                    environment.motion_blur = blur.then(MotionBlurDesc::default);
                }
                ui.end_row();
                if let Some(settings) = &mut environment.motion_blur {
                    ui.label("Shutter").on_hover_text(
                        "How much of the frame the shutter is open for. One is a full                          shutter: a thing moving a hundred pixels a frame smears a hundred                          pixels",
                    );
                    ui.add(egui::Slider::new(&mut settings.shutter, 0.0..=1.0));
                    ui.end_row();
                    ui.label("Smear samples");
                    ui.add(egui::Slider::new(&mut settings.samples, 4..=64));
                    ui.end_row();
                    ui.label("Longest smear");
                    ui.add(egui::Slider::new(&mut settings.max_pixels, 8.0..=256.0).suffix(" px"));
                    ui.end_row();
                }
                ui.label("Cluster error").on_hover_text(
                    "Virtual geometry: the screen error in pixels a cluster is allowed before                      it is expanded. One pixel is as fine as the screen can show; raising it                      trades detail for triangles",
                );
                ui.add(
                    egui::Slider::new(&mut environment.virtual_geometry.error, 0.25..=16.0)
                        .suffix(" px"),
                );
                ui.end_row();
                ui.label("Cluster pages").on_hover_text(
                    "Virtual geometry: how much of the cluster pages to keep resident. The                      renderer lowers it to what the GPU will bind as one buffer",
                );
                ui.add(
                    egui::Slider::new(
                        &mut environment.virtual_geometry.page_budget_mib,
                        16..=2048,
                    )
                    .suffix(" MiB"),
                );
                ui.end_row();
                ui.label("Compute rasterizer").on_hover_text(
                    "Virtual geometry: rasterize the clusters that come out a few pixels                      across in a compute shader rather than drawing them. Off by default — it                      pays back where clusters are tiny and numerous and costs where they are                      not, and both paths draw the same picture, so measure",
                );
                ui.checkbox(
                    &mut environment.virtual_geometry.software_raster,
                    "Small clusters",
                );
                ui.end_row();
                ui.label("Gravity");
                ui.horizontal(|ui| {
                    for component in &mut environment.gravity {
                        ui.add(egui::DragValue::new(component).speed(0.05).max_decimals(2));
                    }
                });
                ui.end_row();
            });
        egui::CollapsingHeader::new(RichText::new("Grading").strong())
            .id_salt("grading")
            .default_open(false)
            .show(ui, |ui| {
                let grading = &mut environment.grading;
                egui::Grid::new("grading").num_columns(2).show(ui, |ui| {
                    ui.label("Tonemapper").on_hover_text(
                        "ACES is what Ackee has always used; AgX keeps a bright colour in its                          hue; Neutral leaves in-gamut colours where they are; Clamp is no curve",
                    );
                    egui::ComboBox::from_id_salt("tonemapper")
                        .selected_text(format!("{:?}", grading.tonemapper))
                        .show_ui(ui, |ui| {
                            for curve in [
                                TonemapperDesc::Aces,
                                TonemapperDesc::AgX,
                                TonemapperDesc::Neutral,
                                TonemapperDesc::Clamp,
                            ] {
                                ui.selectable_value(
                                    &mut grading.tonemapper,
                                    curve,
                                    format!("{curve:?}"),
                                );
                            }
                        });
                    ui.end_row();
                    ui.label("Temperature").on_hover_text(
                        "The colour of the light being corrected for, so above 6500 cools                          the image",
                    );
                    ui.add(
                        egui::Slider::new(&mut grading.temperature, 1667.0..=25000.0).suffix(" K"),
                    );
                    ui.end_row();
                    ui.label("Tint")
                        .on_hover_text("Green and magenta, which a temperature cannot reach");
                    ui.add(egui::Slider::new(&mut grading.tint, -1.0..=1.0));
                    ui.end_row();
                    ui.label("Saturation");
                    ui.add(egui::Slider::new(&mut grading.saturation, 0.0..=2.0));
                    ui.end_row();
                    ui.label("Contrast");
                    ui.add(egui::Slider::new(&mut grading.contrast, 0.0..=2.0));
                    ui.end_row();
                    for (label, value) in [
                        ("Lift", &mut grading.lift),
                        ("Gamma", &mut grading.gamma),
                        ("Gain", &mut grading.gain),
                        ("Shadows", &mut grading.shadows),
                        ("Midtones", &mut grading.midtones),
                        ("Highlights", &mut grading.highlights),
                    ] {
                        ui.label(label);
                        ui.color_edit_button_rgb(value);
                        ui.end_row();
                    }
                    ui.label("Vignette");
                    ui.add(egui::Slider::new(&mut grading.vignette, 0.0..=1.0));
                    ui.end_row();
                    ui.label("Chromatic aberration")
                        .on_hover_text("Pixels at 1080p, at the edge of the frame");
                    ui.add(egui::Slider::new(
                        &mut grading.chromatic_aberration,
                        0.0..=8.0,
                    ));
                    ui.end_row();
                    ui.label("Film grain");
                    ui.add(egui::Slider::new(&mut grading.grain, 0.0..=1.0));
                    ui.end_row();
                    ui.label("Dither").on_hover_text(
                        "Triangular dither before quantizing: a banded gradient becomes a                          smooth one, at the cost of a step of noise",
                    );
                    ui.checkbox(&mut grading.dither, "");
                    ui.end_row();
                    ui.label("Lookup table")
                        .on_hover_text("A .cube file in the asset directory, applied last");
                    let mut lut = grading.lut.clone().unwrap_or_default();
                    if ui
                        .add(egui::TextEdit::singleline(&mut lut).hint_text("grades/warm.cube"))
                        .lost_focus()
                    {
                        grading.lut = (!lut.trim().is_empty()).then(|| lut.trim().to_owned());
                    }
                    ui.end_row();
                });
            });

        if environment != before {
            let result = editor.set_environment(environment, Some("environment".into()));
            state.report(result);
        }
    });

    ui.add_space(8.0);
    settings_in_force(ui, editor);

    ui.add_enabled_ui(editing, |ui| {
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
                egui::Color32::from_rgb(230, 110, 90),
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
