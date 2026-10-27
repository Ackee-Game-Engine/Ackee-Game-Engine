//! `world.*` and `foliage.*` (Phase 77): the open scene as a world of streaming cells, its
//! partition, bookmarks and data layers, and painted foliage.
//!
//! The cells are `ackee_editor_core::world_view`'s, as the World panel's minimap draws them;
//! painting is `foliage_paint`'s, the World panel's brush. Every change is an undo step.

use ackee_editor_core::foliage_paint::FoliageBrush;
use ackee_engine::core::math::Vec3;
use ackee_engine::scene::far_field::CellCoord;
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::failed;
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const POINT: ParamType = ParamType::Array(&ParamType::Number);
const CELL: ParamType = ParamType::Array(&ParamType::INT);

const BRUSH: &[Param] = &[
    Param::required(
        "file",
        ParamType::Text,
        "The painted foliage file (`*.painted.ron`), relative to the asset directory",
    ),
    Param::required("at", POINT, "The dab's centre, as [x, y, z]"),
    Param::optional("radius", ParamType::Number, "Metres (8 by default)"),
    Param::optional(
        "strength",
        ParamType::Number,
        "0 to 1, the share of each type's density placed (1 by default)",
    ),
    Param::optional("seed", ParamType::INT, "The lattice's seed (0 by default)"),
    Param::optional(
        "types",
        ParamType::Array(&ParamType::Text),
        "The types by name; every type when left out",
    ),
];

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "world.cells",
        title: "World cells",
        summary: "The scene's streaming cells: what each holds, its triangles and its memory.",
        details: "Reads the scene's `world_partition` section and puts every top-level entity \
                  that names a `grid_layer` into the cell of that layer its position falls in, \
                  as the cook's partition does. Triangles and memory are those of the meshes \
                  at their finest (vertex and index bytes). The World panel's minimap shows \
                  the same numbers.",
        permission: Permission::Read,
        params: &[Param::optional(
            "layer",
            ParamType::Text,
            "Only this grid layer's cells",
        )],
        result: "`cell_size`, `layers` [{name, range}], `cells` [{layer, x, z, entities, \
                 triangles, memory}] in key order, and the totals.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "world.build",
        title: "Build the partition",
        summary: "Writes the scene's cells, index and HLOD beside it, as the cook does.",
        details: "The scene must be saved first: the partition is of the file. Writes \
                  `<scene>.cells/<layer>/<x>_<z>.ron` for each cell, the HLOD of each cell of \
                  the HLOD layer (a merged, simplified proxy with a baked swatch texture and \
                  the impostor layer) and `index.ron`, leaving unchanged files alone. A game \
                  run from the source tree then streams the cells from the disk.",
        permission: Permission::Edit,
        params: &[],
        result: "`cells`, `with_hlod`, and the HLOD's triangles and impostor instances in all.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "world.region",
        title: "Loading region",
        summary: "Keeps the scene view to a rectangle of cells, or shows every cell again.",
        details: "The streamed entities in cells outside `from`..`to` (inclusive, every layer) \
                  are hidden in the scene view, as the outliner hides them; leaving both out \
                  shows them all. The document does not change.",
        permission: Permission::Edit,
        params: &[
            Param::optional("from", CELL, "The least cell, as [x, z]"),
            Param::optional("to", CELL, "The greatest cell, as [x, z]"),
        ],
        result: "`hidden`: how many streamed entities are hidden now.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "world.bookmark",
        title: "Bookmarks",
        summary: "Adds a bookmark where the camera is, removes one, or moves the camera to one.",
        details: "Bookmarks are kept in the scene's `world_partition` section, so they travel \
                  with the scene: a name, the camera's focus and its yaw and pitch in degrees. \
                  Adding a name that exists moves it.",
        permission: Permission::Edit,
        params: &[
            Param::required("name", ParamType::Text, "The bookmark"),
            Param::required("action", ParamType::Text, "`add`, `remove` or `go`"),
        ],
        result: "`bookmarks`: every bookmark's name afterwards, and `done`.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "world.set_data_layer",
        title: "Switch a data layer",
        summary: "Switches a data layer on or off: in the running game, or as the scene starts.",
        details: "While playing, the layer's entities come into the running game or leave it \
                  now, as the game's own `data_layer_set` would, and a networked server's \
                  clients follow on the same tick. While editing, it sets whether the layer is \
                  on when the scene starts (one undo step).",
        permission: Permission::Edit,
        params: &[
            Param::required("name", ParamType::Text, "The layer"),
            Param::required("on", ParamType::Bool, "On or off"),
        ],
        result: "`switched`: false for a layer the scene does not declare.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "foliage.paint",
        title: "Paint foliage",
        summary: "Paints a painted foliage file's types onto the surfaces around a point.",
        details: "Candidates come from a lattice fixed in the world (one per lattice cell and \
                  type, the cell sized by the type's density), seeded by the cell and `seed`, \
                  so painting a spot twice adds nothing. Each is dropped straight down onto \
                  whatever surface is below it -- terrain or any mesh -- and kept where the \
                  type's slope, height and spacing rules allow. Instances are rows of the \
                  file, not entities. One undo step.",
        permission: Permission::Edit,
        params: BRUSH,
        result: "`placed`, and the file's instance count by type afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "foliage.erase",
        title: "Erase foliage",
        summary: "Erases a painted foliage file's instances within a radius of a point.",
        details: "Measured on the ground plane; only the named types when `types` is given. \
                  One undo step.",
        permission: Permission::Edit,
        params: BRUSH,
        result: "`removed`, and the file's instance count by type afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "foliage.fill_volume",
        title: "Fill a foliage volume",
        summary: "Scatters an entity's foliage volume afresh over every surface in its box.",
        details: "What the volume placed before goes; its types (all of the file's when it \
                  names none) are placed over the box with its seed and density multiplier, \
                  by the brush's rules. The same volume fills to the same instances. One undo \
                  step.",
        permission: Permission::Edit,
        params: &[Param::required(
            "entity",
            ParamType::INT,
            "The volume entity's scene id",
        )],
        result: "`placed`, and the file's instance count by type afterwards.",
        read_only: false,
        long_running: false,
    },
];

#[derive(Debug)]
pub struct WorldTools {
    session: Shared,
}

impl WorldTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for WorldTools {
    fn area(&self) -> &'static str {
        "world"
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
        let session = &mut session;
        match desc.name {
            "world.cells" => cells(session, args),
            "world.build" => build(session),
            "world.region" => region(session, args),
            "world.bookmark" => bookmark(session, args),
            "world.set_data_layer" => {
                let switched = failed(
                    session
                        .editor_mut()
                        .set_data_layer(args.text("name")?, args.bool("on", true)?),
                )?;
                Ok(ToolOutput::json(json!({ "switched": switched })))
            }
            "foliage.paint" => paint(session, args, false),
            "foliage.erase" => paint(session, args, true),
            "foliage.fill_volume" => fill(session, args),
            other => Err(ToolError::new(format!("unknown tool `{other}`"))),
        }
    }
}

fn cells(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let layer = args.opt_text("layer")?.map(str::to_owned);
    let world = session
        .editor_mut()
        .world_cells()
        .ok_or_else(|| ToolError::new("the scene has no world_partition section"))?;
    let (entities, triangles, memory) = world.totals(layer.as_deref());
    let list: Vec<Value> = world
        .cells
        .iter()
        .filter(|(k, _)| layer.as_deref().is_none_or(|l| k.layer == l))
        .map(|(k, c)| {
            json!({
                "layer": k.layer,
                "x": k.cell.x,
                "z": k.cell.z,
                "entities": c.entities.len(),
                "triangles": c.triangles,
                "memory": c.memory,
            })
        })
        .collect();
    Ok(ToolOutput::json(json!({
        "cell_size": world.settings.cell(),
        "layers": world.settings.grid_layers().iter().map(|l| json!({"name": l.name, "range": l.range})).collect::<Vec<_>>(),
        "cells": list,
        "totals": {"entities": entities, "triangles": triangles, "memory": memory},
    })))
}

fn build(session: &mut Session) -> Result<ToolOutput, ToolError> {
    let index = failed(session.editor_mut().build_partition())?;
    let hlod: Vec<_> = index.cells.iter().filter(|c| c.hlod.is_some()).collect();
    Ok(ToolOutput::json(json!({
        "cells": index.cells.len(),
        "with_hlod": hlod.len(),
        "hlod_triangles": hlod.iter().map(|c| u64::from(c.hlod_triangles)).sum::<u64>(),
        "hlod_impostors": hlod.iter().map(|c| u64::from(c.hlod_impostors)).sum::<u64>(),
    })))
}

fn cell_arg(args: &Args, name: &str) -> Result<Option<CellCoord>, ToolError> {
    let Some(values) = args.opt_array(name)? else {
        return Ok(None);
    };
    let read = |i: usize| {
        values
            .get(i)
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| ToolError::new(format!("`{name}` is [x, z], two whole numbers")))
    };
    if values.len() != 2 {
        return Err(ToolError::new(format!(
            "`{name}` is [x, z], two whole numbers"
        )));
    }
    Ok(Some(CellCoord {
        x: read(0)?,
        z: read(1)?,
    }))
}

fn region(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let region = match (cell_arg(args, "from")?, cell_arg(args, "to")?) {
        (Some(a), Some(b)) => Some((
            CellCoord {
                x: a.x.min(b.x),
                z: a.z.min(b.z),
            },
            CellCoord {
                x: a.x.max(b.x),
                z: a.z.max(b.z),
            },
        )),
        (None, None) => None,
        _ => return Err(ToolError::new("give both `from` and `to`, or neither")),
    };
    let hidden = session.editor_mut().set_loaded_region(region);
    Ok(ToolOutput::json(json!({ "hidden": hidden })))
}

fn bookmark(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let name = args.text("name")?;
    let editor = session.editor_mut();
    let done = match args.text("action")? {
        "add" => {
            failed(editor.add_bookmark(name))?;
            true
        }
        "remove" => failed(editor.remove_bookmark(name))?,
        "go" => editor.go_to_bookmark(name),
        other => {
            return Err(ToolError::new(format!(
                "`action` is add, remove or go, not `{other}`"
            )));
        }
    };
    let names: Vec<String> = editor
        .world_partition()
        .map(|(_, s)| s.bookmarks.into_iter().map(|b| b.name).collect())
        .unwrap_or_default();
    Ok(ToolOutput::json(
        json!({ "bookmarks": names, "done": done }),
    ))
}

fn point(args: &Args) -> Result<Vec3, ToolError> {
    let values = args.array("at")?;
    let read = |i: usize| {
        values
            .get(i)
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .filter(|v| v.is_finite())
            .ok_or_else(|| ToolError::new("`at` is [x, y, z], three numbers"))
    };
    if values.len() != 3 {
        return Err(ToolError::new("`at` is [x, y, z], three numbers"));
    }
    Ok(Vec3::new(read(0)?, read(1)?, read(2)?))
}

fn counts(session: &mut Session, file: &str) -> Value {
    let foliage = session.editor().painted_foliage(file).unwrap_or_default();
    let counts = foliage.counts();
    json!(
        foliage
            .types
            .iter()
            .zip(counts)
            .map(|(t, n)| (t.name.clone(), json!(n)))
            .collect::<serde_json::Map<_, _>>()
    )
}

fn paint(session: &mut Session, args: &Args, erase: bool) -> Result<ToolOutput, ToolError> {
    let file = args.text("file")?.to_owned();
    let at = point(args)?;
    let foliage = failed(session.editor().painted_foliage(&file))?;
    let types = match args.opt_array("types")? {
        None => Vec::new(),
        Some(names) => names
            .iter()
            .map(|n| {
                let name = n
                    .as_str()
                    .ok_or_else(|| ToolError::new("`types` holds names"))?;
                foliage
                    .kind(name)
                    .ok_or_else(|| ToolError::new(format!("`{file}` has no type `{name}`")))
            })
            .collect::<Result<_, _>>()?,
    };
    let brush = FoliageBrush {
        file: file.clone(),
        types,
        radius: args.opt_number("radius")?.unwrap_or(8.0) as f32,
        strength: args.opt_number("strength")?.unwrap_or(1.0) as f32,
        seed: args.opt_int("seed")?.unwrap_or(0) as u64,
    };
    let editor = session.editor_mut();
    let n = match erase {
        true => failed(editor.erase_foliage(at, &brush, None))?,
        false => failed(editor.paint_foliage(at, &brush, None))?,
    };
    editor.end_interaction();
    let key = if erase { "removed" } else { "placed" };
    Ok(ToolOutput::json(
        json!({ key: n, "counts": counts(session, &file) }),
    ))
}

fn fill(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let scene_id = args.int("entity")?;
    let entity = u64::try_from(scene_id)
        .ok()
        .and_then(|id| session.editor().entity_with_scene_id(id))
        .ok_or_else(|| ToolError::new(format!("no entity in this scene has the id {scene_id}")))?;
    let file = session
        .editor()
        .description(entity)
        .and_then(|d| d.foliage_volume)
        .map(|v| v.file)
        .ok_or_else(|| ToolError::new("the entity has no foliage volume"))?;
    let placed = failed(session.editor_mut().fill_foliage_volume(entity))?;
    Ok(ToolOutput::json(
        json!({ "placed": placed, "counts": counts(session, &file) }),
    ))
}
