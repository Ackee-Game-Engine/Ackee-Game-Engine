//! The water body inspector (Phase 52h): the preset library, the body's level and depth, its
//! outline's points, its waves with a preview of them, and the colours it absorbs and
//! scatters. Every change rewrites the body's `*.water.ron` as one undo step per drag; the
//! viewport draws the outline and its points (`ackee_editor_core::water::water_lines`).
//!
//! In the viewport the outline's points are handles: press on one and drag it over the water's
//! level. With the flow brush on (Phase 52b), dragging over the water paints the way the
//! stroke goes into the body's flow map; Shift erases. Each drag is one undo step.

use ackee_editor_core::water::FlowBrush;
use ackee_editor_core::{Editor, PlayState};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use ackee_engine::water_core::presets::{PRESETS, preset};
use ackee_engine::water_core::{Shape, WaterBody, WaveSettings, Waves};
use egui::{Color32, Rect, Stroke, Ui};

use crate::app::UiState;
use crate::theme;
use crate::viewport::{project_segment, to_screen, viewport_ray};

/// What a press over a selected body of water does in the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WaterMode {
    /// Drags the outline's handles.
    #[default]
    Handles,
    /// Paints flow with the brush.
    PaintFlow,
}

/// The viewport's water tools.
#[derive(Debug, Clone, Default)]
pub struct WaterTool {
    pub mode: WaterMode,
    pub brush: FlowBrush,
    /// The handle being dragged.
    dragging: Option<usize>,
    /// Where the stroke's last dab landed, in the world.
    last: Option<Vec3>,
}

/// Pixels from a handle the pointer takes it at.
const HANDLE_REACH: f32 = 9.0;

/// The water tools in the viewport, while a body of water is selected and the scene is being
/// edited. Returns whether they have the pointer (so picking, the marquee and the gizmo don't).
pub fn viewport(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    painter: &egui::Painter,
    rect: Rect,
    hovered: bool,
) -> bool {
    let (down, pressed, alt, shift, pointer) = ui.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.primary_pressed(),
            i.modifiers.alt,
            i.modifiers.shift,
            i.pointer.hover_pos(),
        )
    });
    if !down {
        state.water.dragging = None;
        state.water.last = None;
    }
    if editor.state() != PlayState::Editing || state.navigation.is_some() {
        return false;
    }
    let Some(entity) = editor
        .selection()
        .filter(|&entity| editor.water_body(entity).is_some())
    else {
        return false;
    };
    match state.water.mode {
        WaterMode::Handles => {
            let handles = editor.water_handles(entity);
            let mut over = None;
            for (i, handle) in handles.iter().enumerate() {
                let Some(at) = to_screen(&editor.camera, rect, *handle) else {
                    continue;
                };
                let near = pointer.is_some_and(|p| p.distance(at) < HANDLE_REACH);
                if near && over.is_none() {
                    over = Some(i);
                }
                let lit = near || state.water.dragging == Some(i);
                painter.circle(
                    at,
                    if lit { 6.0 } else { 4.5 },
                    if lit {
                        Color32::from_rgb(200, 240, 255)
                    } else {
                        Color32::from_rgb(40, 110, 170)
                    },
                    Stroke::new(1.5, Color32::from_rgb(200, 240, 255)),
                );
            }
            if pressed && hovered && !alt {
                state.water.dragging = over;
            }
            match (state.water.dragging, pointer) {
                (Some(index), Some(pos)) if down => {
                    let ray = viewport_ray(&editor.camera, rect, pos);
                    let result = editor.drag_water_handle(entity, index, &ray);
                    state.report(result);
                    ui.ctx().request_repaint();
                    true
                }
                _ => hovered && over.is_some(),
            }
        }
        WaterMode::PaintFlow => {
            if !hovered && state.water.last.is_none() {
                return false;
            }
            let Some(pos) = pointer else {
                return true;
            };
            let ray = viewport_ray(&editor.camera, rect, pos);
            let Some(hit) = editor.water_surface_hit(entity, &ray) else {
                return true;
            };
            let brush = FlowBrush {
                erase: state.water.brush.erase || shift,
                ..state.water.brush
            };
            // The brush's ring on the water.
            let colour = if brush.erase {
                Color32::from_rgb(255, 150, 120)
            } else {
                Color32::from_rgb(120, 220, 255)
            };
            let ring = |k: u32| {
                let a = k as f32 / 32.0 * std::f32::consts::TAU;
                hit + Vec3::new(a.cos(), 0.0, a.sin()) * brush.radius
            };
            for k in 0..32 {
                if let Some((p, q)) = project_segment(&editor.camera, rect, ring(k), ring(k + 1)) {
                    painter.line_segment([p, q], Stroke::new(1.5, colour));
                }
            }
            if down && !alt {
                match state.water.last {
                    // A dab every quarter of the brush along the stroke, the way it went.
                    Some(from) if from.distance(hit) >= brush.radius * 0.25 => {
                        let result = editor.paint_water_flow(entity, from, hit, &brush);
                        state.report(result);
                        state.water.last = Some(hit);
                    }
                    Some(from) if brush.erase => {
                        let result = editor.paint_water_flow(entity, from, hit, &brush);
                        state.report(result);
                    }
                    Some(_) => {}
                    None => state.water.last = Some(hit),
                }
                ui.ctx().request_repaint();
            }
            true
        }
    }
}

/// The inspector's viewport-tool row: handles or the flow brush, and the brush's settings.
fn tools_ui(ui: &mut Ui, state: &mut UiState) {
    let tool = &mut state.water;
    ui.horizontal(|ui| {
        ui.label("Viewport");
        ui.selectable_value(&mut tool.mode, WaterMode::Handles, "Drag handles")
            .on_hover_text("Press on a point of the outline in the viewport and drag it");
        ui.selectable_value(&mut tool.mode, WaterMode::PaintFlow, "Paint flow")
            .on_hover_text(
                "Drag over the water to paint the way it flows; Shift (or Erase) wipes it back",
            );
    });
    if tool.mode == WaterMode::PaintFlow {
        egui::Grid::new("water flow brush")
            .num_columns(2)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                ui.label("Radius (m)");
                ui.add(egui::Slider::new(&mut tool.brush.radius, 0.5..=50.0).logarithmic(true));
                ui.end_row();
                ui.label("Flow (m/s)");
                ui.add(egui::Slider::new(&mut tool.brush.speed, 0.0..=8.0));
                ui.end_row();
                ui.label("Strength");
                ui.add(egui::Slider::new(&mut tool.brush.strength, 0.05..=1.0));
                ui.end_row();
                ui.label("Erase");
                ui.checkbox(&mut tool.brush.erase, "");
                ui.end_row();
            });
    }
}

/// The merge key a drag's changes share, so they make one undo step.
const MERGE: &str = "water inspector";

fn row(ui: &mut Ui, label: &str, value: &mut f32, speed: f32) {
    ui.label(label);
    ui.add(egui::DragValue::new(value).speed(speed).max_decimals(3));
    ui.end_row();
}

fn colour(ui: &mut Ui, label: &str, value: &mut [f32; 3]) {
    ui.label(label);
    ui.horizontal(|ui| {
        for (component, channel) in value.iter_mut().zip(["R", "G", "B"]) {
            ui.add(
                egui::DragValue::new(component)
                    .speed(0.002)
                    .range(0.0..=10.0)
                    .prefix(format!("{channel} "))
                    .max_decimals(3),
            );
        }
    });
    ui.end_row();
}

/// The points of the body's outline, each editable, with a row to add one and a button per
/// point to remove it.
fn points_ui(ui: &mut Ui, shape: &mut Shape) {
    match shape {
        Shape::Ocean => {
            ui.label(
                egui::RichText::new("An ocean has no outline: it reaches the horizon.")
                    .color(theme::TEXT_SECONDARY),
            );
        }
        Shape::Basin(_) => {
            ui.label(
                egui::RichText::new("The ground gives it its outline.")
                    .color(theme::TEXT_SECONDARY),
            );
        }
        Shape::Lake { shore } => {
            let mut remove = None;
            for (i, p) in shore.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("{i}"));
                    ui.add(egui::DragValue::new(&mut p[0]).speed(0.1).prefix("X "));
                    ui.add(egui::DragValue::new(&mut p[1]).speed(0.1).prefix("Z "));
                    if ui.small_button("✕").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove.filter(|_| shore.len() > 3) {
                shore.remove(i);
            }
            if ui.small_button("Add point").clicked()
                && let (Some(&last), Some(&first)) = (shore.last(), shore.first())
            {
                shore.push([(last[0] + first[0]) * 0.5, (last[1] + first[1]) * 0.5]);
            }
        }
        Shape::River { points, width } => {
            ui.horizontal(|ui| {
                ui.label("Width");
                ui.add(egui::DragValue::new(width).speed(0.1).range(0.5..=500.0));
            });
            let mut remove = None;
            for (i, p) in points.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("{i}"));
                    for (value, axis) in p.iter_mut().zip(["X", "Y", "Z"]) {
                        ui.add(
                            egui::DragValue::new(value)
                                .speed(0.1)
                                .prefix(format!("{axis} ")),
                        );
                    }
                    if ui.small_button("✕").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove.filter(|_| points.len() > 2) {
                points.remove(i);
            }
            if ui.small_button("Add point").clicked()
                && let Some(&last) = points.last()
            {
                points.push([last[0] + 10.0, last[1], last[2]]);
            }
        }
        Shape::Custom { min, max } => {
            for (label, p) in [("Min", min), ("Max", max)] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.add(egui::DragValue::new(&mut p[0]).speed(0.1).prefix("X "));
                    ui.add(egui::DragValue::new(&mut p[1]).speed(0.1).prefix("Z "));
                });
            }
        }
    }
}

fn waves_ui(ui: &mut Ui, waves: &mut Option<WaveSettings>) {
    let mut on = waves.is_some();
    if ui.checkbox(&mut on, "Waves").changed() {
        *waves = on.then(WaveSettings::default);
    }
    let Some(w) = waves else {
        return;
    };
    egui::Grid::new("water waves")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            row(ui, "Wind speed (m/s)", &mut w.wind_speed, 0.05);
            row(ui, "Fetch (m)", &mut w.fetch, 10.0);
            row(ui, "Direction (°)", &mut w.direction, 1.0);
            ui.label("Spread");
            ui.add(egui::Slider::new(&mut w.spread, 0.0..=1.0));
            ui.end_row();
            ui.label("Choppiness");
            ui.add(egui::Slider::new(&mut w.choppiness, 0.0..=1.0));
            ui.end_row();
            ui.label("Waves");
            ui.add(egui::DragValue::new(&mut w.count).range(1..=32));
            ui.end_row();
            ui.label("Seed");
            ui.add(egui::DragValue::new(&mut w.seed));
            ui.end_row();
            ui.label("Follow the weather");
            ui.checkbox(&mut w.follow_weather, "");
            ui.end_row();
        });
    w.wind_speed = w.wind_speed.max(0.0);
    w.fetch = w.fetch.max(1.0);
}

/// The waves' profile along their main direction over 100 metres, moving with the editor's
/// clock: the CPU surface gameplay reads, so what the preview shows is what floats.
fn preview(ui: &mut Ui, settings: &WaveSettings) {
    let waves = Waves::from_settings(settings);
    let time = ui.input(|i| i.time);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 70.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, Color32::from_rgb(14, 30, 46));
    let hs = waves.significant_height().max(0.05);
    let direction = settings.direction.to_radians();
    let (dx, dz) = (direction.cos(), direction.sin());
    let samples = 120;
    let points: Vec<egui::Pos2> = (0..=samples)
        .map(|i| {
            let s = i as f32 / samples as f32 * 100.0;
            let h = waves.height_at(dx * s, dz * s, time);
            egui::pos2(
                rect.left() + rect.width() * i as f32 / samples as f32,
                rect.center().y - h / (hs * 1.2) * rect.height() * 0.5,
            )
        })
        .collect();
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(1.5, Color32::from_rgb(120, 200, 255)),
    ));
    painter.text(
        rect.left_top() + egui::vec2(6.0, 4.0),
        egui::Align2::LEFT_TOP,
        format!(
            "Significant height {:.2} m · 100 m",
            waves.significant_height()
        ),
        egui::FontId::proportional(10.5),
        theme::TEXT_SECONDARY,
    );
    ui.ctx().request_repaint();
}

/// The inspector's Water section for an entity placing `body`.
pub fn water_ui(
    ui: &mut Ui,
    editor: &mut Editor,
    state: &mut UiState,
    entity: Entity,
    body: WaterBody,
) {
    let mut edited = body.clone();
    ui.horizontal(|ui| {
        ui.label("Preset");
        egui::ComboBox::from_id_salt("water preset")
            .selected_text("Apply…")
            .show_ui(ui, |ui| {
                for name in PRESETS {
                    if ui.selectable_label(false, name).clicked()
                        && let Some(p) = preset(name, edited.shape.clone())
                    {
                        // The preset's water, keeping where this body is and what it sounds like.
                        edited = WaterBody {
                            level: edited.level,
                            ambience: edited.ambience.clone(),
                            ..p
                        };
                    }
                }
            });
    });
    egui::Grid::new("water body")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            row(ui, "Level (m)", &mut edited.level, 0.05);
            row(ui, "Depth (m)", &mut edited.depth, 0.05);
            row(ui, "Shore (m)", &mut edited.shore, 0.05);
            if matches!(edited.shape, Shape::River { .. }) {
                row(ui, "Flow speed (m/s)", &mut edited.flow_speed, 0.05);
            }
            colour(ui, "Absorption /m", &mut edited.absorption);
            colour(ui, "Scattering /m", &mut edited.scattering);
            ui.label("Ambience");
            let mut path = edited.ambience.clone().unwrap_or_default();
            if ui
                .add(egui::TextEdit::singleline(&mut path).hint_text("sounds/surf.ogg"))
                .changed()
            {
                edited.ambience = (!path.is_empty()).then_some(path);
            }
            ui.end_row();
        });
    tools_ui(ui, state);
    if let Some((cells, cell)) = edited.flow_map.as_ref().map(|m| (m.cells.len(), m.cell)) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("Painted flow: {cells} cells of {cell} m"))
                    .color(theme::TEXT_SECONDARY),
            );
            if ui.small_button("Clear").clicked() {
                edited.flow_map = None;
            }
        });
    }
    egui::CollapsingHeader::new("Outline")
        .default_open(false)
        .show(ui, |ui| points_ui(ui, &mut edited.shape));
    waves_ui(ui, &mut edited.waves);
    if let Some(settings) = &edited.waves {
        preview(ui, settings);
    }
    edited.depth = edited.depth.max(0.0);
    edited.shore = edited.shore.max(0.0);
    if edited != body {
        let merge = ui.input(|i| i.pointer.any_down()).then(|| MERGE.to_owned());
        state.report(editor.set_water(entity, &edited, merge));
    }
}
