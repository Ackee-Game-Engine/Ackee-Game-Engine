//! `terrain.*`: making terrains, sculpting and painting them, and moving heightmaps in and
//! out.
//!
//! Sculpting is the editor's own brush: a dab is one touch of it, and a stroke is a line of
//! dabs that becomes one undo step, exactly as dragging the mouse does.

use ackee_editor_core::terrain::{Brush, BrushTool};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, failed, maybe};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const TOOLS_BY_NAME: &[(&str, &str)] = &[
    ("raise", "Raise the ground"),
    ("lower", "Lower the ground"),
    ("smooth", "Move heights toward their neighbours"),
    ("flatten", "Move heights toward where the stroke started"),
    ("noise", "Add smooth value noise"),
    (
        "ramp",
        "A straight slope from the stroke's start to the brush",
    ),
    ("paint", "Add weight to the splat layer `layer`"),
    ("hole", "Cut holes in cells"),
    ("fill_hole", "Fill holes again"),
    ("grass", "Raise the grass density"),
    ("erase_grass", "Lower the grass density"),
    ("trees", "Place trees of tree layer `layer`"),
    ("erase_trees", "Remove trees"),
];

const BRUSH_TOOLS: &[&str] = &[
    "raise",
    "lower",
    "smooth",
    "flatten",
    "noise",
    "ramp",
    "paint",
    "hole",
    "fill_hole",
    "grass",
    "erase_grass",
    "trees",
    "erase_trees",
];

const POINT: ParamType = ParamType::Array(&ParamType::Number);
const POINTS: ParamType = ParamType::Array(&POINT);

/// The brush's settings, shared by `terrain.dab` and `terrain.stroke`.
const BRUSH: &[Param] = &[
    Param::required("tool", ParamType::Enum(BRUSH_TOOLS), "What the brush does"),
    Param::optional(
        "radius",
        ParamType::Number,
        "Metres from the centre to the edge",
    ),
    Param::optional(
        "strength",
        ParamType::Number,
        "0 to 1: how much one dab changes at the centre",
    ),
    Param::optional(
        "hardness",
        ParamType::Number,
        "0 to 1: the share of the radius at full strength",
    ),
    Param::optional(
        "layer",
        ParamType::COUNT,
        "Which splat or tree layer `paint` and `trees` work on",
    ),
    Param::optional("spacing", ParamType::Number, "Metres between trees"),
    Param::optional(
        "noise_size",
        ParamType::Number,
        "Metres across a noise feature",
    ),
    Param::optional(
        "seed",
        ParamType::COUNT,
        "The random pattern for noise and trees",
    ),
];

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "terrain.list",
        title: "Terrains",
        summary: "Lists the scene's terrains with their tiles, size and layers.",
        details: "",
        permission: Permission::Read,
        params: &[],
        result: "one entry per terrain entity with its scene id, name, asset, world size, \
                 height scale and manifest.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "terrain.height",
        title: "Ground height",
        summary: "The ground height of a terrain at a world position.",
        details: "",
        permission: Permission::Read,
        params: &[
            Param::required("entity", ParamType::INT, "The terrain entity's scene id"),
            Param::required("at", POINT, "Where to look, as [x, z] in world space"),
        ],
        result: "the height in metres, or nothing where the terrain has a hole or does not \
                 reach.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "terrain.create",
        title: "Create a terrain",
        summary: "Adds a flat terrain to the scene and writes its asset.",
        details: "The asset lands at `terrain/<name>.terrain.ron` with one `ground` layer.",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "name",
                ParamType::Text,
                "The terrain's name, without a path",
            ),
            Param::optional(
                "tiles",
                ParamType::Array(&ParamType::COUNT),
                "Tiles along X and Z, as [x, z]; one each by default",
            ),
            Param::optional(
                "world_size",
                ParamType::Number,
                "How many metres a tile spans",
            ),
            Param::optional(
                "height_scale",
                ParamType::Number,
                "Metres between the lowest and highest a tile can be",
            ),
        ],
        result: "the new terrain entity's id and name.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "terrain.dab",
        title: "One brush dab",
        summary: "Touches the brush to the terrain once at a world position.",
        details: "Dabs of the same tool on the same terrain join into one stroke until \
                  something else interrupts them; `terrain.stroke` is the usual way in.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The terrain entity's scene id"),
            Param::required("at", POINT, "Where to touch it, as [x, z] in world space"),
            Param::optional(
                "amount",
                ParamType::Number,
                "Scales the brush's strength for this dab; 1 by default",
            ),
            Param::required("brush", ParamType::Object(BRUSH), "The brush"),
        ],
        result: "the terrain and what the brush did.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "terrain.stroke",
        title: "A brush stroke",
        summary: "Drags the brush along a line of points, as one undo step.",
        details: "This is what dragging the mouse across the terrain does: every point is a \
                  dab and the whole stroke undoes at once.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The terrain entity's scene id"),
            Param::required(
                "points",
                POINTS,
                "The path, each point [x, z] in world space",
            ),
            Param::optional(
                "amount",
                ParamType::Number,
                "Scales the brush's strength at each point; 1 by default",
            ),
            Param::required("brush", ParamType::Object(BRUSH), "The brush"),
        ],
        result: "the terrain, how many points were painted and the undo step's label.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "terrain.export_heightmap",
        title: "Export a heightmap",
        summary: "Writes a terrain's heights to a 16-bit PNG under the asset root.",
        details: "",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The terrain entity's scene id"),
            Param::required(
                "path",
                ParamType::Path,
                "Where to write it, under the asset root",
            ),
        ],
        result: "the path written.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "terrain.import_heightmap",
        title: "Import a heightmap",
        summary: "Reads a terrain's heights from an image under the asset root.",
        details: "The image is stretched to the terrain's grid. It is one undo step.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The terrain entity's scene id"),
            Param::required("path", ParamType::Path, "The image, under the asset root"),
        ],
        result: "the path read and the terrain it went into.",
        read_only: false,
        long_running: false,
    },
];

/// The `terrain.*` tools.
#[derive(Debug)]
pub struct TerrainTools {
    session: Shared,
}

impl TerrainTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for TerrainTools {
    fn area(&self) -> &'static str {
        "terrain"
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
            "terrain.list" => Ok(ToolOutput::json(json!({ "terrains": list(session) }))),
            "terrain.height" => height(session, args),
            "terrain.create" => create(session, args),
            "terrain.dab" => paint(session, args, false),
            "terrain.stroke" => paint(session, args, true),
            "terrain.export_heightmap" => heightmap(session, args, true),
            "terrain.import_heightmap" => heightmap(session, args, false),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

fn list(session: &mut Session) -> Vec<Value> {
    let entities = session.editor().terrain_entities();
    entities
        .into_iter()
        .map(|entity| {
            let manifest = session
                .editor_mut()
                .terrain_manifest(entity)
                .ok()
                .and_then(|manifest| serde_json::to_value(&manifest).ok());
            let editor = session.editor();
            let desc = editor.terrain_desc(entity);
            compact([
                ("id", maybe(editor.scene_id(entity))),
                (
                    "name",
                    maybe(editor.description(entity).and_then(|desc| desc.name)),
                ),
                ("asset", maybe(desc.as_ref().map(|desc| desc.asset.clone()))),
                (
                    "worldSize",
                    maybe(desc.as_ref().map(|desc| desc.world_size)),
                ),
                (
                    "heightScale",
                    maybe(desc.as_ref().map(|desc| desc.height_scale)),
                ),
                ("manifest", manifest.unwrap_or(Value::Null)),
            ])
        })
        .collect()
}

/// The terrain entity a scene id names.
fn terrain_of(session: &Session, id: i64) -> Result<Entity, ToolError> {
    let editor = session.editor();
    let entity = u64::try_from(id)
        .ok()
        .and_then(|id| editor.entity_with_scene_id(id))
        .ok_or_else(|| ToolError::new(format!("no entity in this scene has the id {id}")))?;
    if editor.terrain_desc(entity).is_none() {
        return Err(ToolError::new(format!("the entity {id} is not a terrain")));
    }
    Ok(entity)
}

/// A point on the ground, as `[x, z]`.
fn point(values: &[Value], at: &str) -> Result<(f32, f32), ToolError> {
    if values.len() != 2 {
        return Err(ToolError::new(format!("`{at}` is [x, z], two numbers")));
    }
    let read = |index: usize| {
        values[index]
            .as_f64()
            .map(|value| value as f32)
            .ok_or_else(|| ToolError::new(format!("`{at}[{index}]` is not a number")))
    };
    Ok((read(0)?, read(1)?))
}

fn height(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let entity = terrain_of(session, args.int("entity")?)?;
    let (x, z) = point(args.array("at")?, "at")?;
    let height = session.editor_mut().terrain_height(entity, x, z);
    Ok(ToolOutput::json(compact([
        ("at", json!([x, z])),
        ("height", maybe(height)),
    ])))
}

fn create(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let name = args.text("name")?.to_string();
    let tiles = match args.opt_array("tiles")? {
        Some(values) => {
            let (x, z) = point(values, "tiles")?;
            (x.max(0.0) as u32, z.max(0.0) as u32)
        }
        None => (1, 1),
    };
    let world_size = args.opt_number("world_size")?.unwrap_or(256.0) as f32;
    let height_scale = args.opt_number("height_scale")?.unwrap_or(64.0) as f32;
    let entity = failed(session.editor_mut().create_terrain(
        &name,
        tiles,
        world_size,
        height_scale,
    ))?;
    let id = session.editor().scene_id(entity);
    Ok(ToolOutput::json(compact([
        ("id", maybe(id)),
        ("name", json!(name)),
        ("asset", json!(format!("terrain/{name}.terrain.ron"))),
    ])))
}

/// The brush a call describes.
fn brush_of(args: &Args) -> Result<Brush, ToolError> {
    let settings = args
        .object("brush")?
        .ok_or_else(|| ToolError::new("`brush` is required"))?;
    let number = |name: &str, default: f32| {
        settings
            .get(name)
            .and_then(Value::as_f64)
            .map_or(default, |value| value as f32)
    };
    let layer = settings
        .get("layer")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let name = settings
        .get("tool")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::new("`brush.tool` is required"))?;
    let tool = match name {
        "raise" => BrushTool::Raise,
        "lower" => BrushTool::Lower,
        "smooth" => BrushTool::Smooth,
        "flatten" => BrushTool::Flatten,
        "noise" => BrushTool::Noise,
        "ramp" => BrushTool::Ramp,
        "paint" => BrushTool::Paint {
            layer: layer as usize,
        },
        "hole" => BrushTool::Hole,
        "fill_hole" => BrushTool::FillHole,
        "grass" => BrushTool::Grass,
        "erase_grass" => BrushTool::EraseGrass,
        "trees" => BrushTool::Trees { layer: layer as u8 },
        "erase_trees" => BrushTool::EraseTrees,
        other => {
            let names: Vec<String> = TOOLS_BY_NAME
                .iter()
                .map(|(name, what)| format!("`{name}` ({what})"))
                .collect();
            return Err(ToolError::new(format!(
                "`{other}` is not a brush tool; they are {}",
                names.join(", ")
            )));
        }
    };
    let default = Brush::default();
    Ok(Brush {
        tool,
        radius: number("radius", default.radius).max(0.01),
        strength: number("strength", default.strength).clamp(0.0, 1.0),
        hardness: number("hardness", default.hardness).clamp(0.0, 1.0),
        spacing: number("spacing", default.spacing).max(0.01),
        noise_size: number("noise_size", default.noise_size).max(0.01),
        seed: settings
            .get("seed")
            .and_then(Value::as_u64)
            .unwrap_or(default.seed),
    })
}

/// One dab, or a whole stroke: the same brush either way, finished as one undo step.
fn paint(session: &mut Session, args: &Args, stroke: bool) -> Result<ToolOutput, ToolError> {
    let id = args.int("entity")?;
    let entity = terrain_of(session, id)?;
    let brush = brush_of(args)?;
    let amount = args.opt_number("amount")?.unwrap_or(1.0) as f32;
    let points: Vec<(f32, f32)> = if stroke {
        let rows = args.array("points")?;
        if rows.is_empty() {
            return Err(ToolError::new("`points` needs at least one point"));
        }
        rows.iter()
            .enumerate()
            .map(|(index, row)| {
                let values = row
                    .as_array()
                    .ok_or_else(|| ToolError::new(format!("`points[{index}]` is not [x, z]")))?;
                point(values, &format!("points[{index}]"))
            })
            .collect::<Result<_, _>>()?
    } else {
        vec![point(args.array("at")?, "at")?]
    };

    for (x, z) in &points {
        let editor = session.editor_mut();
        failed(editor.terrain_dab(entity, &brush, Vec3::new(*x, 0.0, *z), amount))?;
    }
    // A stroke is one undo step, so it is sealed before the call answers.
    session.editor_mut().end_interaction();
    Ok(ToolOutput::json(json!({
        "entity": id,
        "points": points.len(),
        "undo": brush.tool.label(),
    })))
}

fn heightmap(session: &mut Session, args: &Args, export: bool) -> Result<ToolOutput, ToolError> {
    let id = args.int("entity")?;
    let entity = terrain_of(session, id)?;
    let relative = args.text("path")?.to_string();
    let path = session.asset_path(&relative)?;
    if export && let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| ToolError::new(format!("cannot create `{relative}`: {error}")))?;
    }
    let editor = session.editor_mut();
    failed(if export {
        editor.export_heightmap(entity, &path)
    } else {
        editor.import_heightmap(entity, &path)
    })?;
    editor.end_interaction();
    Ok(ToolOutput::json(json!({
        "entity": id,
        "path": session.asset_name(&path),
    })))
}
