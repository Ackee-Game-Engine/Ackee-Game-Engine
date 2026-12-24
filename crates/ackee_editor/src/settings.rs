//! Scene settings (environment and globals, saved in the scene) and project settings
//! (saved in `ackee.toml`).

use std::path::Path;

use ackee_editor_core::Editor;
use ackee_engine::render::{
    AntiAliasing, RenderCaps, RenderVolume, Renderer, Tier, UpscalerQuality, wgpu,
};
use ackee_engine::render_volumes::blended_settings_at;
use ackee_engine::scene::format::{
    AntiAliasingDesc, AutoExposureDesc, EnvironmentDesc, ExposureModeDesc, UpscalerQualityDesc,
    WeatherDesc,
};
use egui::RichText;

use crate::app::{UiState, scene_files};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// Seconds a change made while playing takes to arrive, until the panel is told otherwise.
///
/// Weather is slow, and everything the engine does to it is a walk rather than a jump -- but
/// a panel is not gameplay: two seconds is long enough to watch the sky follow the slider and
/// short enough that dragging one is not chasing a value round the room. A minute, which is
/// what a preset defaults to, would make the card feel broken.
pub(crate) const DEFAULT_TRANSITION: f32 = 2.0;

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
            // With no volume and no graphics switch, what is drawn is the scene as written.
            if volumes == 0 && active.sources.is_empty() {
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
                        "upscaler_quality",
                        "Upscaler quality",
                        format!("{:?}", settings.upscaler_quality),
                    );
                    row(
                        "sharpness",
                        "Sharpness",
                        format!("{:.2}", settings.sharpness),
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
                    row("toon", "Toon shading", settings.toon.is_some().to_string());
                    row(
                        "outline",
                        "Outlines",
                        settings.outline.is_some().to_string(),
                    );
                });
        },
    );
}

/// Says, above the scene's own settings, which of them the project's Graphics switches lay
/// over: the rows below are what the scene asks for, and with a switch set, not what is drawn.
fn graphics_note(ui: &mut egui::Ui, editor: &Editor, state: &mut UiState) {
    let graphics = editor.graphics();
    if graphics.is_empty() {
        return;
    }
    let set: Vec<String> = ackee_project::graphics::SWITCHES
        .iter()
        .filter_map(|switch| {
            let value = graphics.get(switch.name)?;
            Some(format!(
                "{} {}",
                switch.title,
                match switch.value_name(value).as_str() {
                    "on" | "off" => switch.value_name(value),
                    choice => choice.to_uppercase(),
                }
            ))
        })
        .collect();
    egui::Frame::new()
        .fill(theme::ACCENT_TINT)
        .stroke(egui::Stroke::new(1.0, theme::ACCENT_LINE))
        .corner_radius(theme::RADIUS)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::icon(ui, Icon::Spark, theme::ACCENT);
                ui.add(
                    egui::Label::new(
                        RichText::new("Graphics switches override this scene")
                            .font(theme::semibold(12.5))
                            .color(theme::TEXT),
                    )
                    .wrap(),
                );
            });
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "{}. The rows below are what the scene asks for; In force at the \
                         camera, further down, is what is drawn.",
                        set.join(", ")
                    ))
                    .size(11.5)
                    .color(theme::TEXT_SECONDARY),
                )
                .wrap(),
            );
            if widgets::button(ui, Some(Icon::Spark), "Graphics…", ButtonKind::Normal)
                .on_hover_text("Open the toolbar's Graphics menu")
                .clicked()
            {
                state.open_graphics_menu = true;
            }
        });
    ui.add_space(6.0);
}

pub fn scene_settings(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    graphics_note(ui, editor, state);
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
        // Some fields are not rows and are drawn elsewhere: `grading`, which is long enough
        // to want a section; `exposure_mode`, an enum carrying a struct; `weather`, which
        // has a card of its own below because it is a dozen dials, a clock and a state the
        // running game owns instead of the scene; and the anti-aliasing with its upscaler
        // quality and sharpness, which the Upscaling card below draws beside what this
        // machine can run.
        crate::inspector::reflected_ui_except(
            ui,
            "environment",
            &mut environment,
            editor.asset_root(),
            &UPSCALING_FIELDS
                .iter()
                .copied()
                .chain(["grading", "weather"])
                .chain(LOOK_FIELDS)
                .collect::<Vec<_>>(),
        );
        // The computed sky's presets (Phase 50e): its air and clouds in one step, each drawn
        // as a thumbnail of its sky.
        crate::sky::preset_strip(ui, editor, state);
        egui::Grid::new("exposure").num_columns(2).show(ui, |ui| {
            ui.label("Exposure").on_hover_text(
                "The multiplier above, the camera's own aperture and shutter, or metered from the frame",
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

    // The scene's sky asset, edited with the viewport following (Phase 50g).
    crate::sky::sky_card(ui, editor, state);
    look_settings(ui, editor, state);
    weather_settings(ui, editor, state);
    forecast_settings(ui, editor, state);
    upscaling_settings(ui, editor, state);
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

/// The environment fields the Toon shading and Outlines cards draw, which the Environment card
/// leaves out.
const LOOK_FIELDS: [&str; 2] = ["toon", "outline"];

/// The Toon shading and Outlines cards: the scene's `environment.toon` and
/// `environment.outline`, each a switch and, while it is on, its settings.
///
/// They are cards of their own rather than two more sections of the Environment card because
/// together they are the scene's *look* -- a cel-shaded game turns both on in its first minute
/// and tunes them for a week -- and because off has to be one click that keeps nothing: a
/// scene without them renders exactly the frame it always did. Turning one back on starts from
/// the defaults (`docs/book/src/rendering.md` says what each number does). Editing goes through
/// `Edit::Environment` like the rest of the environment: one undo step per change, saved with
/// the scene.
fn look_settings(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    let mut environment = editor.environment();
    let before = environment.clone();
    let root = editor.asset_root().to_path_buf();
    widgets::card(
        ui,
        "scene toon shading",
        Icon::Sun,
        theme::ACCENT,
        "Toon shading",
        environment.toon.is_some().then_some(("on", theme::OK)),
        |_| {},
        |ui| {
            ui.add_enabled_ui(editing, |ui| {
                let mut on = environment.toon.is_some();
                ui.checkbox(&mut on, "Cel-shade every lit material").on_hover_text(
                    "Soft-edged bands of light, a tinted shadow side, a rim at the silhouette and \
                     one hard highlight. A material opts out with `toon: Some(false)`",
                );
                match (on, environment.toon.is_some()) {
                    (true, false) => environment.toon = Some(Default::default()),
                    (false, true) => environment.toon = None,
                    _ => {}
                }
                if let Some(toon) = environment.toon.as_mut() {
                    crate::inspector::reflected_ui(ui, "toon", toon, &root);
                }
            });
        },
    );
    widgets::card(
        ui,
        "scene outlines",
        Icon::Graph,
        theme::ACCENT,
        "Outlines",
        environment.outline.is_some().then_some(("on", theme::OK)),
        |_| {},
        |ui| {
            ui.add_enabled_ui(editing, |ui| {
                let mut on = environment.outline.is_some();
                ui.checkbox(&mut on, "Ink silhouettes and creases").on_hover_text(
                    "Lines from the depth and normals, drawn before anti-aliasing and faded out \
                     with distance and into the fog",
                );
                match (on, environment.outline.is_some()) {
                    (true, false) => environment.outline = Some(Default::default()),
                    (false, true) => environment.outline = None,
                    _ => {}
                }
                if let Some(outline) = environment.outline.as_mut() {
                    crate::inspector::reflected_ui(ui, "outline", outline, &root);
                }
            });
        },
    );
    if editing && environment != before {
        let result = editor.set_environment(environment, Some("toon and outlines".into()));
        state.report(result);
    }
}

/// The weather card: the scene's `environment.weather`, or the running world's [`Weather`].
///
/// One set of controls over two states, and which one it is holding is the whole design.
/// Editing, the document owns the weather: every change goes through `Edit::Environment`, is
/// one step in the History panel, and is written to the scene file. Playing, the resource
/// owns it: the same sliders set *targets* on the running simulation over a transition, the
/// scrubber snaps the clock, and the scene file is not touched at all — trying a storm out in
/// the viewport is not an edit, and the card says so with a `live` tag rather than by going
/// grey like the rest of the panel does.
fn weather_settings(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    let live = !editing && editor.weather().is_some();
    let mut environment = editor.environment();
    let Some(before) = (match live {
        true => editor.live_weather(),
        false => environment.weather.clone(),
    }) else {
        no_weather(ui, editor, state, environment, editing);
        return;
    };

    let presets = editor.weather_presets();
    let asset_root = editor.asset_root().to_owned();
    let mut desc = before.clone();
    let mut transition = state.weather_transition;
    let mut remove = false;
    widgets::card(
        ui,
        "scene weather",
        Icon::Cloud,
        theme::BLUE,
        "Weather",
        live.then_some(("live", theme::LIVE)),
        |ui| {
            if !editing {
                return;
            }
            widgets::kebab_menu(ui, |ui| {
                if ui.button("Remove the weather").clicked() {
                    remove = true;
                    ui.close();
                }
            });
        },
        |ui| {
            state.weather_shown = Some(std::time::Instant::now());
            ui.add_enabled_ui(editing || live, |ui| {
                weather_ui(ui, &mut desc, &presets, &asset_root, live, &mut transition);
            });
        },
    );
    state.weather_transition = transition;

    if remove {
        environment.weather = None;
        let result = editor.set_environment(environment, None);
        state.report(result);
        return;
    }
    if desc == before {
        return;
    }
    if live {
        let preset = (desc.preset != before.preset).then(|| desc.preset.clone());
        let result = editor.set_live_weather(&desc, transition);
        state.report(result);
        // After the fields, so that a preset chosen in the same frame as a slider moved wins:
        // the preset is the coarser instruction and is what was asked for last.
        match preset {
            Some(Some(name)) => {
                let result = editor.apply_weather_preset(&name, transition);
                state.report(result);
            }
            Some(None) => {
                if let Some(weather) = editor.weather_mut() {
                    weather.set_preset_name(None);
                }
            }
            None => {}
        }
    } else if editing {
        environment.weather = Some(desc);
        let result = editor.set_environment(environment, Some("weather".into()));
        state.report(result);
    }
}

/// The forecast card (Phase 53h): the scene's `*.forecast.ron` laid out over the hours ahead,
/// each preset it takes as a band of colour and each storm it spawns as a mark, with a
/// scrubber that puts the viewport's weather where the forecast would have it at that hour.
/// Scrubbing is a look, not an edit: "Back to now" puts the weather back as it was.
fn forecast_settings(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let Some(timeline) = editor.forecast_timeline(state.forecast_span) else {
        return;
    };
    let mut scrub = editor.forecast_scrub();
    widgets::card(
        ui,
        "scene forecast",
        Icon::Cloud,
        theme::BLUE,
        "Forecast",
        scrub.is_some().then_some(("preview", theme::LIVE)),
        |_| {},
        |ui| {
            ui.label(
                RichText::new(&timeline.path)
                    .monospace()
                    .size(11.0)
                    .color(theme::TEXT_SECONDARY),
            );
            ui.horizontal(|ui| {
                ui.label("Hours ahead");
                ui.add(
                    egui::DragValue::new(&mut state.forecast_span)
                        .range(1.0..=24.0 * 14.0)
                        .speed(1.0),
                );
            });
            let span = timeline.span.max(1e-3);
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), 34.0),
                egui::Sense::click_and_drag(),
            );
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 3.0, theme::INSET);
            let x_of = |hours: f64| rect.left() + (hours / span) as f32 * rect.width();
            // The presets as bands, each from where it is taken to where the next is.
            let mut bands: Vec<(f64, String)> = Vec::new();
            if let Some(name) = &timeline.preset {
                bands.push((0.0, name.clone()));
            }
            for stop in &timeline.stops {
                if let ackee_engine::weather_map::ForecastStop::Preset { hours, name } = stop {
                    bands.push((*hours, name.clone()));
                }
            }
            for (i, (from, name)) in bands.iter().enumerate() {
                let to = bands.get(i + 1).map_or(span, |(h, _)| *h);
                let colour = preset_colour(name);
                let band = egui::Rect::from_x_y_ranges(
                    x_of(*from)..=x_of(to),
                    rect.top() + 2.0..=rect.bottom() - 12.0,
                );
                painter.rect_filled(band, 2.0, colour);
                if band.width() > 40.0 {
                    painter.text(
                        band.left_center() + egui::vec2(4.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        name,
                        egui::FontId::proportional(10.0),
                        theme::TEXT,
                    );
                }
            }
            for stop in &timeline.stops {
                if let ackee_engine::weather_map::ForecastStop::Storm { hours, .. } = stop {
                    let x = x_of(*hours);
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            egui::pos2(x, rect.bottom() - 11.0),
                            egui::pos2(x - 4.0, rect.bottom() - 2.0),
                            egui::pos2(x + 4.0, rect.bottom() - 2.0),
                        ],
                        egui::Color32::from_rgb(255, 170, 40),
                        egui::Stroke::NONE,
                    ));
                }
            }
            // Days.
            let mut day = 24.0 - timeline.start.rem_euclid(24.0);
            while day < span {
                let x = x_of(day);
                painter.line_segment(
                    [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                    egui::Stroke::new(1.0, theme::TEXT_TERTIARY),
                );
                day += 24.0;
            }
            if let Some(pointer) = response.interact_pointer_pos()
                && (response.dragged() || response.clicked())
            {
                let hours = f64::from((pointer.x - rect.left()) / rect.width().max(1.0)) * span;
                state.forecast_hours = hours.clamp(0.0, span);
                scrub = Some(state.forecast_hours);
            }
            if let Some(hours) = scrub {
                let x = x_of(hours);
                painter.line_segment(
                    [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                    egui::Stroke::new(2.0, theme::LIVE),
                );
            }
            ui.horizontal(|ui| {
                let mut hours = state.forecast_hours;
                let slider = ui.add(
                    egui::Slider::new(&mut hours, 0.0..=span)
                        .suffix(" h")
                        .text("Scrub"),
                );
                if slider.changed() {
                    state.forecast_hours = hours;
                    scrub = Some(hours);
                }
                if editor.forecast_scrub().is_some() && ui.button("Back to now").clicked() {
                    editor.end_forecast_scrub();
                    scrub = None;
                    state.forecast_hours = 0.0;
                }
            });
            ui.label(
                RichText::new(format!(
                    "{} presets and {} storms in the next {} hours",
                    bands
                        .len()
                        .saturating_sub(usize::from(timeline.preset.is_some())),
                    timeline
                        .stops
                        .iter()
                        .filter(|s| matches!(
                            s,
                            ackee_engine::weather_map::ForecastStop::Storm { .. }
                        ))
                        .count(),
                    span as u32,
                ))
                .size(11.0)
                .color(theme::TEXT_TERTIARY),
            );
        },
    );
    if let Some(hours) = scrub
        && editor.forecast_scrub() != Some(hours)
    {
        let result = editor.scrub_forecast(hours);
        state.report(result);
    }
}

/// A colour for a preset's band on the forecast timeline: the obvious ones by name, the rest
/// by a hash of it.
fn preset_colour(name: &str) -> egui::Color32 {
    let stem = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match stem.trim_end_matches(".weather.ron") {
        "clear" => egui::Color32::from_rgb(90, 150, 220),
        "overcast" => egui::Color32::from_rgb(120, 125, 135),
        "drizzle" => egui::Color32::from_rgb(90, 120, 160),
        "storm" => egui::Color32::from_rgb(70, 70, 120),
        "blizzard" => egui::Color32::from_rgb(200, 210, 230),
        "fog" => egui::Color32::from_rgb(160, 160, 150),
        other => {
            let hash = other.bytes().fold(0x811c_9dc5u32, |h, b| {
                (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
            });
            egui::Color32::from_rgb(
                80 + (hash & 0x7f) as u8,
                80 + ((hash >> 8) & 0x7f) as u8,
                80 + ((hash >> 16) & 0x7f) as u8,
            )
        }
    }
}

/// The card a scene without weather gets: what it would mean, and the button that adds it.
fn no_weather(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    mut environment: ackee_engine::scene::format::EnvironmentDesc,
    editing: bool,
) {
    let mut add = false;
    widgets::card(
        ui,
        "scene weather",
        Icon::Cloud,
        theme::TEXT_TERTIARY,
        "Weather",
        None,
        |_| {},
        |ui| {
            ui.label(
                RichText::new(
                    "No weather: a static sky, a sun wherever the scene's lights point, and \
                     no `weather` in the report.",
                )
                .size(11.0)
                .color(theme::TEXT_TERTIARY),
            );
            ui.add_space(4.0);
            add = ui
                .add_enabled_ui(editing, |ui| {
                    widgets::button(ui, Some(Icon::Plus), "Add weather", ButtonKind::Normal)
                })
                .inner
                .clicked();
        },
    );
    if add {
        environment.weather = Some(WeatherDesc::default());
        let result = editor.set_environment(environment, None);
        state.report(result);
    }
}

/// The controls themselves, over whichever state the mode handed them.
///
/// Most of the rows come out of `WeatherDesc`'s own reflection, so a field added to the scene
/// format turns up here with its label, its tooltip and its range — the same bargain the
/// Environment card above strikes. What is hand-written is what reflection cannot say: the
/// preset is a file name and wants the list of files, the time of day is a number that has to
/// read as a time, and the storm's four settings want a heading of their own rather than four
/// more rows between the fog and the wind.
fn weather_ui(
    ui: &mut egui::Ui,
    desc: &mut WeatherDesc,
    presets: &[String],
    asset_root: &Path,
    live: bool,
    transition: &mut f32,
) {
    egui::Grid::new("weather clock")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("Preset").on_hover_text(
                "A `*.weather.ron` under `content/weather`, or a path under the assets",
            );
            egui::ComboBox::from_id_salt("weather_preset")
                .selected_text(desc.preset.as_deref().unwrap_or("(none)"))
                .show_ui(ui, |ui| {
                    let mut chosen = desc.preset.clone();
                    ui.selectable_value(&mut chosen, None, "(none)");
                    for name in presets {
                        ui.selectable_value(&mut chosen, Some(name.clone()), name);
                    }
                    if chosen != desc.preset {
                        desc.preset = chosen;
                        // The state is not the preset's yet: it is about to be walked there.
                        desc.preset_applied = false;
                    }
                });
            ui.end_row();

            ui.label("Time of day")
                .on_hover_text("Local solar time: noon is when the sun is highest");
            ui.horizontal(|ui| {
                ui.add(
                    egui::Slider::new(&mut desc.time_of_day, 0.0..=24.0)
                        .show_value(false)
                        .custom_formatter(|hours, _| clock_label(hours as f32)),
                );
                ui.label(
                    RichText::new(clock_label(desc.time_of_day))
                        .monospace()
                        .color(theme::TEXT_SECONDARY),
                );
            });
            ui.end_row();

            ui.label("Advance time")
                .on_hover_text("Whether the clock runs, and how long a game day takes");
            ui.horizontal(|ui| {
                ui.checkbox(&mut desc.advance_time, "");
                ui.add(
                    egui::DragValue::new(&mut desc.day_length)
                        .speed(1.0)
                        .range(0.0..=86_400.0)
                        .suffix(" s/day"),
                );
            });
            ui.end_row();

            if live {
                ui.label("Transition").on_hover_text(
                    "Seconds a change made here takes to arrive in the running game",
                );
                ui.add(
                    egui::DragValue::new(transition)
                        .speed(0.1)
                        .range(0.0..=600.0)
                        .suffix(" s"),
                );
                ui.end_row();
            }
        });

    crate::inspector::reflected_ui_only(
        ui,
        "weather place",
        desc,
        asset_root,
        &["latitude", "date"],
    );

    sub_heading(ui, "Sky and ground");
    crate::inspector::reflected_ui_only(
        ui,
        "weather sky",
        desc,
        asset_root,
        &[
            "cloud_cover",
            "fog_density",
            "wetness",
            "snow_cover",
            "temperature",
        ],
    );

    sub_heading(ui, "Precipitation");
    crate::inspector::reflected_ui(ui, "weather rain", &mut desc.precipitation, asset_root);

    sub_heading(ui, "Wind");
    crate::inspector::reflected_ui(ui, "weather wind", &mut desc.wind, asset_root);

    egui::CollapsingHeader::new(RichText::new("Storm").strong())
        .id_salt("weather storm")
        .default_open(false)
        .show(ui, |ui| {
            crate::inspector::reflected_ui(ui, "weather bolts", &mut desc.storm, asset_root);
            crate::inspector::reflected_ui_only(
                ui,
                "weather flash",
                desc,
                asset_root,
                &["cloud_base", "bolt_frames", "flash_frames"],
            );
            // `thunder` is `#[reflect(skip)]` — a sound, not a setting — so it gets a row of
            // its own that takes a drop from the content browser.
            egui::Grid::new("weather thunder")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Thunder")
                        .on_hover_text("The sound a strike plays, delayed by its distance");
                    let mut path = desc.thunder.clone().unwrap_or_default();
                    if crate::inspector::asset_field(ui, &mut path, asset_root) {
                        desc.thunder = (!path.is_empty()).then_some(path);
                    }
                    ui.end_row();
                });
        });
}

/// The environment fields the Upscaling card draws, which the Environment card leaves out.
const UPSCALING_FIELDS: [&str; 3] = ["anti_aliasing", "upscaler_quality", "sharpness"];

/// `anti_aliasing`'s choices, in the order the settings by name number them (0 to 4).
const ANTI_ALIASING: [(AntiAliasingDesc, &str, &str); 5] = [
    (AntiAliasingDesc::None, "None", "No edge smoothing"),
    (
        AntiAliasingDesc::Fxaa,
        "FXAA",
        "Fast approximate anti-aliasing: cheap, slightly soft",
    ),
    (
        AntiAliasingDesc::Taa,
        "TAA",
        "Temporal anti-aliasing at the window's size",
    ),
    (
        AntiAliasingDesc::Fsr,
        "AMD FSR",
        "AMD FSR: drawn below the window's size and reconstructed at it. FSR 3.1 on the Full \
         tier; TAA with FSR 1 on WebGL2-class GPUs",
    ),
    (
        AntiAliasingDesc::Dlss,
        "NVIDIA DLSS",
        "NVIDIA DLSS in the player where the GPU and its libraries are there; FSR everywhere \
         else, the editor's viewport included",
    ),
];

/// `upscaler_quality`'s choices, in the order the settings by name number them (0 to 4).
const QUALITY: [UpscalerQualityDesc; 5] = [
    UpscalerQualityDesc::Native,
    UpscalerQualityDesc::Quality,
    UpscalerQualityDesc::Balanced,
    UpscalerQualityDesc::Performance,
    UpscalerQualityDesc::UltraPerformance,
];

/// The Upscaling card: the scene's anti-aliasing, upscaler quality and sharpness, what this
/// machine can run in the player and why not, and what the viewport is drawing with now.
///
/// The three settings are `EnvironmentDesc` fields, so the reflected Environment card above
/// could draw them as three more rows, and did. They are drawn here instead, and left out of
/// that card, because they only mean something together and next to the machine: a quality and
/// a sharpness do nothing without an upscaler and go grey without one, the quality is only
/// worth choosing with the render size it gives beside it, and "DLSS" is a choice the editor
/// cannot show and has to explain. Editing goes the same way the Environment card's does,
/// through `Edit::Environment`: one undo step per change (a slider's drag is one), saved with
/// the scene. While playing, the scene's settings are read-only and the live numbers are the
/// game's.
fn upscaling_settings(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    let mut environment = editor.environment();
    let before = environment.clone();
    let machine = editor
        .world()
        .resource::<Renderer>()
        .map(|renderer| (machine_upscalers(renderer), live_upscaling(renderer)));
    let frame_generation = project_frame_generation(editor);
    widgets::card(
        ui,
        "scene upscaling",
        Icon::Image,
        theme::GRAPH,
        "Upscaling",
        (!editing).then_some(("live", theme::LIVE)),
        |_| {},
        |ui| {
            ui.add_enabled_ui(editing, |ui| upscaling_ui(ui, &mut environment));
            let Some((machine, live)) = &machine else {
                return;
            };
            sub_heading(ui, "This machine");
            machine_ui(ui, machine, frame_generation.as_deref());
            sub_heading(
                ui,
                if editing {
                    "In the viewport"
                } else {
                    "In the viewport, playing"
                },
            );
            live_ui(ui, live);
        },
    );
    if editing && environment != before {
        let result = editor.set_environment(environment, Some("upscaling".into()));
        state.report(result);
    }
}

/// The scene's three settings.
fn upscaling_ui(ui: &mut egui::Ui, environment: &mut EnvironmentDesc) {
    let upscales = matches!(
        environment.anti_aliasing,
        AntiAliasingDesc::Fsr | AntiAliasingDesc::Dlss
    );
    egui::Grid::new("upscaling").num_columns(2).show(ui, |ui| {
        ui.label("Anti-aliasing")
            .on_hover_text("How edges are smoothed, and whether an upscaler draws the frame");
        let chosen = ANTI_ALIASING
            .iter()
            .find(|(mode, ..)| *mode == environment.anti_aliasing)
            .map_or("", |(_, label, _)| label);
        egui::ComboBox::from_id_salt("anti_aliasing")
            .selected_text(chosen)
            .show_ui(ui, |ui| {
                for (mode, label, tip) in ANTI_ALIASING {
                    ui.selectable_value(&mut environment.anti_aliasing, mode, label)
                        .on_hover_text(tip);
                }
            });
        ui.end_row();

        ui.add_enabled_ui(upscales, |ui| {
            ui.label("Quality").on_hover_text(
                "How far below the window the upscaler draws. Native draws at the \
                     window's size and uses the upscaler as anti-aliasing alone (DLAA, or \
                     FSR's native anti-aliasing)",
            )
        });
        ui.add_enabled_ui(upscales, |ui| {
            egui::ComboBox::from_id_salt("upscaler_quality")
                .selected_text(quality_label(environment.upscaler_quality))
                .show_ui(ui, |ui| {
                    for quality in QUALITY {
                        ui.selectable_value(
                            &mut environment.upscaler_quality,
                            quality,
                            quality_label(quality),
                        );
                    }
                });
        });
        ui.end_row();

        ui.add_enabled_ui(upscales, |ui| {
            ui.label("Sharpness").on_hover_text(
                "How much FSR sharpens what it reconstructs, through RCAS; DLSS ignores it. \
                     0.8 is FidelityFX's default",
            )
        });
        ui.add_enabled(
            upscales,
            egui::Slider::new(&mut environment.sharpness, 0.0..=1.0),
        );
        ui.end_row();
    });
    if !upscales {
        ui.label(
            RichText::new("Quality and sharpness are for FSR and DLSS.")
                .size(11.0)
                .color(theme::TEXT_TERTIARY),
        );
    }
}

/// A quality mode with the render scale it asks for: "Balanced · 59%".
fn quality_label(quality: UpscalerQualityDesc) -> String {
    let index = QUALITY.iter().position(|q| *q == quality).unwrap_or(1);
    let mode = UpscalerQuality::from_index(index as u32).unwrap_or_default();
    format!(
        "{} · {:.0}%",
        mode.label(),
        (mode.render_scale() * 100.0).round()
    )
}

/// What this machine can run in the player, and why not, as the card shows it.
///
/// Worked out once per adapter. The editor's renderer never asks for DLSS -- only the windowed
/// player does, so that everything else (the editor, headless runs, tests, screenshots) keeps
/// the plain instance and device byte for byte -- so its own caps say "no" to DLSS on every
/// machine, which is true of the editor and useless to anyone deciding on a setting. These
/// answers come from the adapter instead, without a device: its vendor and backend, and the
/// `ackee_ngx` shim and NVIDIA's libraries beside the binary. What the driver makes of them is
/// only known when the player starts DLSS, which says so in its log if it disagrees.
#[derive(Debug, Clone)]
struct MachineUpscalers {
    /// FSR's path here: the FSR 3.1 port, or TAA with FSR 1 where there is no temporal
    /// upscaler to run.
    fsr: &'static str,
    /// `Ok` with what was found, or why DLSS cannot run in the player here.
    dlss: Result<String, String>,
    /// DLSS cannot run only because its files are not set up, so whether NVIDIA's SDK is on
    /// this computer is worth saying ([`dlss_sdk_ui`]).
    dlss_needs_files: bool,
    ray_reconstruction: Result<String, String>,
    frame_generation: Result<String, String>,
    /// How dynamic resolution would time the frames on this GPU.
    dynamic_resolution: Result<String, String>,
}

fn machine_upscalers(renderer: &Renderer) -> MachineUpscalers {
    static PROBED: std::sync::Mutex<Option<(String, MachineUpscalers)>> =
        std::sync::Mutex::new(None);
    let info = renderer.adapter().get_info();
    let key = format!(
        "{}/{:?}/{:?}",
        info.name,
        info.backend,
        renderer.caps().tier
    );
    let mut probed = PROBED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((probed_key, answer)) = probed.as_ref()
        && *probed_key == key
    {
        return answer.clone();
    }
    let answer = probe_machine(renderer, &info);
    *probed = Some((key, answer.clone()));
    answer
}

fn probe_machine(renderer: &Renderer, info: &wgpu::AdapterInfo) -> MachineUpscalers {
    let caps = renderer.caps();
    // What `Renderer::upscaler_available` asks of a device for a temporal upscaler.
    let temporal = caps.tier == Tier::Full && caps.compute_shaders && caps.float_render_targets;
    let why = |error: ackee_upscale::UpscaleError| match error {
        ackee_upscale::UpscaleError::Unavailable(why)
        | ackee_upscale::UpscaleError::Failed(why) => why,
    };
    let files = ackee_upscale::dlss::files::installed();
    let mut dlss_needs_files = false;
    let dlss = if !temporal {
        Err("DLSS needs the Full tier".to_owned())
    } else if RenderCaps::dlss_forced_off() {
        Err("ACKEE_DLSS asks for the fallback".to_owned())
    } else if let Err(error) = ackee_upscale::dlss::probe_adapter(info) {
        Err(why(error))
    } else {
        dlss_needs_files = !files.is_ready();
        match &files.shim {
            Err(error) => Err(why(error.clone())),
            Ok(_) if files.super_resolution.is_none() => Err(format!(
                "ackee_ngx.dll is here, and NVIDIA's {} is not beside it",
                ackee_upscale::dlss::files::SUPER_RESOLUTION
            )),
            Ok(_) => Ok(format!(
                "{} on {:?}, with NVIDIA's libraries for {}; the driver is asked when the \
                 player starts it",
                info.name,
                info.backend,
                files.features().join(", ")
            )),
        }
    };
    let ray_reconstruction = match &dlss {
        Err(_) => Err("Ray Reconstruction needs DLSS".to_owned()),
        Ok(_) if RenderCaps::ray_reconstruction_forced_off() => {
            Err("ACKEE_RAY_RECONSTRUCTION asks for the engine's denoiser".to_owned())
        }
        Ok(_) if !caps.ray_query => Err(RenderCaps::why_no_ray_query(renderer.adapter())
            .unwrap_or("it denoises ray-traced reflections, and this GPU has no ray queries")
            .to_owned()),
        Ok(_) if files.ray_reconstruction.is_none() => Err(format!(
            "NVIDIA's {} is not beside ackee_ngx.dll",
            ackee_upscale::dlss::files::RAY_RECONSTRUCTION
        )),
        Ok(_) => ackee_upscale::dlss::DlssRayReconstruction::available(info)
            .map(|()| "on the traced reflections, while DLSS draws the frame".to_owned())
            .map_err(why),
    };
    let frame_generation = if !temporal {
        Err("frame generation needs the Full tier".to_owned())
    } else {
        Ok(
            match ackee_upscale::dlss::DlssFrameGeneration::available(info) {
                Ok(()) if files.frame_generation.is_some() => {
                    "DLSS Frame Generation where the GPU is RTX 40 or later, FSR 3's otherwise"
                        .to_owned()
                }
                _ => "FSR 3's, which runs on any Full-tier GPU".to_owned(),
            },
        )
    };
    MachineUpscalers {
        fsr: if temporal {
            "FSR 3.1, temporal, in compute"
        } else {
            "TAA at the render size, then FSR 1's spatial upscale: no temporal upscaler here"
        },
        dlss,
        dlss_needs_files,
        ray_reconstruction,
        frame_generation,
        dynamic_resolution: Ok(if renderer.gpu_timing_supported() {
            "timed by the GPU's own timestamps".to_owned()
        } else {
            "timed by the CPU's frame interval: this GPU has no timestamps inside encoders, so \
             with vsync set the budget a little above the display's refresh"
                .to_owned()
        }),
    }
}

/// The project's `[window] frame_generation`, as the card shows it; `None` without a project.
///
/// Frame generation is the windowed player's alone -- the editor, headless runs, replays,
/// screenshots and parity never see a generated frame -- so the card only reports the
/// project's setting, and Project Settings is where it is changed.
fn project_frame_generation(editor: &Editor) -> Option<String> {
    editor.project().map(|project| {
        format!(
            "and this project has it {} ([window] frame_generation, in Project Settings)",
            project.manifest.window.frame_generation.name()
        )
    })
}

/// Whether NVIDIA's DLSS SDK is on this computer, for a machine whose GPU could run DLSS and
/// whose engine is not set up for it. The search lists folders on every fixed drive, so it runs
/// once, on a thread of its own, the first time the card has a use for the answer.
fn dlss_sdk_ui(ui: &mut egui::Ui) {
    static FOUND: std::sync::OnceLock<Option<ackee_upscale::dlss::files::Sdk>> =
        std::sync::OnceLock::new();
    static SEARCH: std::sync::Once = std::sync::Once::new();
    SEARCH.call_once(|| {
        let context = ui.ctx().clone();
        let search = move || {
            let _ = FOUND.set(ackee_upscale::dlss::files::find_sdk());
            context.request_repaint();
        };
        let started = std::thread::Builder::new()
            .name("dlss-sdk-search".to_owned())
            .spawn(search);
        if let Err(error) = started {
            ackee_engine::core::log::warn!(%error, "could not look for the DLSS SDK");
            let _ = FOUND.set(None);
        }
    });
    let text = match FOUND.get() {
        None => "Looking for NVIDIA's DLSS SDK on this computer".to_owned(),
        Some(Some(sdk)) => format!(
            "NVIDIA's DLSS SDK is on this computer, at {}. `ackee doctor` gives the command that \
             sets it up",
            sdk.root.display()
        ),
        Some(None) => "NVIDIA's DLSS SDK was not found on this computer either".to_owned(),
    };
    ui.add(egui::Label::new(RichText::new(text).size(11.0).color(theme::TEXT_TERTIARY)).wrap());
}

/// One line per path, "yes" or "no" in colour, and what was found or why not beneath it in
/// small print that wraps -- the reasons are sentences (an adapter's name, a directory that
/// was searched), and a grid would have clipped them at the panel's edge.
fn machine_ui(ui: &mut egui::Ui, machine: &MachineUpscalers, frame_generation: Option<&str>) {
    let row = |ui: &mut egui::Ui, name: &str, answer: Result<&str, &str>, tip: &str| {
        ui.horizontal(|ui| {
            ui.label(name).on_hover_text(tip);
            let (word, colour) = match answer {
                Ok(_) => ("yes", theme::OK),
                Err(_) => ("no", theme::TEXT_TERTIARY),
            };
            ui.label(RichText::new(word).strong().color(colour));
        });
        let (Ok(detail) | Err(detail)) = answer;
        ui.add(
            egui::Label::new(RichText::new(detail).size(11.0).color(theme::TEXT_TERTIARY)).wrap(),
        );
    };
    row(
        ui,
        "AMD FSR",
        Ok(machine.fsr),
        "Runs everywhere: the portable FSR 3.1 on any Full-tier GPU, TAA with FSR 1's spatial \
         upscale below it",
    );
    row(
        ui,
        "NVIDIA DLSS",
        machine.dlss.as_deref().map_err(String::as_str),
        "Runs in the windowed player only: the editor never loads NGX, and its viewport draws \
         DLSS with FSR. Where the player cannot run it, it draws with FSR too",
    );
    if machine.dlss_needs_files {
        dlss_sdk_ui(ui);
    }
    row(
        ui,
        "Ray Reconstruction",
        machine
            .ray_reconstruction
            .as_deref()
            .map_err(String::as_str),
        "DLSS denoising the traced reflections in the same pass it upscales, in the player; \
         the engine's denoiser everywhere else",
    );
    row(
        ui,
        "Frame generation",
        machine.frame_generation.as_deref().map_err(String::as_str),
        "A frame generated between each two drawn ones, in the windowed player only: the \
         editor, headless runs, replays, screenshots and parity never see one",
    );
    if let Some(setting) = frame_generation {
        ui.add(
            egui::Label::new(
                RichText::new(format!("Player only, {setting}"))
                    .size(11.0)
                    .color(theme::TEXT_TERTIARY),
            )
            .wrap(),
        );
    }
    row(
        ui,
        "Dynamic resolution",
        machine
            .dynamic_resolution
            .as_deref()
            .map_err(String::as_str),
        "The render scale moved to hold a GPU frame budget, in the windowed player outside a \
         replay: the editor, headless runs, replays, screenshots and parity keep the fixed \
         scale. Set in Project Settings",
    );
}

/// What the renderer is drawing with now, read back from it every frame.
#[derive(Debug, Clone, PartialEq)]
struct LiveUpscaling {
    /// What draws the frame: an upscaler's name, or the anti-aliasing without one.
    drawing: String,
    render: (u32, u32),
    output: (u32, u32),
    mip_bias: f32,
    jitter_phases: u32,
    ray_reconstruction: bool,
}

fn live_upscaling(renderer: &Renderer) -> LiveUpscaling {
    let mode = renderer.post_settings().anti_aliasing;
    let drawing = match renderer.active_upscaler() {
        Some("fsr3") => "FSR 3.1".to_owned(),
        Some("dlss") => "NVIDIA DLSS".to_owned(),
        Some("bilinear") => "a bilinear stretch (the upscaler failed; see the log)".to_owned(),
        Some(other) => other.to_owned(),
        None if renderer.spatial_upscaling() => "TAA, then FSR 1".to_owned(),
        // An upscaler asked for but not made yet, before its first frame.
        None if renderer.upscaling() => format!("{mode:?}, starting"),
        None => match mode {
            AntiAliasing::None => "no anti-aliasing".to_owned(),
            AntiAliasing::Fxaa => "FXAA".to_owned(),
            other => format!("{other:?}"),
        },
    };
    LiveUpscaling {
        drawing,
        render: renderer.render_size(),
        output: renderer.size(),
        mip_bias: renderer.texture_mip_bias(),
        jitter_phases: renderer.jitter_phases(),
        ray_reconstruction: renderer.ray_reconstruction_active(),
    }
}

fn live_ui(ui: &mut egui::Ui, live: &LiveUpscaling) {
    egui::Grid::new("upscaling live")
        .num_columns(2)
        .show(ui, |ui| {
            let mut row = |name: &str, value: String, tip: &str| {
                ui.label(name).on_hover_text(tip);
                ui.label(
                    RichText::new(value)
                        .monospace()
                        .size(11.0)
                        .color(theme::TEXT_SECONDARY),
                );
                ui.end_row();
            };
            row(
                "Drawing with",
                live.drawing.clone(),
                "What drew the last frame",
            );
            let percent = live.render.0 as f32 / live.output.0.max(1) as f32 * 100.0;
            row(
                "Render size",
                format!("{} × {} ({percent:.0}%)", live.render.0, live.render.1),
                "The size the scene is drawn at",
            );
            row(
                "Output size",
                format!("{} × {}", live.output.0, live.output.1),
                "The viewport's size, which the upscaler reconstructs the scene at and the UI \
                 is drawn at",
            );
            row(
                "Mip bias",
                format!("{:+.2}", live.mip_bias),
                "log2(render / output): textures sampled as sharp as they would be at the \
                 output's size. Zero without an upscaler",
            );
            row(
                "Jitter phases",
                live.jitter_phases.to_string(),
                "The camera's sub-pixel jitter cycle: eight for TAA, more the further below \
                 the output an upscaler draws",
            );
            if live.ray_reconstruction {
                row(
                    "Ray Reconstruction",
                    "denoising the reflections".to_owned(),
                    "DLSS Ray Reconstruction drew the last frame",
                );
            }
        });
}

/// A heading between two grids inside a card.
fn sub_heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(
        RichText::new(text)
            .size(11.0)
            .color(theme::TEXT_TERTIARY)
            .strong(),
    );
}

/// `14.5` as `14:30`: a time of day in decimal hours is not a time anyone reads.
fn clock_label(hours: f32) -> String {
    let minutes = (hours.rem_euclid(24.0) * 60.0).round() as u32;
    format!("{:02}:{:02}", (minutes / 60) % 24, minutes % 60)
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
            frame_generation_row(ui, &mut window.frame_generation);
            low_latency_row(ui, &mut window.low_latency);
            dynamic_resolution_rows(ui, &mut window.dynamic_resolution);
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

/// `[window] frame_generation` in the Project Settings grid: where the windowed player starts.
fn frame_generation_row(ui: &mut egui::Ui, setting: &mut ackee_project::FrameGenerationSetting) {
    ui.label("Frame generation").on_hover_text(
        "How many frames are shown for each one drawn: the rest are generated, by FSR 3, or by \
         DLSS where DLSS draws. More than 2x is DLSS Multi Frame Generation, on a GeForce RTX 50 \
         series GPU; Dynamic changes the number to hold the display's refresh rate. A GPU that \
         cannot do what is asked shows the most it can. Only the windowed player generates \
         frames; the editor, headless runs, replays and screenshots never do. Adds a frame of \
         latency",
    );
    let label = |setting: ackee_project::FrameGenerationSetting| match setting {
        ackee_project::FrameGenerationSetting::Off => "Off",
        ackee_project::FrameGenerationSetting::Dynamic => "Dynamic",
        times => times.name(),
    };
    egui::ComboBox::from_id_salt("project frame generation")
        .selected_text(label(*setting))
        .show_ui(ui, |ui| {
            for choice in ackee_project::FrameGenerationSetting::ALL {
                ui.selectable_value(setting, choice, label(choice));
            }
        });
    ui.end_row();
}

/// The names a low latency setting goes by in the Project Settings grid: NVIDIA's own for the
/// modes of Reflex, which is what the setting runs.
fn low_latency_label(setting: ackee_project::LowLatencySetting) -> &'static str {
    match setting {
        ackee_project::LowLatencySetting::Off => "Off",
        ackee_project::LowLatencySetting::On => "On",
        ackee_project::LowLatencySetting::Boost => "On + Boost",
    }
}

/// `[window] low_latency` in the Project Settings grid: where the windowed player starts.
fn low_latency_row(ui: &mut egui::Ui, setting: &mut ackee_project::LowLatencySetting) {
    use ackee_project::LowLatencySetting::{Boost, Off, On};
    ui.label("NVIDIA Reflex Low Latency").on_hover_text(
        "The GPU driver starts each frame just in time for the GPU, so input waits in no queue: \
         NVIDIA Reflex, on an NVIDIA GPU with Vulkan or Direct3D 12. On + Boost also keeps the \
         GPU's clocks up while it waits for the CPU. Only the windowed player has it, outside a \
         replay; on any other GPU the setting does nothing. A game's own options can change it \
         while it runs (`low_latency` by name)",
    );
    egui::ComboBox::from_id_salt("project low latency")
        .selected_text(low_latency_label(*setting))
        .show_ui(ui, |ui| {
            for choice in [Off, On, Boost] {
                ui.selectable_value(setting, choice, low_latency_label(choice));
            }
        });
    ui.end_row();
}

/// `[window] dynamic_resolution` in the Project Settings grid: a checkbox, and the budget and
/// bounds beneath it while it is on. The bounds keep `min` at most `max` as either is dragged.
fn dynamic_resolution_rows(
    ui: &mut egui::Ui,
    setting: &mut ackee_project::DynamicResolutionSetting,
) {
    ui.label("Dynamic resolution").on_hover_text(
        "Move the render scale between the bounds to hold the GPU frame budget, with the \
         output size fixed (an upscaler reconstructs it, or the frame is stretched). Only the \
         windowed player does, outside a replay; the editor, headless runs, replays, \
         screenshots and parity keep the fixed scale",
    );
    ui.checkbox(&mut setting.enabled, "");
    ui.end_row();
    if !setting.enabled {
        return;
    }
    ui.label("  GPU budget").on_hover_text(
        "The GPU time a frame may take, in milliseconds: 16.6 holds 60 frames a second, 8.3 \
         holds 120",
    );
    ui.add(
        egui::DragValue::new(&mut setting.budget_ms)
            .range(1.0..=1000.0)
            .speed(0.1)
            .suffix(" ms"),
    );
    ui.end_row();
    ui.label("  Render scale").on_hover_text(
        "The lowest and highest render scale (render size over the window's); the player \
         starts at the highest and returns to it when the load goes",
    );
    ui.horizontal(|ui| {
        let min = ui.add(
            egui::DragValue::new(&mut setting.min)
                .range(0.25..=2.0)
                .speed(0.01)
                .max_decimals(2),
        );
        ui.label("to");
        let max = ui.add(
            egui::DragValue::new(&mut setting.max)
                .range(0.25..=2.0)
                .speed(0.01)
                .max_decimals(2),
        );
        if min.changed() {
            setting.max = setting.max.max(setting.min);
        }
        if max.changed() {
            setting.min = setting.min.min(setting.max);
        }
    });
    ui.end_row();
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
