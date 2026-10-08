//! The Place Actors panel: every preset by category, with a search and the ones placed
//! lately at the top. Click one to put it in front of the camera, or drag it into the scene
//! view to put it on the surface under the cursor.

use ackee_editor_core::{Editor, Preset, PresetCategory};
use ackee_engine::core::math::Vec3;
use egui::{Align2, FontId, Rect, Sense, Vec2};

use crate::app::UiState;
use crate::icons::{self, Icon};
use crate::theme;
use crate::widgets;

/// A preset dragged from the panel.
#[derive(Debug, Clone, Copy)]
pub struct PresetPayload(pub Preset);

/// How many presets "Recently Placed" keeps.
const RECENT: usize = 6;

/// The icon a preset wears in the panel.
pub fn preset_icon(preset: Preset) -> Icon {
    match preset {
        Preset::Empty => Icon::Empty,
        Preset::Cube | Preset::PhysicsCube | Preset::Plane => Icon::Cube,
        Preset::Sphere => Icon::Sphere,
        Preset::Capsule => Icon::Capsule,
        Preset::DirectionalLight
        | Preset::PointLight
        | Preset::SpotLight
        | Preset::RectLight
        | Preset::DiscLight => Icon::Sun,
        Preset::Camera | Preset::Camera2d => Icon::Camera,
        Preset::Sprite | Preset::Decal => Icon::Image,
        Preset::Particles => Icon::Particles,
        Preset::SkyAtmosphere | Preset::FogVolume => Icon::Cloud,
        Preset::WindZone => Icon::Wind,
        Preset::ReverbZone => Icon::Sound,
        Preset::StreamingVolume => Icon::Grid,
        Preset::Room | Preset::Portal => Icon::Grid,
        Preset::RenderVolume
        | Preset::LightProbes
        | Preset::ReflectionProbe
        | Preset::TriggerBox
        | Preset::TriggerSphere
        | Preset::BlockingVolume => Icon::Box,
    }
}

/// Whether a preset keeps the transform it was made with wherever it is placed: the sun, the
/// sky and the fog are about the whole scene.
fn keeps_its_place(preset: Preset) -> bool {
    matches!(
        preset,
        Preset::DirectionalLight | Preset::SkyAtmosphere | Preset::FogVolume | Preset::WindZone
    )
}

/// Creates a preset at `point` (its own offset, such as a light's height, on top), or where it
/// always goes, and remembers it as recently placed.
pub fn create_at(editor: &mut Editor, state: &mut UiState, preset: Preset, point: Vec3) {
    let mut desc = preset.entity();
    if !keeps_its_place(preset) {
        let offset = Vec3::from(desc.transform.translation);
        desc.transform.translation = (point + offset).to_array();
    }
    let result = editor.create(desc, &format!("Create {}", preset.label()));
    if state.report(result).is_some() {
        state.recent_presets.retain(|&p| p != preset);
        state.recent_presets.insert(0, preset);
        state.recent_presets.truncate(RECENT);
    }
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    let width = ui.available_width();
    widgets::filter_field(ui, &mut state.place_search, "Search presets", width);
    ui.add_space(4.0);
    let query = state.place_search.trim().to_lowercase();
    let matches = |preset: &Preset| {
        query.is_empty()
            || preset.label().to_lowercase().contains(&query)
            || preset.category().label().to_lowercase().contains(&query)
    };
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.add_enabled_ui(editing, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let recent: Vec<Preset> = state
                    .recent_presets
                    .iter()
                    .copied()
                    .filter(|p| matches(p))
                    .collect();
                if query.is_empty() && !recent.is_empty() {
                    heading(ui, "Recently Placed");
                    for preset in recent {
                        if row(ui, preset) {
                            chosen = Some(preset);
                        }
                    }
                }
                let mut any = false;
                for category in PresetCategory::ALL {
                    let presets: Vec<Preset> = Preset::ALL
                        .into_iter()
                        .filter(|p| p.category() == category && matches(p))
                        .collect();
                    if presets.is_empty() {
                        continue;
                    }
                    any = true;
                    heading(ui, category.label());
                    for preset in presets {
                        if row(ui, preset) {
                            chosen = Some(preset);
                        }
                    }
                }
                if !any {
                    widgets::empty_state(
                        ui,
                        Icon::Search,
                        "Nothing by that name",
                        "Prefabs and models are in the Content panel.",
                    );
                }
            });
            if !editing {
                ui.label(
                    egui::RichText::new("Stop play mode to place entities")
                        .size(11.5)
                        .color(theme::TEXT_TERTIARY),
                );
            }
        });
    if let Some(preset) = chosen {
        let point = editor.placement_point();
        create_at(editor, state, preset, point);
    }
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(
        egui::RichText::new(text.to_uppercase())
            .size(10.5)
            .color(theme::TEXT_TERTIARY),
    );
}

/// One preset: its icon and name, clickable and draggable. Returns whether it was clicked.
fn row(ui: &mut egui::Ui, preset: Preset) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), theme::ROW + 4.0),
        Sense::click_and_drag(),
    );
    if response.hovered() || response.dragged() {
        ui.painter().rect_filled(rect, theme::RADIUS, theme::HOVER);
    }
    let tile = Rect::from_center_size(
        egui::pos2(rect.left() + 14.0, rect.center().y),
        Vec2::splat(22.0),
    );
    ui.painter().rect_filled(tile, 5.0, theme::RAISED);
    icons::paint(
        ui.painter(),
        tile.shrink(4.0),
        preset_icon(preset),
        crate::hierarchy::kind_icon(kind_of(preset)).1,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 32.0, rect.center().y),
        Align2::LEFT_CENTER,
        preset.label(),
        FontId::proportional(12.5),
        theme::TEXT,
    );
    let response = response.on_hover_text(format!(
        "{}\nClick to place in front of the camera, or drag into the scene view",
        preset.description()
    ));
    response.dnd_set_drag_payload(PresetPayload(preset));
    response.clicked()
}

/// The hierarchy kind a preset makes, for its icon's color.
fn kind_of(preset: Preset) -> ackee_editor_core::EntityKind {
    use ackee_editor_core::EntityKind;
    match preset.category() {
        PresetCategory::Lights => EntityKind::Light,
        PresetCategory::Cameras => EntityKind::Camera,
        PresetCategory::Physics => EntityKind::Physics,
        PresetCategory::TwoD => EntityKind::Sprite,
        PresetCategory::VisualEffects if preset == Preset::Particles => EntityKind::Particles,
        PresetCategory::Volumes => EntityKind::Physics,
        PresetCategory::Basic if preset == Preset::Empty => EntityKind::Empty,
        _ => EntityKind::Mesh,
    }
}
