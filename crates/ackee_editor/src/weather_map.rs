//! The weather map's sections in the inspector (Phase 53h): weather volumes, storm cells and
//! wind motors, each edited in the scene description like any other section, with a top-down
//! picture of the weather the volume makes around it. The viewport draws all three
//! (`ackee_editor_core::gizmos`).

use ackee_engine::scene::format::PrecipitationKindDesc;
use ackee_engine::scene::weather_map::{
    CloudTypeDesc, StormCellDesc, WeatherOverrideDesc, WeatherVolumeDesc, WeatherVolumeShapeDesc,
    WindMotorDesc, WindMotorKindDesc,
};
use egui::{Color32, Ui};

fn drag(ui: &mut Ui, label: &str, value: &mut f32, speed: f32) {
    ui.label(label);
    ui.add(egui::DragValue::new(value).speed(speed).max_decimals(2));
    ui.end_row();
}

/// One optional override: a checkbox and, when on, its value.
fn maybe(ui: &mut Ui, label: &str, value: &mut Option<f32>, default: f32, speed: f32) {
    let mut on = value.is_some();
    ui.checkbox(&mut on, label);
    match (on, value.as_mut()) {
        (true, Some(v)) => {
            ui.add(egui::DragValue::new(v).speed(speed).max_decimals(2));
        }
        (true, None) => *value = Some(default),
        (false, _) => *value = None,
    }
    ui.end_row();
}

const KINDS: [(PrecipitationKindDesc, &str); 7] = [
    (PrecipitationKindDesc::Auto, "By temperature"),
    (PrecipitationKindDesc::Rain, "Rain"),
    (PrecipitationKindDesc::Snow, "Snow"),
    (PrecipitationKindDesc::Sleet, "Sleet"),
    (PrecipitationKindDesc::Hail, "Hail"),
    (PrecipitationKindDesc::Dust, "Dust"),
    (PrecipitationKindDesc::Ash, "Ash"),
];

fn overrides_ui(ui: &mut Ui, o: &mut WeatherOverrideDesc) {
    egui::Grid::new("weather overrides")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            maybe(ui, "Temperature (°C)", &mut o.temperature, 0.0, 0.25);
            maybe(ui, "Precipitation", &mut o.precipitation, 0.5, 0.01);
            maybe(ui, "Cloud cover", &mut o.cloud_cover, 0.5, 0.01);
            maybe(ui, "Humidity", &mut o.humidity, 0.6, 0.01);
            maybe(ui, "Wind speed (m/s)", &mut o.wind_speed, 5.0, 0.1);
            maybe(ui, "Wind direction (°)", &mut o.wind_direction, 0.0, 1.0);
            maybe(ui, "Fog density", &mut o.fog_density, 0.01, 0.001);
            let mut kind = o.kind.is_some();
            ui.checkbox(&mut kind, "What falls");
            if kind {
                let current = o.kind.unwrap_or(PrecipitationKindDesc::Auto);
                let name = KINDS
                    .iter()
                    .find(|(k, _)| *k == current)
                    .map_or("?", |(_, n)| n);
                egui::ComboBox::from_id_salt("weather kind")
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for (k, n) in KINDS {
                            if ui.selectable_label(current == k, n).clicked() {
                                o.kind = Some(k);
                            }
                        }
                    });
                o.kind.get_or_insert(current);
            } else {
                o.kind = None;
            }
            ui.end_row();
            let mut clouds = o.cloud_type.is_some();
            ui.checkbox(&mut clouds, "Cloud type");
            if clouds {
                let current = o.cloud_type.unwrap_or_default();
                egui::ComboBox::from_id_salt("weather cloud type")
                    .selected_text(format!("{current:?}"))
                    .show_ui(ui, |ui| {
                        for t in [
                            CloudTypeDesc::Stratus,
                            CloudTypeDesc::Cumulus,
                            CloudTypeDesc::Cumulonimbus,
                        ] {
                            if ui
                                .selectable_label(current == t, format!("{t:?}"))
                                .clicked()
                            {
                                o.cloud_type = Some(t);
                            }
                        }
                    });
                o.cloud_type.get_or_insert(current);
            } else {
                o.cloud_type = None;
            }
            ui.end_row();
        });
}

/// A top-down picture of a volume's weight over the ground round it: full inside, fading over
/// its falloff, in the colour of what it does (blue colder, grey wetter).
fn preview(ui: &mut Ui, volume: &WeatherVolumeDesc) {
    let reach = match volume.shape {
        WeatherVolumeShapeDesc::Box { half_extents } => half_extents[0].max(half_extents[2]),
        WeatherVolumeShapeDesc::Sphere { radius } => radius,
    } + volume.falloff.max(0.0);
    let size = ui.available_width().min(180.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, Color32::from_gray(24));
    let tint = match (volume.weather.temperature, volume.weather.precipitation) {
        (Some(t), _) if t < 0.0 => Color32::from_rgb(120, 170, 255),
        (_, Some(p)) if p > 0.2 => Color32::from_rgb(150, 160, 175),
        (Some(_), _) => Color32::from_rgb(255, 170, 110),
        _ => Color32::from_rgb(170, 140, 255),
    };
    let cells = 24;
    let cell = size / cells as f32;
    for j in 0..cells {
        for i in 0..cells {
            let x = (i as f32 + 0.5) / cells as f32 * 2.4 - 1.2;
            let z = (j as f32 + 0.5) / cells as f32 * 2.4 - 1.2;
            let p = ackee_engine::core::math::Vec3::new(x * reach, 0.0, z * reach);
            let placed = ackee_engine::weather_map::PlacedVolume {
                desc: volume.clone(),
                center: ackee_engine::core::math::Vec3::ZERO,
                rotation: Default::default(),
                order: 0,
            };
            let w = placed.weight(p);
            if w > 0.0 {
                let min = rect.min + egui::vec2(i as f32 * cell, j as f32 * cell);
                painter.rect_filled(
                    egui::Rect::from_min_size(min, egui::vec2(cell, cell)),
                    0.0,
                    tint.gamma_multiply(w),
                );
            }
        }
    }
}

/// A `weather_volume` section.
pub fn volume_ui(ui: &mut Ui, volume: &mut WeatherVolumeDesc) {
    ui.horizontal(|ui| {
        let sphere = matches!(volume.shape, WeatherVolumeShapeDesc::Sphere { .. });
        if ui.selectable_label(!sphere, "Box").clicked() && sphere {
            volume.shape = WeatherVolumeShapeDesc::default();
        }
        if ui.selectable_label(sphere, "Sphere").clicked() && !sphere {
            volume.shape = WeatherVolumeShapeDesc::Sphere { radius: 100.0 };
        }
    });
    egui::Grid::new("weather volume")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            match &mut volume.shape {
                WeatherVolumeShapeDesc::Box { half_extents } => {
                    ui.label("Half extents (m)");
                    ui.horizontal(|ui| {
                        for (v, axis) in half_extents.iter_mut().zip(["X", "Y", "Z"]) {
                            ui.add(
                                egui::DragValue::new(v)
                                    .speed(1.0)
                                    .prefix(format!("{axis} ")),
                            );
                        }
                    });
                    ui.end_row();
                }
                WeatherVolumeShapeDesc::Sphere { radius } => drag(ui, "Radius (m)", radius, 1.0),
            }
            drag(ui, "Falloff (m)", &mut volume.falloff, 1.0);
            ui.label("Priority");
            ui.add(egui::DragValue::new(&mut volume.priority));
            ui.end_row();
        });
    overrides_ui(ui, &mut volume.weather);
    preview(ui, volume);
}

/// A `storm_cell` section.
pub fn storm_ui(ui: &mut Ui, cell: &mut StormCellDesc) {
    egui::Grid::new("storm cell")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            drag(ui, "Radius (m)", &mut cell.radius, 5.0);
            drag(ui, "Rain at its heart", &mut cell.precipitation, 0.01);
            drag(ui, "Strikes a minute", &mut cell.lightning_rate, 0.1);
            drag(ui, "Extra wind (m/s)", &mut cell.wind, 0.1);
            drag(ui, "Builds over (s)", &mut cell.grow, 1.0);
            drag(ui, "Holds for (s)", &mut cell.hold, 1.0);
            drag(ui, "Dies over (s)", &mut cell.decay, 1.0);
            drag(ui, "Drift (× wind)", &mut cell.drift, 0.05);
            drag(ui, "Chill (°C)", &mut cell.chill, 0.1);
        });
    // The life of it, as a curve.
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, Color32::from_gray(24));
    let life = cell.lifetime().max(1.0);
    let points: Vec<egui::Pos2> = (0..=60)
        .map(|i| {
            let t = i as f32 / 60.0;
            egui::pos2(
                rect.left() + rect.width() * t,
                rect.bottom() - rect.height() * cell.strength(t * life),
            )
        })
        .collect();
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(1.5, Color32::from_rgb(150, 160, 200)),
    ));
}

/// A `wind_motor` section.
pub fn motor_ui(ui: &mut Ui, motor: &mut WindMotorDesc) {
    ui.horizontal(|ui| {
        for (kind, name) in [
            (WindMotorKindDesc::Directional, "Directional"),
            (WindMotorKindDesc::Omni, "Omni"),
            (WindMotorKindDesc::Vortex { pull: 1.0 }, "Vortex"),
        ] {
            let same = std::mem::discriminant(&kind) == std::mem::discriminant(&motor.kind);
            if ui.selectable_label(same, name).clicked() && !same {
                motor.kind = kind;
            }
        }
    });
    egui::Grid::new("wind motor")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            drag(ui, "Strength (m/s)", &mut motor.strength, 0.1);
            drag(ui, "Radius (m)", &mut motor.radius, 0.5);
            drag(ui, "Falloff (m)", &mut motor.falloff, 0.1);
            if let WindMotorKindDesc::Vortex { pull } = &mut motor.kind {
                drag(ui, "Pull (m/s)", pull, 0.1);
            }
        });
}
