//! The World panel (Phase 77e and 77f): a world as a whole, by its streaming cells, and the
//! foliage brush.
//!
//! - **Minimap.** Every cell of the chosen grid layer as a square, shaded by its triangles, its
//!   memory or its entities against the heaviest cell, with the camera's place marked. A click
//!   takes the camera to the cell; Shift-drag picks a rectangle of cells for the loading
//!   region, which keeps the scene view to them (the streamed entities outside are hidden).
//!   The cell under the pointer says what it holds.
//! - **Bookmarks.** Places the camera jumps to, kept in the scene's `world_partition` section.
//! - **Data layers.** Whether each starts on, and how many entities each holds.
//! - **Build.** Writes the partition beside the scene -- each cell's scene, the index and the
//!   HLOD -- as the cook does, so a run from the source tree streams from the disk.
//! - **Foliage.** Paints a painted foliage file's types onto whatever surface is under the
//!   pointer (Ctrl erases), with the types, radius, strength and seed chosen here, and fills a
//!   selected foliage volume.
//!
//! What the panel works out is `ackee_editor_core::world_view`'s and `foliage_paint`'s, which
//! MCP's `world.*` and `foliage.*` tools call too.

use ackee_editor_core::foliage_paint::FoliageBrush;
use ackee_editor_core::world_view::WorldCells;
use ackee_editor_core::{Editor, PlayState};
use ackee_engine::prelude::Vec3;
use ackee_engine::scene::far_field::CellCoord;
use egui::{Pos2, Rect, RichText, Sense, Stroke, Vec2};

use crate::app::UiState;
use crate::theme;

/// What the minimap shades by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Metric {
    #[default]
    Triangles,
    Memory,
    Entities,
}

/// The panel's own state, kept on the editor's UI state.
#[derive(Debug, Clone, Default)]
pub struct WorldPanel {
    pub layer: String,
    pub metric: Metric,
    pub bookmark: String,
    /// A Shift-drag on the minimap: the cell it started on.
    pick: Option<CellCoord>,
    pub region: Option<(CellCoord, CellCoord)>,
    /// The foliage brush, and whether it has the viewport's primary button.
    pub painting: bool,
    pub brush: FoliageBrush,
    strokes: u64,
    stroke: Option<(String, Vec3)>,
    /// The cells, worked out again when the document changes.
    cache: Option<(u64, WorldCells)>,
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        let generation = editor.world_revision();
        let stale = state
            .world
            .cache
            .as_ref()
            .is_none_or(|(g, _)| *g != generation);
        if stale {
            state.world.cache = editor.world_cells().map(|cells| (generation, cells));
        }
        let Some((_, cells)) = state.world.cache.clone() else {
            ui.label(
                RichText::new(
                    "This scene has no world_partition section. Add one (Inspector, or MCP's \
                     scene.set_section) to stream it by cell.",
                )
                .color(theme::TEXT_SECONDARY),
            );
            foliage(ui, editor, state);
            return;
        };
        let layers = cells.settings.grid_layers();
        if !layers.iter().any(|l| l.name == state.world.layer) {
            state.world.layer = layers[0].name.clone();
        }
        let (entities, triangles, memory) = cells.totals(None);
        ui.label(format!(
            "{} cells of {:.0} m · {} streamed entities · {} triangles · {}",
            cells.cells.len(),
            cells.settings.cell(),
            entities,
            triangles,
            megabytes(memory)
        ));
        ui.horizontal(|ui| {
            egui::ComboBox::from_label("Layer")
                .selected_text(state.world.layer.clone())
                .show_ui(ui, |ui| {
                    for layer in &layers {
                        ui.selectable_value(
                            &mut state.world.layer,
                            layer.name.clone(),
                            format!("{} ({:.0} m)", layer.name, layer.range),
                        );
                    }
                });
            for (metric, name) in [
                (Metric::Triangles, "Triangles"),
                (Metric::Memory, "Memory"),
                (Metric::Entities, "Entities"),
            ] {
                ui.selectable_value(&mut state.world.metric, metric, name);
            }
        });
        minimap(ui, editor, state, &cells);
        ui.horizontal(|ui| {
            if ui.button("Show every cell").clicked() {
                state.world.region = None;
                editor.set_loaded_region(None);
            }
            if ui
                .button("Build partition")
                .on_hover_text("Writes each cell, the index and the HLOD beside the scene")
                .clicked()
            {
                match editor.build_partition() {
                    Ok(index) => state.notify(format!(
                        "Partition built: {} cells, {} with HLOD",
                        index.cells.len(),
                        index.cells.iter().filter(|c| c.hlod.is_some()).count()
                    )),
                    Err(error) => state.error(error),
                }
            }
        });
        if let Some((lo, hi)) = state.world.region {
            ui.label(format!(
                "Loading region: cells {},{} to {},{}",
                lo.x, lo.z, hi.x, hi.z
            ));
        }
        ui.separator();
        ui.label(RichText::new("Bookmarks").strong());
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut state.world.bookmark);
            if ui.button("Add here").clicked() && !state.world.bookmark.is_empty() {
                if let Err(error) = editor.add_bookmark(&state.world.bookmark) {
                    state.error(error);
                }
                state.world.bookmark.clear();
            }
        });
        for mark in &cells.settings.bookmarks {
            ui.horizontal(|ui| {
                if ui.button("Go").clicked() {
                    editor.go_to_bookmark(&mark.name);
                }
                ui.label(&mark.name);
                if ui.small_button("Remove").clicked()
                    && let Err(error) = editor.remove_bookmark(&mark.name)
                {
                    state.error(error);
                }
            });
        }
        if !cells.settings.data_layers.is_empty() {
            ui.separator();
            ui.label(RichText::new("Data layers").strong());
            for layer in &cells.settings.data_layers {
                let held = editor
                    .hierarchy()
                    .into_iter()
                    .filter(|r| r.depth == 0)
                    .filter(|r| {
                        editor
                            .description(r.entity)
                            .is_some_and(|d| d.data_layer.as_deref() == Some(&layer.name))
                    })
                    .count();
                let mut on = layer.active;
                if ui
                    .checkbox(&mut on, format!("{} ({held} entities)", layer.name))
                    .on_hover_text("Whether the layer is on when the scene starts")
                    .changed()
                    && let Some((entity, _)) = editor.world_partition()
                {
                    let name = layer.name.clone();
                    let result = editor.modify(entity, "Switch Data Layer", None, |desc| {
                        if let Some(section) = desc.world_partition.as_mut()
                            && let Some(l) = section.data_layers.iter_mut().find(|l| l.name == name)
                        {
                            l.active = on;
                        }
                    });
                    if let Err(error) = result {
                        state.error(error);
                    }
                }
            }
        }
        ui.separator();
        foliage(ui, editor, state);
    });
}

fn minimap(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, cells: &WorldCells) {
    let Some((lo, hi)) = cells.extent else {
        ui.label(RichText::new("No entity names a grid layer yet.").color(theme::TEXT_TERTIARY));
        return;
    };
    let columns = (hi.x - lo.x + 1) as f32;
    let rows = (hi.z - lo.z + 1) as f32;
    let width = ui.available_width().clamp(120.0, 480.0);
    let side = (width / columns).min(32.0);
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(side * columns, side * rows),
        Sense::click_and_drag(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::ACCENT_TINT);
    let value = |c: &ackee_editor_core::world_view::CellSummary| match state.world.metric {
        Metric::Triangles => c.triangles as f64,
        Metric::Memory => c.memory as f64,
        Metric::Entities => c.entities.len() as f64,
    };
    let layer = state.world.layer.clone();
    let heaviest = cells
        .cells
        .iter()
        .filter(|(k, _)| k.layer == layer)
        .map(|(_, c)| value(c))
        .fold(0.0, f64::max)
        .max(1.0);
    let square = |cell: CellCoord| {
        let min =
            rect.min + Vec2::new((cell.x - lo.x) as f32 * side, (cell.z - lo.z) as f32 * side);
        Rect::from_min_size(min, Vec2::splat(side)).shrink(0.5)
    };
    for (key, cell) in cells.cells.iter().filter(|(k, _)| k.layer == layer) {
        let t = (value(cell) / heaviest) as f32;
        let colour = theme::ACCENT_LINE.lerp_to_gamma(theme::ACCENT, t);
        painter.rect_filled(square(key.cell), 0.0, colour);
    }
    if let Some((a, b)) = state.world.region {
        let area = square(a).union(square(b));
        painter.rect_stroke(
            area,
            0.0,
            Stroke::new(2.0, theme::OK),
            egui::StrokeKind::Inside,
        );
    }
    // The camera.
    let focus = editor.camera.focus;
    let at = cells.settings.cell_of(focus.x, focus.z);
    let (min, _) = cells.settings.cell_square(at);
    let fx = (focus.x - min[0]) / cells.settings.cell();
    let fz = (focus.z - min[1]) / cells.settings.cell();
    let dot = square(at).min + Vec2::new(fx, fz) * side;
    if rect.contains(dot) {
        painter.circle_filled(dot, 3.0, theme::ERROR);
    }
    let cell_at = |pos: Pos2| CellCoord {
        x: lo.x + ((pos.x - rect.min.x) / side).floor() as i32,
        z: lo.z + ((pos.y - rect.min.y) / side).floor() as i32,
    };
    if let Some(pos) = response.hover_pos() {
        let cell = cell_at(pos);
        let summary = cells
            .cells
            .iter()
            .find(|(k, _)| k.layer == layer && k.cell == cell)
            .map(|(_, c)| c);
        let text = match summary {
            Some(c) => format!(
                "cell {},{}: {} entities, {} triangles, {}",
                cell.x,
                cell.z,
                c.entities.len(),
                c.triangles,
                megabytes(c.memory)
            ),
            None => format!("cell {},{}: empty", cell.x, cell.z),
        };
        response.clone().on_hover_text(text);
    }
    let shift = ui.input(|i| i.modifiers.shift);
    if response.drag_started() && shift {
        state.world.pick = response.interact_pointer_pos().map(cell_at);
    }
    if let (Some(start), Some(pos)) = (state.world.pick, response.interact_pointer_pos()) {
        let end = cell_at(pos);
        let region = (
            CellCoord {
                x: start.x.min(end.x),
                z: start.z.min(end.z),
            },
            CellCoord {
                x: start.x.max(end.x),
                z: start.z.max(end.z),
            },
        );
        state.world.region = Some(region);
        if response.drag_stopped() {
            state.world.pick = None;
            let hidden = editor.set_loaded_region(Some(region));
            state.notify(format!(
                "{hidden} streamed entities outside the region hidden"
            ));
        }
    } else if response.clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        editor.go_to_cell(cell_at(pos));
    }
}

fn foliage(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    ui.label(RichText::new("Foliage").strong());
    let brush = &mut state.world.brush;
    ui.horizontal(|ui| {
        ui.label("File");
        ui.text_edit_singleline(&mut brush.file)
            .on_hover_text("A *.painted.ron file, relative to the asset directory");
    });
    let file = brush.file.clone();
    let types = match file.is_empty() {
        true => Vec::new(),
        false => editor
            .painted_foliage(&file)
            .map(|f| f.types)
            .unwrap_or_default(),
    };
    let counts = editor
        .painted_foliage(&file)
        .map(|f| f.counts())
        .unwrap_or_default();
    let brush = &mut state.world.brush;
    for (i, kind) in types.iter().enumerate() {
        let index = i as u16;
        let mut on = brush.types.is_empty() || brush.types.contains(&index);
        let count = counts.get(i).copied().unwrap_or(0);
        if ui
            .checkbox(&mut on, format!("{} ({count})", kind.name))
            .changed()
        {
            if brush.types.is_empty() {
                brush.types = (0..types.len() as u16).collect();
            }
            brush.types.retain(|&t| t != index);
            if on {
                brush.types.push(index);
                brush.types.sort_unstable();
            }
            if brush.types.len() == types.len() {
                brush.types.clear();
            }
        }
    }
    ui.add(egui::Slider::new(&mut brush.radius, 0.5..=64.0).text("Radius (m)"));
    ui.add(egui::Slider::new(&mut brush.strength, 0.0..=1.0).text("Strength"));
    ui.add(egui::DragValue::new(&mut brush.seed).prefix("Seed "));
    ui.horizontal(|ui| {
        ui.toggle_value(&mut state.world.painting, "Paint")
            .on_hover_text(crate::keymap::platform_text(
                "Drag in the viewport to paint; hold Ctrl to erase",
            ));
        let volume = editor.selection().filter(|&e| {
            editor
                .description(e)
                .is_some_and(|d| d.foliage_volume.is_some())
        });
        if ui
            .add_enabled(volume.is_some(), egui::Button::new("Fill selected volume"))
            .clicked()
            && let Some(entity) = volume
        {
            match editor.fill_foliage_volume(entity) {
                Ok(n) => state.notify(format!("The volume placed {n} instances")),
                Err(error) => state.error(error),
            }
        }
    });
}

/// The foliage brush in the viewport: paints (or with Ctrl erases) along a drag, one dab per
/// half radius travelled, a stroke one undo step. Whether it took the pointer.
pub fn viewport(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    painter: &egui::Painter,
    rect: Rect,
    hovered: bool,
) -> bool {
    if !state.world.painting || editor.state() != PlayState::Editing {
        state.world.stroke = None;
        return false;
    }
    let (pressed, down, erase, pointer) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.modifiers.command,
            i.pointer.hover_pos(),
        )
    });
    if !down && state.world.stroke.take().is_some() {
        editor.end_interaction();
    }
    let Some(pointer) = pointer.filter(|_| hovered) else {
        return state.world.stroke.is_some();
    };
    let ray = crate::viewport::viewport_ray(&editor.camera, rect, pointer);
    let Some(hit) = editor.raycast_surface(&ray, &[]) else {
        return true;
    };
    let brush = state.world.brush.clone();
    crate::level_design::brush(painter, editor, rect, hit.point, hit.normal, brush.radius);
    if pressed {
        state.world.strokes += 1;
        state.world.stroke = Some((
            format!("foliage {}", state.world.strokes),
            hit.point + Vec3::splat(f32::INFINITY),
        ));
    }
    if let Some((key, last)) = state.world.stroke.clone()
        && down
        && last.distance(hit.point) >= brush.radius * 0.5
    {
        let result = match erase {
            true => editor.erase_foliage(hit.point, &brush, Some(key.clone())),
            false => editor.paint_foliage(hit.point, &brush, Some(key.clone())),
        };
        if let Err(error) = result {
            state.error(error);
            state.world.stroke = None;
            state.world.painting = false;
            return true;
        }
        state.world.stroke = Some((key, hit.point));
    }
    true
}
