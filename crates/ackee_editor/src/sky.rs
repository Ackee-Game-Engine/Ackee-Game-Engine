//! Skies in the editor's panels (Phase 50e and 50g): the Sky card, which edits the scene's sky
//! asset with a 360° view of it and the viewport following live; the sky presets with their
//! thumbnails; and the 360° view the Library opens an HDRI in.

use std::collections::HashMap;

use ackee_editor_core::Editor;
use ackee_editor_core::sky_tools::{self, SkyDraft};
use ackee_engine::asset::sky::{CookedSky, GroundShape, SkyExposure, SkyGround, SunMode};
use egui::{RichText, Sense};

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets;

/// A turnable view into a sky: where it looks and the texture it was last drawn to.
#[derive(Default)]
pub struct Panorama {
    pub yaw: f32,
    pub pitch: f32,
    pub ev: f32,
    texture: Option<egui::TextureHandle>,
    /// What the texture shows, so it is drawn again only when that changes.
    drawn: Option<(f32, f32, f32, u64)>,
}

impl Panorama {
    /// Draws `sky` as the user turns it: dragging looks round, and the view is drawn again on
    /// the CPU only when it moved or the sky (`generation`) changed.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        sky: &CookedSky,
        generation: u64,
        size: egui::Vec2,
    ) {
        let key = (self.yaw, self.pitch, self.ev, generation);
        if self.drawn != Some(key) || self.texture.is_none() {
            let picture = sky_tools::panorama(
                sky,
                self.yaw,
                self.pitch,
                75.0,
                (size.x.max(16.0) as u32, size.y.max(9.0) as u32),
                self.ev,
            );
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [picture.width as usize, picture.height as usize],
                &picture.rgba8,
            );
            match &mut self.texture {
                Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                None => {
                    self.texture = Some(ui.ctx().load_texture(
                        format!("sky view {id}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
            self.drawn = Some(key);
        }
        let Some(texture) = &self.texture else {
            return;
        };
        let response = ui
            .add(egui::Image::new((texture.id(), size)).sense(Sense::drag()))
            .on_hover_text("Drag to look round the sky");
        if response.dragged() {
            let delta = response.drag_delta();
            self.yaw = (self.yaw - delta.x * 0.3).rem_euclid(360.0);
            self.pitch = (self.pitch + delta.y * 0.3).clamp(-89.0, 89.0);
            ui.ctx().request_repaint();
        }
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Exposure")
                    .size(11.0)
                    .color(theme::TEXT_TERTIARY),
            );
            ui.add(
                egui::DragValue::new(&mut self.ev)
                    .speed(0.05)
                    .range(-12.0..=12.0)
                    .suffix(" EV"),
            );
            ui.label(
                RichText::new(format!("{:.0}° {:.0}°", self.yaw, self.pitch))
                    .size(11.0)
                    .color(theme::TEXT_TERTIARY),
            );
        });
    }
}

/// The Sky card's state: the scene's sky asset open as a draft, its quick cook, and the view
/// into it.
#[derive(Default)]
pub struct SkyPanel {
    draft: Option<SkyDraft>,
    preview: Option<CookedSky>,
    /// Counts the previews made, so the view knows when to draw again.
    generation: u64,
    view: Panorama,
    error: Option<String>,
    /// The presets' thumbnails, by name.
    thumbnails: HashMap<String, egui::TextureHandle>,
}

impl std::fmt::Debug for SkyPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SkyPanel")
            .field("draft", &self.draft)
            .finish_non_exhaustive()
    }
}

impl SkyPanel {
    /// Cooks the draft small again and shows it in the viewport and the card.
    fn refresh(&mut self, editor: &mut Editor) {
        let Some(draft) = &self.draft else {
            return;
        };
        match editor.preview_sky_draft(draft) {
            Ok(cooked) => {
                self.preview = Some(cooked);
                self.generation += 1;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

const BACKDROP_SIZES: [u32; 5] = [256, 512, 1024, 2048, 4096];

/// The Sky card (Phase 50g): the scene's `*.sky.ron`, edited with a 360° view and the
/// viewport following each change, saved as one undo step.
pub fn sky_card(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let skybox = editor.environment().skybox;
    let Some(path) = skybox.filter(|s| s.ends_with(".sky.ron")) else {
        state.sky.draft = None;
        state.sky.preview = None;
        return;
    };
    let panel = &mut state.sky;
    if panel.draft.as_ref().is_none_or(|d| d.path != path) {
        match editor.open_sky_draft(&path) {
            Ok(draft) => {
                panel.draft = Some(draft);
                panel.refresh(editor);
            }
            Err(error) => {
                panel.draft = None;
                panel.error = Some(error);
            }
        }
    }
    let editing = editor.is_editing();
    let mut changed = false;
    let mut save = false;
    let mut revert = false;
    widgets::card(
        ui,
        "scene sky asset",
        Icon::Sun,
        theme::ACCENT,
        "Sky",
        panel
            .draft
            .as_ref()
            .filter(|d| d.dirty())
            .map(|_| ("unsaved", theme::WARNING)),
        |_| {},
        |ui| {
            ui.label(
                RichText::new(&path)
                    .monospace()
                    .size(10.5)
                    .color(theme::TEXT_TERTIARY),
            );
            if let Some(error) = &panel.error {
                ui.label(RichText::new(error).size(11.0).color(theme::ERROR));
            }
            if let Some(preview) = &panel.preview {
                let width = ui.available_width().min(420.0);
                panel.view.show(
                    ui,
                    "card",
                    preview,
                    panel.generation,
                    egui::vec2(width, width * 0.5),
                );
            }
            let Some(draft) = panel.draft.as_mut() else {
                return;
            };
            ui.add_enabled_ui(editing, |ui| {
                changed |= asset_fields(ui, &mut draft.asset);
                ui.horizontal(|ui| {
                    save = ui
                        .add_enabled(draft.dirty(), egui::Button::new("Save"))
                        .on_hover_text("Write the sky file, as one undo step")
                        .clicked();
                    revert = ui
                        .add_enabled(draft.dirty(), egui::Button::new("Revert"))
                        .clicked();
                    if let Some(sun) = draft.sun() {
                        ui.label(
                            RichText::new(format!("sun {:.1} klx", sun.illuminance))
                                .size(11.0)
                                .color(theme::TEXT_TERTIARY),
                        );
                    }
                });
            });
        },
    );
    if revert && let Some(draft) = panel.draft.as_mut() {
        draft.asset = draft.saved.clone();
        changed = true;
    }
    if changed
        && panel
            .draft
            .as_ref()
            .is_some_and(|d| d.asset.check().is_ok())
    {
        panel.refresh(editor);
    }
    if save && let Some(draft) = panel.draft.as_mut() {
        let saved = editor.save_sky_draft(draft);
        if state.report(saved).is_some() {
            state.notify(format!("{path} saved"));
        }
    }
}

/// The asset's settings as rows; whether any changed.
fn asset_fields(ui: &mut egui::Ui, asset: &mut ackee_engine::asset::sky::SkyAsset) -> bool {
    let before = asset.clone();
    egui::Grid::new("sky asset").num_columns(2).show(ui, |ui| {
        ui.label("Rotation");
        ui.add(
            egui::DragValue::new(&mut asset.rotation)
                .speed(0.5)
                .suffix("°"),
        );
        ui.end_row();
        ui.label("Tint");
        ui.color_edit_button_rgb(&mut asset.tint);
        ui.end_row();
        ui.label("Saturation");
        ui.add(egui::Slider::new(&mut asset.saturation, 0.0..=2.0));
        ui.end_row();
        ui.label("Exposure");
        ui.horizontal(|ui| {
            let mut lux = matches!(asset.exposure, SkyExposure::Lux(_));
            if ui.selectable_label(!lux, "EV").clicked() {
                lux = false;
            }
            if ui.selectable_label(lux, "Lux").clicked() {
                lux = true;
            }
            asset.exposure = match (lux, asset.exposure) {
                (false, SkyExposure::Ev(ev)) => SkyExposure::Ev(ev),
                (false, SkyExposure::Lux(_)) => SkyExposure::Ev(0.0),
                (true, SkyExposure::Lux(value)) => SkyExposure::Lux(value),
                (true, SkyExposure::Ev(_)) => SkyExposure::Lux(sky_tools::DEFAULT_SKY_LUX),
            };
            match &mut asset.exposure {
                SkyExposure::Ev(ev) => {
                    ui.add(egui::DragValue::new(ev).speed(0.05).suffix(" EV"));
                }
                SkyExposure::Lux(value) => {
                    ui.add(
                        egui::DragValue::new(value)
                            .speed(100.0)
                            .range(1.0..=200_000.0)
                            .suffix(" lx"),
                    );
                }
            }
        });
        ui.end_row();
        ui.label("Backdrop");
        egui::ComboBox::from_id_salt("sky backdrop size")
            .selected_text(format!("{} a face", asset.backdrop_size))
            .show_ui(ui, |ui| {
                for size in BACKDROP_SIZES {
                    ui.selectable_value(&mut asset.backdrop_size, size, format!("{size}"));
                }
            });
        ui.end_row();
        ui.label("Sun");
        let mut mode = match asset.sun {
            SunMode::None => 0,
            SunMode::Extract => 1,
            SunMode::Manual { .. } => 2,
        };
        egui::ComboBox::from_id_salt("sky sun")
            .selected_text(["None", "From the image", "Given"][mode])
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut mode, 0, "None");
                ui.selectable_value(&mut mode, 1, "From the image");
                ui.selectable_value(&mut mode, 2, "Given");
            });
        asset.sun = match (mode, asset.sun) {
            (0, _) => SunMode::None,
            (1, _) => SunMode::Extract,
            (_, manual @ SunMode::Manual { .. }) => manual,
            _ => SunMode::Manual {
                direction: [0.3, 0.6, -0.7],
                color: [1.0, 0.95, 0.9],
                illuminance: 80_000.0,
            },
        };
        ui.end_row();
        if let SunMode::Manual {
            direction,
            color,
            illuminance,
        } = &mut asset.sun
        {
            ui.label("Sun direction");
            ui.horizontal(|ui| {
                for value in direction.iter_mut() {
                    ui.add(egui::DragValue::new(value).speed(0.01).range(-1.0..=1.0));
                }
            });
            ui.end_row();
            ui.label("Sun colour");
            ui.color_edit_button_rgb(color);
            ui.end_row();
            ui.label("Sun illuminance");
            ui.add(
                egui::DragValue::new(illuminance)
                    .speed(500.0)
                    .range(0.0..=200_000.0)
                    .suffix(" lx"),
            );
            ui.end_row();
        }
        ui.label("Ground").on_hover_text(
            "Project the image's ground under the scene, at the height it was taken from",
        );
        let mut grounded = asset.ground.is_some();
        ui.checkbox(&mut grounded, "Projected");
        ui.end_row();
        match (grounded, asset.ground.is_some()) {
            (true, false) => asset.ground = Some(SkyGround::default()),
            (false, true) => asset.ground = None,
            _ => {}
        }
        if let Some(ground) = &mut asset.ground {
            ui.label("Shape");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut ground.shape, GroundShape::Dome, "Dome");
                ui.selectable_value(&mut ground.shape, GroundShape::Cylinder, "Wall");
            });
            ui.end_row();
            ui.label("Radius");
            ui.add(
                egui::DragValue::new(&mut ground.radius)
                    .speed(1.0)
                    .range(2.0..=10_000.0)
                    .suffix(" m"),
            );
            ui.end_row();
            ui.label("Capture height");
            ui.add(
                egui::DragValue::new(&mut ground.capture_height)
                    .speed(0.05)
                    .range(0.05..=500.0)
                    .suffix(" m"),
            );
            ui.end_row();
            ui.label("Shadows");
            ui.add(egui::Slider::new(&mut ground.shadows, 0.0..=1.0));
            ui.end_row();
        }
    });
    *asset != before
}

/// The computed sky's presets as thumbnails (Phase 50e): a click sets the scene's sky and
/// clouds to one, one undo step.
pub fn preset_strip(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    use ackee_engine::scene::sky_presets::{BUILT_IN, built_in};
    ui.label(
        RichText::new("Sky presets")
            .size(11.5)
            .color(theme::TEXT_SECONDARY),
    );
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        for name in BUILT_IN {
            let texture = state
                .sky
                .thumbnails
                .entry(name.to_owned())
                .or_insert_with(|| {
                    let preset = built_in(name).expect("a built-in preset");
                    let picture = sky_tools::preset_thumbnail(&preset, (96, 54));
                    ui.ctx().load_texture(
                        format!("sky preset {name}"),
                        egui::ColorImage::from_rgba_unmultiplied(
                            [picture.width as usize, picture.height as usize],
                            &picture.rgba8,
                        ),
                        egui::TextureOptions::LINEAR,
                    )
                });
            ui.vertical(|ui| {
                let response = ui
                    .add(
                        egui::Image::new((texture.id(), egui::vec2(96.0, 54.0)))
                            .corner_radius(4.0)
                            .sense(Sense::click()),
                    )
                    .on_hover_text(format!(
                        "Set the computed sky to {}",
                        name.replace('_', " ")
                    ));
                if response.clicked() {
                    chosen = Some(name);
                }
                ui.label(
                    RichText::new(name.replace('_', " "))
                        .size(10.5)
                        .color(theme::TEXT_TERTIARY),
                );
            });
        }
    });
    if let Some(name) = chosen {
        state.report(editor.apply_sky_preset(name));
    }
}
