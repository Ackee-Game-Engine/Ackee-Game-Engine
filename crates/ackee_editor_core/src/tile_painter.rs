//! The tilemap painter (Phase 58a): brush, rectangle, fill, terrain and rule-aware erase,
//! each one undoable edit of the entity's `tilemap` section. The editor's Tiles panel and
//! viewport brushes ([`TilePainter`]) and MCP's `tilemap.paint` all paint through here.
//!
//! A drag of the brush, terrain or eraser is one undo step however many cells it crosses; a
//! rectangle is painted when the button is let go; a fill when it is pressed. The live map is
//! changed in place and drawn again through its chunk cache (see the editor's `sync_entity`),
//! so a dab redraws the chunks it touched and not the whole map.

use std::collections::BTreeSet;
use std::path::PathBuf;

use ackee_2d::tilemap::{EMPTY, TileLayer, Tilemap};
use ackee_2d::tileset::TileSet;
use ackee_engine::core::math::{Vec3, Vec4};
use ackee_engine::ecs::Entity;

use crate::editor::Editor;
use crate::picking::Ray;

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
    let touched = paint_merged(editor, entity, layer, stroke, None)?;
    editor.end_interaction();
    Ok(touched)
}

/// Paints a stroke; edits with the same `merge_key` until the interaction ends are one undo
/// step.
fn paint_merged(
    editor: &mut Editor,
    entity: Entity,
    layer: &str,
    stroke: &TileStroke,
    merge_key: Option<String>,
) -> Result<usize, String> {
    let map = tilemap(editor, entity)?;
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
    editor.modify(entity, label, merge_key, |desc| desc.tilemap = Some(edited))?;
    Ok(touched)
}

fn tilemap(editor: &Editor, entity: Entity) -> Result<Tilemap, String> {
    editor
        .description(entity)
        .and_then(|desc| desc.tilemap)
        .ok_or_else(|| "the entity has no tilemap".to_owned())
}

/// What the Tiles panel shows of a selected tilemap: its tile set (the palette), the sheet's
/// file, and the map's layers and terrains by name.
#[derive(Debug, Clone, PartialEq)]
pub struct TilePalette {
    pub set: TileSet,
    /// The sheet image, beside the tile set.
    pub sheet: PathBuf,
    pub layers: Vec<String>,
    pub terrains: Vec<String>,
}

/// The palette of an entity's tilemap.
pub fn palette(editor: &Editor, entity: Entity) -> Result<TilePalette, String> {
    let map = tilemap(editor, entity)?;
    let set = load_tileset(editor, &map.tileset)?;
    let file = editor.asset_root().join(&map.tileset);
    let sheet = file
        .parent()
        .unwrap_or(editor.asset_root())
        .join(&set.sheet);
    Ok(TilePalette {
        terrains: set.terrains.iter().map(|t| t.name.clone()).collect(),
        layers: map.layers.iter().map(|l| l.name.clone()).collect(),
        set,
        sheet,
    })
}

/// The cell of an entity's tilemap a ray meets, where it crosses the map's plane (its
/// entity's z = 0); `None` when it runs along the plane or away from it.
pub fn cell_under(editor: &Editor, entity: Entity, ray: &Ray) -> Option<(i32, i32)> {
    let map = tilemap(editor, entity).ok()?;
    let matrix = editor.world_transform(entity)?.matrix();
    let inverse = matrix.inverse();
    let origin = inverse.transform_point3(ray.origin);
    let direction = inverse.transform_vector3(ray.direction);
    if direction.z.abs() < 1e-6 {
        return None;
    }
    let t = -origin.z / direction.z;
    if t < 0.0 {
        return None;
    }
    let at = origin + direction * t;
    Some(map.cell_at([at.x, at.y]))
}

/// A cell's four corners in the world, counter-clockwise from its lower left, for drawing it.
pub fn cell_corners(editor: &Editor, entity: Entity, cell: (i32, i32)) -> Option<[Vec3; 4]> {
    let map = tilemap(editor, entity).ok()?;
    let matrix = editor.world_transform(entity)?.matrix();
    let [w, h] = map.cell_size;
    let (x0, y1) = (cell.0 as f32 * w, -(cell.1 as f32) * h);
    let (x1, y0) = (x0 + w, y1 - h);
    Some(
        [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
            .map(|[x, y]| (matrix * Vec4::new(x, y, 0.0, 1.0)).truncate()),
    )
}

/// What the viewport's tile tools do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TileTool {
    /// Paints the chosen tile under a square brush while the button is held.
    #[default]
    Brush,
    /// Drags out a rectangle, painted with the chosen tile when the button is let go.
    Rect,
    /// Floods the region under the pointer with the chosen tile.
    Fill,
    /// Paints the chosen terrain, its cells and their neighbours retiled by its rule.
    Terrain,
    /// The rule-aware eraser: empties cells and retiles their terrain neighbours.
    Erase,
    /// Picks the tile under the pointer as the chosen tile.
    Pick,
}

impl TileTool {
    pub const ALL: [TileTool; 6] = [
        TileTool::Brush,
        TileTool::Rect,
        TileTool::Fill,
        TileTool::Terrain,
        TileTool::Erase,
        TileTool::Pick,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Brush => "Brush",
            Self::Rect => "Rectangle",
            Self::Fill => "Fill",
            Self::Terrain => "Terrain",
            Self::Erase => "Erase",
            Self::Pick => "Pick",
        }
    }
}

/// A stroke in progress: whose map, where it started and last was, and the cells it painted.
#[derive(Debug, Clone)]
struct Stroke {
    entity: Entity,
    layer: String,
    anchor: (i32, i32),
    last: (i32, i32),
    done: BTreeSet<(i32, i32)>,
    key: String,
}

/// The viewport's tile painting, without a user interface: the Tiles panel sets the tool,
/// the tile or terrain and the layer, and the viewport turns the pointer into cells and
/// calls [`TilePainter::press`], [`TilePainter::drag`] and [`TilePainter::release`].
#[derive(Debug, Clone)]
pub struct TilePainter {
    pub tool: TileTool,
    /// The chosen tile, for the brush, the rectangle and the fill.
    pub tile: u16,
    /// The chosen terrain, for terrain painting.
    pub terrain: Option<String>,
    /// The layer painted; the map's first when unset or not there.
    pub layer: Option<String>,
    /// Cells a side of the brush's, the terrain's and the eraser's square.
    pub size: u32,
    stroke: Option<Stroke>,
    strokes: u64,
}

impl Default for TilePainter {
    fn default() -> Self {
        Self {
            tool: TileTool::Brush,
            tile: 0,
            terrain: None,
            layer: None,
            size: 1,
            stroke: None,
            strokes: 0,
        }
    }
}

/// The cells a line from `a` to `b` crosses, both ends included (Bresenham), so a fast drag
/// leaves no gaps.
fn line(a: (i32, i32), b: (i32, i32)) -> Vec<(i32, i32)> {
    let (dx, dy) = ((b.0 - a.0).abs(), -(b.1 - a.1).abs());
    let (sx, sy) = ((b.0 - a.0).signum(), (b.1 - a.1).signum());
    let (mut x, mut y, mut error) = (a.0, a.1, dx + dy);
    let mut out = vec![(x, y)];
    while (x, y) != b {
        let twice = 2 * error;
        if twice >= dy {
            error += dy;
            x += sx;
        }
        if twice <= dx {
            error += dx;
            y += sy;
        }
        out.push((x, y));
    }
    out
}

impl TilePainter {
    /// Whether a stroke is in progress.
    pub fn is_painting(&self) -> bool {
        self.stroke.is_some()
    }

    /// The layer painted on a map: the chosen one, or the map's first.
    pub fn layer_of(&self, map: &Tilemap) -> Option<String> {
        self.layer
            .as_ref()
            .filter(|name| map.layer(name).is_some())
            .cloned()
            .or_else(|| map.layers.first().map(|l| l.name.clone()))
    }

    /// The cells of the brush's square at `cell`.
    pub fn square(&self, cell: (i32, i32)) -> Vec<(i32, i32)> {
        let size = self.size.clamp(1, 64) as i32;
        let low = (cell.0 - (size - 1) / 2, cell.1 - (size - 1) / 2);
        (0..size)
            .flat_map(|dy| (0..size).map(move |dx| (low.0 + dx, low.1 + dy)))
            .collect()
    }

    /// The cells the tool would touch with the pointer at `hover`: the brush's square, or
    /// the rectangle being dragged out.
    pub fn preview(&self, hover: (i32, i32)) -> Vec<(i32, i32)> {
        match (self.tool, &self.stroke) {
            (TileTool::Rect, Some(stroke)) => {
                let (a, b) = (stroke.anchor, hover);
                (a.1.min(b.1)..=a.1.max(b.1))
                    .flat_map(|y| (a.0.min(b.0)..=a.0.max(b.0)).map(move |x| (x, y)))
                    .collect()
            }
            (TileTool::Brush | TileTool::Terrain | TileTool::Erase, _) => self.square(hover),
            _ => vec![hover],
        }
    }

    /// The button went down over `cell` of `entity`'s map: a stroke starts (and, for every
    /// tool but the rectangle, paints). How many cells it painted.
    pub fn press(
        &mut self,
        editor: &mut Editor,
        entity: Entity,
        cell: (i32, i32),
    ) -> Result<usize, String> {
        if self.stroke.is_some() {
            self.release(editor)?;
        }
        let map = tilemap(editor, entity)?;
        let layer = self
            .layer_of(&map)
            .ok_or("the tilemap has no layers to paint")?;
        self.strokes += 1;
        self.stroke = Some(Stroke {
            entity,
            layer: layer.clone(),
            anchor: cell,
            last: cell,
            done: BTreeSet::new(),
            key: format!("tile stroke {}", self.strokes),
        });
        match self.tool {
            TileTool::Rect => Ok(0),
            TileTool::Pick => {
                let tile = map.layer(&layer).map_or(EMPTY, |l| l.get(cell.0, cell.1));
                if tile != EMPTY {
                    self.tile = tile;
                    if let Ok(set) = load_tileset(editor, &map.tileset)
                        && let Some(terrain) = set.terrain_of(tile)
                    {
                        self.terrain = Some(terrain.name.clone());
                    }
                }
                Ok(0)
            }
            TileTool::Fill => {
                let stroke = TileStroke::Fill {
                    tile: self.tile,
                    at: cell,
                };
                paint_merged(editor, entity, &layer, &stroke, None)
            }
            _ => self.dab(editor, &[cell]),
        }
    }

    /// The pointer moved to `cell` with the button down: the brush, the terrain and the
    /// eraser paint every cell on the way there not already painted this stroke; the
    /// rectangle follows.
    pub fn drag(&mut self, editor: &mut Editor, cell: (i32, i32)) -> Result<usize, String> {
        let Some(stroke) = &mut self.stroke else {
            return Ok(0);
        };
        if stroke.last == cell {
            return Ok(0);
        }
        let from = stroke.last;
        stroke.last = cell;
        match self.tool {
            TileTool::Brush | TileTool::Terrain | TileTool::Erase => {
                let path = line(from, cell);
                self.dab(editor, &path[1..])
            }
            _ => Ok(0),
        }
    }

    /// The button came up: a rectangle is painted, and the stroke ends as one undo step.
    pub fn release(&mut self, editor: &mut Editor) -> Result<usize, String> {
        let Some(stroke) = self.stroke.take() else {
            return Ok(0);
        };
        let painted = match self.tool {
            TileTool::Rect => {
                let rect = TileStroke::Rect {
                    tile: self.tile,
                    from: stroke.anchor,
                    to: stroke.last,
                };
                paint_merged(editor, stroke.entity, &stroke.layer, &rect, None)
            }
            _ => Ok(0),
        };
        editor.end_interaction();
        painted
    }

    /// Ends a stroke without painting what it has not painted yet (the rectangle).
    pub fn cancel(&mut self, editor: &mut Editor) {
        if self.stroke.take().is_some() {
            editor.end_interaction();
        }
    }

    /// Paints the squares at `cells` with the tool, leaving out cells this stroke already
    /// painted.
    fn dab(&mut self, editor: &mut Editor, cells: &[(i32, i32)]) -> Result<usize, String> {
        let squares: Vec<(i32, i32)> = cells.iter().flat_map(|&c| self.square(c)).collect();
        let Some(stroke) = &mut self.stroke else {
            return Ok(0);
        };
        let fresh: Vec<(i32, i32)> = squares
            .into_iter()
            .filter(|&c| stroke.done.insert(c))
            .collect();
        if fresh.is_empty() {
            return Ok(0);
        }
        let (entity, layer, key) = (stroke.entity, stroke.layer.clone(), stroke.key.clone());
        let paint = match self.tool {
            TileTool::Brush => TileStroke::Brush {
                tile: self.tile,
                cells: fresh,
            },
            TileTool::Terrain => TileStroke::Terrain {
                terrain: self
                    .terrain
                    .clone()
                    .ok_or("choose a terrain to paint with")?,
                cells: fresh,
            },
            TileTool::Erase => TileStroke::Erase { cells: fresh },
            _ => return Ok(0),
        };
        paint_merged(editor, entity, &layer, &paint, Some(key))
    }
}

/// What the last paint's redraw of a tilemap did, kept by the editor as a world resource:
/// the map, and how many chunks were built again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileRedraw {
    pub entity: Entity,
    pub redraw: ackee_engine::two_d::Redraw,
}
