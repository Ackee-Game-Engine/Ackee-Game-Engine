//! `tilemap.*` (Phase 58a): read a tilemap's cells and paint them with the editor's painter
//! (brush, rectangle, fill, terrain and rule-aware erase), each paint one undoable edit.

use ackee_editor_core::tile_painter::{self, TileStroke};
use ackee_engine::ecs::Entity;
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const CELL: ParamType = ParamType::Array(&ParamType::INT);
const CELLS: ParamType = ParamType::Array(&ParamType::Any);

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "tilemap.read",
        title: "Read a tilemap's cells",
        summary: "The tiles of a layer of an entity's tilemap, row by row, in a rectangle.",
        details: "`from` and `to` are inclusive cell corners (x right, y down); without them, \\
                  the layer's own bounds. An empty cell is -1.",
        permission: Permission::Read,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("layer", ParamType::Text, "The layer's name"),
            Param::optional("from", CELL, "[x, y]: the rectangle's first corner"),
            Param::optional("to", CELL, "[x, y]: the rectangle's last corner"),
        ],
        result: "from, to and rows: [[tile, ...], ...].",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "tilemap.paint",
        title: "Paint a tilemap",
        summary: "Paints a layer of an entity's tilemap: brush, rect, fill, terrain or erase.",
        details: "`brush` sets `cells` to `tile`; `rect` sets `from`..`to` to `tile`; `fill` \\
                  floods the region joined to `from` that holds what it holds with `tile`; \\
                  `terrain` paints `cells` with the tile set's terrain `terrain`, retiling \\
                  their neighbours by its rule; `erase` empties `cells` and retiles their \\
                  terrain neighbours. One undoable edit.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("layer", ParamType::Text, "The layer's name"),
            Param::required(
                "mode",
                ParamType::Enum(&["brush", "rect", "fill", "terrain", "erase"]),
                "What to paint",
            ),
            Param::optional(
                "tile",
                ParamType::COUNT,
                "The tile, for brush, rect and fill",
            ),
            Param::optional(
                "terrain",
                ParamType::Text,
                "The terrain's name, for terrain",
            ),
            Param::optional(
                "cells",
                CELLS,
                "[[x, y], ...], for brush, terrain and erase",
            ),
            Param::optional("from", CELL, "[x, y]: rect's first corner, or fill's start"),
            Param::optional("to", CELL, "[x, y]: rect's last corner"),
        ],
        result: "how many cells the stroke touched, and the map's hash.",
        read_only: false,
        long_running: false,
    },
];

#[derive(Debug)]
pub struct TilemapTools {
    session: Shared,
}

impl TilemapTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for TilemapTools {
    fn area(&self) -> &'static str {
        "tilemap"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        _ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        let mut session = self.session.borrow_mut();
        match desc.name {
            "tilemap.read" => read(&session, args),
            "tilemap.paint" => paint(&mut session, args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

fn entity(session: &Session, args: &Args) -> Result<Entity, ToolError> {
    let id = args.int("entity")?;
    u64::try_from(id)
        .ok()
        .and_then(|id| session.editor().entity_with_scene_id(id))
        .ok_or_else(|| ToolError::new(format!("no entity in this scene has the id {id}")))
}

fn cell(value: &Value) -> Result<(i32, i32), ToolError> {
    let pair = value
        .as_array()
        .filter(|a| a.len() == 2)
        .and_then(|a| Some((a[0].as_i64()?, a[1].as_i64()?)))
        .ok_or_else(|| ToolError::new(format!("{value} is not a cell [x, y]")))?;
    let fit = |v: i64| i32::try_from(v).map_err(|_| ToolError::new(format!("{v} is out of range")));
    Ok((fit(pair.0)?, fit(pair.1)?))
}

fn named_cell(args: &Args, name: &str) -> Result<Option<(i32, i32)>, ToolError> {
    args.value(name)?.map(cell).transpose()
}

fn cells(args: &Args) -> Result<Vec<(i32, i32)>, ToolError> {
    args.opt_array("cells")?
        .ok_or_else(|| ToolError::new("`cells` is required for this mode"))?
        .iter()
        .map(cell)
        .collect()
}

fn tile(args: &Args) -> Result<u16, ToolError> {
    let tile = args
        .opt_int("tile")?
        .ok_or_else(|| ToolError::new("`tile` is required for this mode"))?;
    u16::try_from(tile)
        .ok()
        .filter(|&t| t != ackee_2d::tilemap::EMPTY)
        .ok_or_else(|| ToolError::new(format!("tile {tile} is out of range")))
}

fn read(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let entity = entity(session, args)?;
    let name = args.text("layer")?;
    let map = session
        .editor()
        .description(entity)
        .and_then(|desc| desc.tilemap)
        .ok_or_else(|| ToolError::new("the entity has no tilemap"))?;
    let layer = map
        .layer(name)
        .ok_or_else(|| ToolError::new(format!("the tilemap has no layer `{name}`")))?;
    let bounds = layer.bounds().unwrap_or([0, 0, -1, -1]);
    let from = named_cell(args, "from")?.unwrap_or((bounds[0], bounds[1]));
    let to = named_cell(args, "to")?.unwrap_or((bounds[2], bounds[3]));
    if i64::from(to.0 - from.0 + 1) * i64::from(to.1 - from.1 + 1) > 1 << 16 {
        return Err(ToolError::new("read at most 65,536 cells at a time"));
    }
    let rows: Vec<Vec<i64>> = (from.1..=to.1)
        .map(|y| {
            (from.0..=to.0)
                .map(|x| match layer.get(x, y) {
                    ackee_2d::tilemap::EMPTY => -1,
                    t => i64::from(t),
                })
                .collect()
        })
        .collect();
    Ok(ToolOutput::json(json!({
        "from": [from.0, from.1],
        "to": [to.0, to.1],
        "rows": rows,
    })))
}

fn paint(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let entity = entity(session, args)?;
    let layer = args.text("layer")?.to_owned();
    let stroke = match args.text("mode")? {
        "brush" => TileStroke::Brush {
            tile: tile(args)?,
            cells: cells(args)?,
        },
        "rect" => TileStroke::Rect {
            tile: tile(args)?,
            from: named_cell(args, "from")?.ok_or_else(|| ToolError::new("`from` is required"))?,
            to: named_cell(args, "to")?.ok_or_else(|| ToolError::new("`to` is required"))?,
        },
        "fill" => TileStroke::Fill {
            tile: tile(args)?,
            at: named_cell(args, "from")?.ok_or_else(|| ToolError::new("`from` is required"))?,
        },
        "terrain" => TileStroke::Terrain {
            terrain: args
                .opt_text("terrain")?
                .ok_or_else(|| ToolError::new("`terrain` is required"))?
                .to_owned(),
            cells: cells(args)?,
        },
        _ => TileStroke::Erase {
            cells: cells(args)?,
        },
    };
    let touched = crate::tools::failed(tile_painter::paint(
        session.editor_mut(),
        entity,
        &layer,
        &stroke,
    ))?;
    let hash = session
        .editor()
        .description(entity)
        .and_then(|d| d.tilemap)
        .map_or(0, |m| m.hash());
    Ok(ToolOutput::json(
        json!({ "touched": touched, "hash": format!("{hash:016x}") }),
    ))
}
