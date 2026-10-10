//! The Terrain panel: creating terrains, choosing a brush and its settings, and importing or
//! exporting heightmaps. The brush itself paints in the viewport ([`viewport`]).

mod brush;
pub mod generator;
pub mod stack;

use ackee_editor_core::Editor;
use ackee_editor_core::terrain::{Brush, BrushTool};
use egui::RichText;

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

pub use brush::viewport;

/// The panel's state.
#[derive(Debug, Clone)]
pub struct TerrainPanel {
    /// Brushes paint in the viewport (instead of picking and the transform gizmo).
    pub active: bool,
    pub brush: Brush,
    /// Strength per second of holding the brush down (raise, lower, smooth, flatten, noise,
    /// paint and grass).
    pub rate: f32,
    pub new_name: String,
    pub new_tiles: [u32; 2],
    pub new_world_size: f32,
    pub new_height_scale: f32,
    /// The heightmap file to import or export (in the asset directory, or absolute).
    pub heightmap: String,
    /// The kind and file of the next layer added to the stack.
    pub new_layer_kind: String,
    pub new_layer_file: String,
    /// The generator and scatter editors.
    pub generator: generator::GeneratorPanel,
}

impl Default for TerrainPanel {
    fn default() -> Self {
        Self {
            active: false,
            brush: Brush::default(),
            rate: 4.0,
            new_name: "terrain".into(),
            new_tiles: [2, 2],
            new_world_size: 512.0,
            new_height_scale: 100.0,
            heightmap: "terrain/heightmap.png".into(),
            new_layer_kind: "generator".into(),
            new_layer_file: String::new(),
            generator: Default::default(),
        }
    }
}

/// The sculpting tools, with their buttons' labels.
const SCULPT: [(BrushTool, &str); 6] = [
    (BrushTool::Raise, "Raise"),
    (BrushTool::Lower, "Lower"),
    (BrushTool::Smooth, "Smooth"),
    (BrushTool::Flatten, "Flatten"),
    (BrushTool::Noise, "Noise"),
    (BrushTool::Ramp, "Ramp"),
];

pub fn panel(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    let selected = editor
        .selection()
        .filter(|&entity| editor.terrain_desc(entity).is_some());
    if !editing {
        egui::Frame::new()
            .fill(theme::STOP.gamma_multiply(0.18))
            .corner_radius(theme::RADIUS)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("Terrain is locked while the game runs")
                        .size(11.5)
                        .color(theme::LIVE),
                );
            });
    }
    ui.add_enabled_ui(editing, |ui| {
        match selected {
            Some(entity) => edit_panel(ui, editor, state, entity),
            None => {
                widgets::empty_state(
                    ui,
                    Icon::Mountain,
                    "No terrain selected",
                    "Select one to sculpt, paint and plant it, or create one below.",
                );
                ui.add_space(8.0);
                state.terrain.active = false;
            }
        }
        create_panel(ui, editor, state);
    });
}

fn edit_panel(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    entity: ackee_engine::ecs::Entity,
) {
    let manifest = match editor.terrain_manifest(entity) {
        Ok(manifest) => manifest,
        Err(error) => {
            ui.colored_label(theme::ERROR, error);
            return;
        }
    };
    let panel = &mut state.terrain;
    let group = |ui: &mut egui::Ui, name: &str| {
        ui.add_space(2.0);
        ui.label(
            RichText::new(name.to_uppercase())
                .monospace()
                .size(9.5)
                .color(theme::TEXT_TERTIARY),
        );
    };
    widgets::card(
        ui,
        "terrain tools",
        Icon::Mountain,
        theme::TEXT_SECONDARY,
        "Tools",
        None,
        |_| {},
        |ui| {
            ui.checkbox(&mut panel.active, "Paint in the viewport");
            ui.label(
                RichText::new("Hold the left button over the terrain; edits save with the scene.")
                    .size(11.0)
                    .color(theme::TEXT_TERTIARY),
            );

            group(ui, "Sculpt");
            ui.horizontal_wrapped(|ui| {
                for (tool, label) in SCULPT {
                    if widgets::chip(ui, panel.brush.tool == tool, label).clicked() {
                        panel.brush.tool = tool;
                        panel.active = true;
                    }
                }
            });

            group(ui, "Paint");
            ui.horizontal_wrapped(|ui| {
                let painting = matches!(panel.brush.tool, BrushTool::Paint { .. });
                if widgets::chip(ui, painting, "Layer").clicked() {
                    panel.brush.tool = BrushTool::Paint { layer: 0 };
                    panel.active = true;
                }
                if let BrushTool::Paint { layer } = &mut panel.brush.tool {
                    egui::ComboBox::from_id_salt("terrain_paint_layer")
                        .selected_text(manifest.layers.get(*layer).map_or("?", |l| l.name.as_str()))
                        .show_ui(ui, |ui| {
                            for (index, terrain_layer) in manifest.layers.iter().enumerate() {
                                ui.selectable_value(layer, index, &terrain_layer.name);
                            }
                        });
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (tool, label) in [
                    (BrushTool::Hole, "Cut holes"),
                    (BrushTool::FillHole, "Fill holes"),
                ] {
                    if widgets::chip(ui, panel.brush.tool == tool, label).clicked() {
                        panel.brush.tool = tool;
                        panel.active = true;
                    }
                }
            });
            group(ui, "Foliage");
            ui.horizontal_wrapped(|ui| {
                for (tool, label) in [
                    (BrushTool::Grass, "Grass"),
                    (BrushTool::EraseGrass, "Erase grass"),
                ] {
                    if widgets::chip(ui, panel.brush.tool == tool, label).clicked() {
                        panel.brush.tool = tool;
                        panel.active = true;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                let planting = matches!(panel.brush.tool, BrushTool::Trees { .. });
                let has_trees = !manifest.trees.is_empty();
                if ui
                    .add_enabled(has_trees, egui::Button::selectable(planting, "Trees"))
                    .on_disabled_hover_text("The terrain's manifest lists no tree layers.")
                    .clicked()
                {
                    panel.brush.tool = BrushTool::Trees { layer: 0 };
                    panel.active = true;
                }
                if let BrushTool::Trees { layer } = &mut panel.brush.tool {
                    egui::ComboBox::from_id_salt("terrain_tree_layer")
                        .selected_text(
                            manifest
                                .trees
                                .get(usize::from(*layer))
                                .map_or("?", String::as_str),
                        )
                        .show_ui(ui, |ui| {
                            for (index, file) in manifest.trees.iter().enumerate().take(256) {
                                ui.selectable_value(layer, index as u8, file);
                            }
                        });
                }
                if widgets::chip(ui, panel.brush.tool == BrushTool::EraseTrees, "Erase trees")
                    .clicked()
                {
                    panel.brush.tool = BrushTool::EraseTrees;
                    panel.active = true;
                }
            });
        },
    );

    widgets::card(
        ui,
        "terrain brush",
        Icon::Sphere,
        theme::TEXT_SECONDARY,
        "Brush",
        None,
        |_| {},
        |ui| {
            egui::Grid::new("terrain_brush")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Radius");
                    ui.add(
                        egui::Slider::new(&mut panel.brush.radius, 0.5..=200.0)
                            .logarithmic(true)
                            .suffix(" m"),
                    );
                    ui.end_row();
                    ui.label("Strength");
                    ui.add(egui::Slider::new(&mut panel.brush.strength, 0.0..=1.0));
                    ui.end_row();
                    ui.label("Hardness");
                    ui.add(egui::Slider::new(&mut panel.brush.hardness, 0.0..=1.0));
                    ui.end_row();
                    match panel.brush.tool {
                        BrushTool::Noise => {
                            ui.label("Noise size");
                            ui.add(
                                egui::Slider::new(&mut panel.brush.noise_size, 1.0..=500.0)
                                    .logarithmic(true)
                                    .suffix(" m"),
                            );
                            ui.end_row();
                            ui.label("Seed");
                            ui.add(egui::DragValue::new(&mut panel.brush.seed));
                            ui.end_row();
                        }
                        BrushTool::Trees { .. } => {
                            ui.label("Spacing");
                            ui.add(
                                egui::Slider::new(&mut panel.brush.spacing, 1.0..=100.0)
                                    .suffix(" m"),
                            );
                            ui.end_row();
                            ui.label("Seed");
                            ui.add(egui::DragValue::new(&mut panel.brush.seed));
                            ui.end_row();
                        }
                        _ => {}
                    }
                });
        },
    );

    stack::card(ui, editor, state, entity);
    generator::generator_card(ui, editor, state, entity);
    generator::scatter_card(ui, editor, state, entity);
    let panel = &mut state.terrain;

    let mut import = false;
    let mut export = false;
    widgets::card(
        ui,
        "terrain heightmap",
        Icon::Image,
        theme::TEXT_SECONDARY,
        "Heightmap",
        None,
        |_| {},
        |ui| {
            ui.label(
                RichText::new(format!(
                    "{} × {} samples, 16-bit PNG or RAW (.raw, .r16)",
                    manifest.tiles.0 * 256 + 1,
                    manifest.tiles.1 * 256 + 1
                ))
                .size(11.0)
                .color(theme::TEXT_TERTIARY),
            );
            ui.add(
                egui::TextEdit::singleline(&mut panel.heightmap)
                    .hint_text("terrain/heights.png")
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                import = widgets::button(ui, None, "Import", ButtonKind::Normal).clicked();
                export = widgets::button(ui, None, "Export", ButtonKind::Normal).clicked();
            });
        },
    );
    let path = {
        let given = std::path::PathBuf::from(panel.heightmap.trim());
        if given.is_absolute() {
            given
        } else {
            editor.asset_root().join(given)
        }
    };
    if import {
        let result = editor.import_heightmap(entity, &path);
        if state.report(result).is_some() {
            state.notify(format!("imported `{}`", path.display()));
        }
    }
    if export {
        let result = editor.export_heightmap(entity, &path);
        if state.report(result).is_some() {
            state.notify(format!("exported `{}`", path.display()));
        }
    }
}

fn create_panel(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let mut create = false;
    let panel = &mut state.terrain;
    widgets::card(
        ui,
        "terrain create",
        Icon::Plus,
        theme::TEXT_SECONDARY,
        "New terrain",
        None,
        |_| {},
        |ui| {
            egui::Grid::new("terrain_create")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut panel.new_name);
                    ui.end_row();
                    ui.label("Tiles");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut panel.new_tiles[0]).range(1..=64));
                        ui.label("×");
                        ui.add(egui::DragValue::new(&mut panel.new_tiles[1]).range(1..=64));
                    });
                    ui.end_row();
                    ui.label("Size (X)");
                    ui.add(
                        egui::DragValue::new(&mut panel.new_world_size)
                            .range(1.0..=100000.0)
                            .suffix(" m"),
                    );
                    ui.end_row();
                    ui.label("Height scale");
                    ui.add(
                        egui::DragValue::new(&mut panel.new_height_scale)
                            .range(0.01..=10000.0)
                            .suffix(" m"),
                    );
                    ui.end_row();
                });
            create = widgets::button(ui, Some(Icon::Plus), "Create terrain", ButtonKind::Accent)
                .clicked();
        },
    );
    if create {
        let (name, tiles, size, height) = (
            panel.new_name.clone(),
            (panel.new_tiles[0], panel.new_tiles[1]),
            panel.new_world_size,
            panel.new_height_scale,
        );
        let result = editor.create_terrain(&name, tiles, size, height);
        if state.report(result).is_some() {
            state.notify(format!("created terrain/{name}.terrain.ron"));
        }
    }
}
