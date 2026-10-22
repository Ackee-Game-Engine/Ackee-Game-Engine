//! The tilemap painter (Phase 58a): brush, rectangle, fill, terrain and rule-aware erase,
//! each one undoable edit of the entity's `tilemap` section. The editor's tools and MCP's
//! `tilemap.paint` both paint through here.

use ackee_2d::tilemap::{EMPTY, TileLayer};
use ackee_2d::tileset::TileSet;
use ackee_engine::ecs::Entity;

use crate::editor::Editor;

/// One stroke of the painter.
#[derive(Debug, Clone, PartialEq)]
pub enum TileStroke {
    /// These cells take this tile.
    Brush { tile: u16, cells: Vec<(i32, i32)> },
    /// A rectangle of cells (inclusive corners) takes this tile.
    Rect {
        tile: u16,
        from: (i32, i32),
        to: (i32, i32),
    },
    /// The region joined to `at` that holds what it holds takes this tile, within the
    /// layer's tiles' bounds grown by one cell (so a fill of empty space stops).
    Fill { tile: u16, at: (i32, i32) },
    /// These cells become the terrain, and they and their neighbours choose their tiles by
    /// its rule.
    Terrain {
        terrain: String,
        cells: Vec<(i32, i32)>,
    },
    /// These cells are emptied, and their terrain neighbours choose their tiles again.
    Erase { cells: Vec<(i32, i32)> },
}

/// The tile set a map names, read from the asset directory.
pub fn load_tileset(editor: &Editor, file: &str) -> Result<TileSet, String> {
    let path = editor.asset_root().join(file);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("`{file}`: {e}"))?;
    TileSet::parse(&text).map_err(|e| format!("`{file}`: {e}"))
}

fn apply(layer: &mut TileLayer, set: &TileSet, stroke: &TileStroke) -> Result<usize, String> {
    let check = |tile: u16| {
        if u32::from(tile) >= set.count && tile != EMPTY {
            Err(format!("tile {tile} is past the sheet's {}", set.count))
        } else {
            Ok(())
        }
    };
    Ok(match stroke {
        TileStroke::Brush { tile, cells } => {
            check(*tile)?;
            for &(x, y) in cells {
                layer.set(x, y, *tile);
            }
            cells.len()
        }
        TileStroke::Rect { tile, from, to } => {
            check(*tile)?;
            layer.rect(*from, *to, *tile);
            ((from.0 - to.0).unsigned_abs() as usize + 1)
                * ((from.1 - to.1).unsigned_abs() as usize + 1)
        }
        TileStroke::Fill { tile, at } => {
            check(*tile)?;
            let [x0, y0, x1, y1] = layer.bounds().unwrap_or([at.0, at.1, at.0, at.1]);
            let bounds = [
                x0.min(at.0) - 1,
                y0.min(at.1) - 1,
                x1.max(at.0) + 1,
                y1.max(at.1) + 1,
            ];
            layer.fill(at.0, at.1, *tile, bounds)
        }
        TileStroke::Terrain { terrain, cells } => {
            for &(x, y) in cells {
                layer.paint_terrain(set, terrain, x, y)?;
            }
            cells.len()
        }
        TileStroke::Erase { cells } => {
            for &(x, y) in cells {
                layer.erase(set, x, y);
            }
            cells.len()
        }
    })
}

/// Paints a stroke on a layer of an entity's tilemap as one undoable edit; how many cells
/// it touched.
pub fn paint(
    editor: &mut Editor,
    entity: Entity,
    layer: &str,
    stroke: &TileStroke,
) -> Result<usize, String> {
    let map = editor
        .description(entity)
        .and_then(|desc| desc.tilemap.clone())
        .ok_or("the entity has no tilemap")?;
    let set = load_tileset(editor, &map.tileset)?;
    let mut edited = map;
    let target = edited
        .layer_mut(layer)
        .ok_or_else(|| format!("the tilemap has no layer `{layer}`"))?;
    let touched = apply(target, &set, stroke)?;
    let label = match stroke {
        TileStroke::Brush { .. } => "Paint tiles",
        TileStroke::Rect { .. } => "Paint a rectangle of tiles",
        TileStroke::Fill { .. } => "Fill tiles",
        TileStroke::Terrain { .. } => "Paint terrain",
        TileStroke::Erase { .. } => "Erase tiles",
    };
    editor.modify(entity, label, None, |desc| desc.tilemap = Some(edited))?;
    editor.end_interaction();
    Ok(touched)
}
