//! The Tiles panel (Phase 58a): the selected tilemap's palette, its layers and terrains, and
//! the tool, painted with in the viewport ([`viewport`]): the brush, the rectangle, the
//! fill, terrain painting, the rule-aware eraser and the picker.
//!
//! The painting itself is `ackee_editor_core::tile_painter`'s, the same code MCP's
//! `tilemap.paint` drives, so each stroke is one undo step and the map draws again through
//! its chunk cache.

use std::path::PathBuf;

use ackee_editor_core::tile_painter::{self, TilePainter, TileTool};
use ackee_editor_core::{Editor, PlayState};
use ackee_engine::ecs::Entity;
use egui::{Color32, Rect, RichText, Sense, Stroke};

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::viewport::{project_segment, viewport_ray};
use crate::widgets;

/// The panel's state.
#[derive(Default)]
pub struct TilesPanel {
    /// The tools paint in the viewport (instead of picking and the transform gizmo).
    pub active: bool,
    pub painter: TilePainter,
    /// Texels a palette tile is drawn at, multiplied.
    pub zoom: f32,
    /// The sheet's texture, by its file and when it was written.
    sheet: Option<(PathBuf, Option<std::time::SystemTime>, egui::TextureHandle)>,
}

impl std::fmt::Debug for TilesPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TilesPanel")
            .field("active", &self.active)
            .field("painter", &self.painter)
            .finish_non_exhaustive()
    }
}

/// The selected entity, when it has a tilemap.
fn selected_map(editor: &Editor) -> Option<Entity> {
    editor
        .selection()
        .filter(|&e| editor.description(e).is_some_and(|d| d.tilemap.is_some()))
}

impl TilesPanel {
    /// The sheet as an egui texture, loaded again when the file changes.
    fn sheet(&mut self, ctx: &egui::Context, path: &PathBuf) -> Option<egui::TextureHandle> {
        let written = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        if let Some((loaded, when, texture)) = &self.sheet
            && loaded == path
            && *when == written
        {
            return Some(texture.clone());
        }
        let image = ackee_engine::asset::load_image(path).ok()?;
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [image.width as usize, image.height as usize],
            &image.rgba8,
        );
        let texture = ctx.load_texture(
            format!("tiles:{}", path.display()),
            color,
            egui::TextureOptions::NEAREST,
        );
        self.sheet = Some((path.clone(), written, texture.clone()));
        Some(texture)
    }
}

pub fn panel(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    if !editing {
        ui.label(
            RichText::new("Tiles are locked while the game runs")
                .size(11.5)
                .color(theme::LIVE),
        );
    }
    ui.add_enabled_ui(editing, |ui| match selected_map(editor) {
        Some(entity) => edit_panel(ui, editor, state, entity),
        None => {
            widgets::empty_state(
                ui,
                Icon::Grid,
                "No tilemap selected",
                "Select an entity with a tilemap to paint its tiles in the viewport.",
            );
            state.tiles.active = false;
        }
    });
}

fn edit_panel(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, entity: Entity) {
    let palette = match tile_painter::palette(editor, entity) {
        Ok(palette) => palette,
        Err(error) => {
            ui.colored_label(theme::ERROR, error);
            return;
        }
    };
    let panel = &mut state.tiles;
    if panel.zoom <= 0.0 {
        panel.zoom = 2.0;
    }
    let group = |ui: &mut egui::Ui, name: &str| {
        ui.add_space(2.0);
        ui.label(
            RichText::new(name.to_uppercase())
                .monospace()
                .size(9.5)
                .color(theme::TEXT_TERTIARY),
        );
    };
    ui.checkbox(&mut panel.active, "Paint in the viewport");
    ui.label(
        RichText::new("Hold the left button over the map; Esc lets a stroke go unfinished.")
            .size(11.0)
            .color(theme::TEXT_TERTIARY),
    );

    group(ui, "Tool");
    ui.horizontal_wrapped(|ui| {
        for tool in TileTool::ALL {
            if widgets::chip(ui, panel.painter.tool == tool, tool.label()).clicked() {
                panel.painter.tool = tool;
                panel.active = true;
            }
        }
    });

    group(ui, "Layer");
    let current = panel
        .painter
        .layer
        .clone()
        .filter(|l| palette.layers.contains(l))
        .or_else(|| palette.layers.first().cloned())
        .unwrap_or_default();
    egui::ComboBox::from_id_salt("tiles_layer")
        .selected_text(&current)
        .show_ui(ui, |ui| {
            for layer in &palette.layers {
                if ui.selectable_label(*layer == current, layer).clicked() {
                    panel.painter.layer = Some(layer.clone());
                }
            }
        });

    if matches!(
        panel.painter.tool,
        TileTool::Brush | TileTool::Terrain | TileTool::Erase
    ) {
        group(ui, "Size");
        ui.add(egui::Slider::new(&mut panel.painter.size, 1..=16).suffix(" cells"));
    }

    if !palette.terrains.is_empty() {
        group(ui, "Terrains");
        ui.horizontal_wrapped(|ui| {
            for terrain in &palette.terrains {
                let on = panel.painter.tool == TileTool::Terrain
                    && panel.painter.terrain.as_deref() == Some(terrain);
                if widgets::chip(ui, on, terrain).clicked() {
                    panel.painter.terrain = Some(terrain.clone());
                    panel.painter.tool = TileTool::Terrain;
                    panel.active = true;
                }
            }
        });
    }

    group(ui, "Palette");
    ui.horizontal(|ui| {
        ui.label(RichText::new("Zoom").size(11.0));
        ui.add(egui::Slider::new(&mut panel.zoom, 1.0..=6.0).step_by(0.5));
    });
    let Some(texture) = panel.sheet(ui.ctx(), &palette.sheet) else {
        ui.colored_label(
            theme::WARNING,
            format!("The sheet `{}` cannot be read.", palette.sheet.display()),
        );
        return;
    };
    let size = texture.size();
    let sheet = [size[0] as u32, size[1] as u32];
    let set = &palette.set;
    let cell = egui::vec2(
        set.tile_size[0] as f32 * panel.zoom,
        set.tile_size[1] as f32 * panel.zoom,
    );
    egui::ScrollArea::vertical()
        .id_salt("tiles_palette")
        .max_height(320.0)
        .show(ui, |ui| {
            let columns = set.columns.max(1);
            for row in 0..set.count.div_ceil(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                    for column in 0..columns {
                        let index = row * columns + column;
                        if index >= set.count {
                            break;
                        }
                        let tile = index as u16;
                        let [u0, v0, u1, v1] = set.uv_rect(tile, sheet);
                        let (rect, response) = ui.allocate_exact_size(cell, Sense::click());
                        ui.painter().image(
                            texture.id(),
                            rect,
                            Rect::from_min_max(egui::pos2(u0, v0), egui::pos2(u1, v1)),
                            Color32::WHITE,
                        );
                        let chosen = panel.painter.tile == tile
                            && matches!(
                                panel.painter.tool,
                                TileTool::Brush | TileTool::Rect | TileTool::Fill
                            );
                        if chosen {
                            ui.painter().rect_stroke(
                                rect,
                                0.0,
                                Stroke::new(2.0, theme::ACCENT),
                                egui::StrokeKind::Inside,
                            );
                        } else if response.hovered() {
                            ui.painter().rect_stroke(
                                rect,
                                0.0,
                                Stroke::new(1.0, theme::TEXT_SECONDARY),
                                egui::StrokeKind::Inside,
                            );
                        }
                        if response.clicked() {
                            panel.painter.tile = tile;
                            if !matches!(panel.painter.tool, TileTool::Rect | TileTool::Fill) {
                                panel.painter.tool = TileTool::Brush;
                            }
                            panel.active = true;
                        }
                        response.on_hover_text(tile_text(set, tile));
                    }
                });
            }
        });
    ui.label(
        RichText::new(tile_text(set, panel.painter.tile))
            .size(11.0)
            .color(theme::TEXT_SECONDARY),
    );
}

/// A tile's number, terrain, collision and tags.
fn tile_text(set: &ackee_2d::tileset::TileSet, tile: u16) -> String {
    let mut text = format!("Tile {tile}");
    if let Some(terrain) = set.terrain_of(tile) {
        text += &format!(" · {}", terrain.name);
    }
    match set.collision(tile) {
        ackee_2d::tileset::TileCollision::None => {}
        ackee_2d::tileset::TileCollision::Full => text += " · solid",
        ackee_2d::tileset::TileCollision::Polygon(_) => text += " · polygon",
    }
    if let Some(info) = set.info(tile) {
        if !info.tags.is_empty() {
            text += &format!(" · {}", info.tags.join(", "));
        }
        if info.animation.is_some() {
            text += " · animated";
        }
    }
    text
}

/// Shows the tool's cells under the pointer and paints with it while the Tiles panel's tools
/// are on and a tilemap is selected. Returns whether the tool has the pointer (so picking and
/// the gizmo don't).
pub fn viewport(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    painter: &egui::Painter,
    rect: Rect,
    hovered: bool,
) -> bool {
    let panel = &mut state.tiles;
    let Some(entity) = selected_map(editor).filter(|_| {
        panel.active && editor.state() == PlayState::Editing && state.navigation.is_none()
    }) else {
        if panel.painter.is_painting() {
            panel.painter.cancel(editor);
        }
        return false;
    };
    if !hovered && !panel.painter.is_painting() {
        return false;
    }
    let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) else {
        return panel.painter.is_painting();
    };
    let ray = viewport_ray(&editor.camera, rect, pointer);
    let Some(cell) = tile_painter::cell_under(editor, entity, &ray) else {
        return true;
    };
    // The cells the tool would touch, outlined (a big rectangle by its edge only).
    let cells = panel.painter.preview(cell);
    let stroke = Stroke::new(1.5, theme::ACCENT);
    let outline = |cells: &[(i32, i32)]| -> Vec<(i32, i32)> {
        if cells.len() <= 1024 {
            return cells.to_vec();
        }
        let (min, max) = cells.iter().fold(
            ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN)),
            |(a, b), &(x, y)| ((a.0.min(x), a.1.min(y)), (b.0.max(x), b.1.max(y))),
        );
        cells
            .iter()
            .copied()
            .filter(|&(x, y)| x == min.0 || x == max.0 || y == min.1 || y == max.1)
            .collect()
    };
    for c in outline(&cells) {
        if let Some(corners) = tile_painter::cell_corners(editor, entity, c) {
            for i in 0..4 {
                if let Some((p, q)) =
                    project_segment(&editor.camera, rect, corners[i], corners[(i + 1) % 4])
                {
                    painter.line_segment([p, q], stroke);
                }
            }
        }
    }
    let (pressed, down, released, escape, alt) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.key_pressed(egui::Key::Escape),
            i.modifiers.alt,
        )
    });
    if escape && panel.painter.is_painting() {
        panel.painter.cancel(editor);
        return true;
    }
    let result = if pressed && hovered && !alt {
        panel.painter.press(editor, entity, cell)
    } else if down && panel.painter.is_painting() {
        panel.painter.drag(editor, cell)
    } else if released && panel.painter.is_painting() {
        panel.painter.release(editor)
    } else {
        Ok(0)
    };
    if let Err(error) = result {
        panel.painter.cancel(editor);
        state.report::<()>(Err(error));
    }
    ui.ctx().request_repaint();
    true
}
