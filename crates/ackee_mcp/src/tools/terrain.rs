//! `terrain.*`: making terrains, sculpting and painting them, and moving heightmaps in and
//! out.
//!
//! Sculpting is the editor's own brush: a dab is one touch of it, and a stroke is a line of
//! dabs that becomes one undo step, exactly as dragging the mouse does.

use ackee_editor_core::terrain::{Brush, BrushTool};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use ackee_engine::terrain::{StackBlend, StackLayer, StackSource};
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
    ToolDesc {
        name: "terrain.layers",
        title: "Terrain layers",
        summary: "Lists or changes a terrain's layer stack.",
        details: "A terrain's tiles are its stack evaluated bottom to top: painted layers, \
                  generator graphs, splines, painting rules and scatters. `list` reads it; \
                  `show`, `hide`, `remove`, `move` (to `to`), `set` (opacity, blend) and \
                  `select` (the paint layer sculpting writes into) change one `layer`; \
                  `start` gives a terrain without a stack a base layer of its tiles; \
                  `collapse` flattens the stack into one. Each change rebuilds the tiles it \
                  touches as one undo step.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The terrain entity's scene id"),
            Param::required(
                "action",
                ParamType::Enum(&[
                    "list", "show", "hide", "remove", "move", "set", "select", "start", "collapse",
                ]),
                "What to do",
            ),
            Param::optional("layer", ParamType::COUNT, "The layer's index, bottom first"),
            Param::optional("to", ParamType::COUNT, "`move`: the new index"),
            Param::optional("opacity", ParamType::Number, "`set`: 0 to 1"),
            Param::optional(
                "blend",
                ParamType::Enum(&["add", "subtract", "max", "min", "alpha"]),
                "`set`: how its heights combine with those below",
            ),
        ],
        result: "the stack (each layer's name, kind, file, visibility, opacity and blend), \
                 the selected layer and the tiles a change rebuilt.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "terrain.generate",
        title: "Generate terrain",
        summary: "Evaluates a `*.terraingen.ron` generator graph into a terrain.",
        details: "The graph becomes a layer of the terrain's stack (the whole stack, for a \
                  terrain without one) and the tiles are rebuilt. `text` writes the graph \
                  first; `seed` changes the seed it was written with. Its nodes: Fbm, Ridged, \
                  Billow, Worley, DomainWarp, Constant; IslandFalloff, Mountain, Crater, \
                  Plateau, Stamp; Add, Subtract, Multiply, Max, Min, Lerp, Mask, Scale; \
                  Terrace, Curve, Blur, Clamp, Level; HydraulicErosion, ThermalErosion, \
                  DropletErosion, Wear, Deposition; FlowAccumulation, RiverCarve; Slope, \
                  Height, Curvature; Biomes.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The terrain entity's scene id"),
            Param::required(
                "graph",
                ParamType::Path,
                "The graph, under the asset root beside or below the terrain",
            ),
            Param::optional("text", ParamType::Text, "The graph's RON, to write first"),
            Param::optional("seed", ParamType::COUNT, "A seed to write into the graph"),
        ],
        result: "the stack and the tiles rebuilt.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "terrain.rules",
        title: "Paint terrain by rule",
        summary: "Paints a terrain's splat layers from slope, height, curvature, flow and biome.",
        details: "The `*.rules.ron` becomes a layer of the stack, painting over the layers \
                  below it; hand painting can go on a layer above. `text` writes it first: \
                  `(rules: [(layer: 3, slope: Some((45.0, 90.0)), blend: 2.0), ...])`.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The terrain entity's scene id"),
            Param::required(
                "rules",
                ParamType::Path,
                "The rules file, under the asset root",
            ),
            Param::optional("text", ParamType::Text, "The rules' RON, to write first"),
        ],
        result: "the stack and the tiles rebuilt.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "terrain.scatter",
        title: "Scatter over terrain",
        summary: "Scatters trees, rocks and props over a terrain by rule.",
        details: "The `*.scatter.ron` becomes a layer of the stack: Poisson-disk points per \
                  cell (or along a spline, or in a box), kept where each layer's slope, \
                  height, biome, splat and tag conditions hold (a layer's `tags` filter by \
                  the scatter's tagged `areas`) and clear of the scatter's `obstacles`. Trees \
                  are written into the tiles (and block the navmesh); with `place_props`, \
                  props are added to the scene under one group entity; with `keep_clear`, the \
                  scene's colliders on the terrain become its obstacles and its tagged \
                  triggers its areas.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The terrain entity's scene id"),
            Param::required(
                "scatter",
                ParamType::Path,
                "The scatter file, under the asset root",
            ),
            Param::optional("text", ParamType::Text, "The scatter's RON, to write first"),
            Param::optional("place_props", ParamType::Bool, "Add the props to the scene"),
            Param::optional(
                "keep_clear",
                ParamType::Bool,
                "Write the scene's colliders on the terrain into the scatter's `obstacles`, \
                 and its tagged triggers into its `areas`, first",
            ),
        ],
        result: "the stack, the tiles rebuilt, the number of trees and props, and the group \
                 entity's scene id when props were placed.",
        read_only: false,
        long_running: true,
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
            "terrain.layers" => layers(session, args),
            "terrain.generate" => stacked(session, args, "graph"),
            "terrain.rules" => stacked(session, args, "rules"),
            "terrain.scatter" => stacked(session, args, "scatter"),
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

fn stack_json(stack: &[StackLayer]) -> Value {
    Value::Array(
        stack
            .iter()
            .map(|layer| {
                let (kind, file) = match &layer.source {
                    StackSource::Paint { tiles } => {
                        ("paint", json!(format!("{} tiles", tiles.len())))
                    }
                    StackSource::Generator { graph } => ("generator", json!(graph)),
                    StackSource::Spline { spline } => ("spline", json!(spline)),
                    StackSource::Rules { rules } => ("rules", json!(rules)),
                    StackSource::Scatter { scatter } => ("scatter", json!(scatter)),
                    StackSource::Water { body, .. } => ("water", json!(body)),
                };
                json!({
                    "name": layer.name,
                    "kind": kind,
                    "file": file,
                    "visible": layer.visible,
                    "opacity": layer.opacity,
                    "blend": layer.blend.label().to_ascii_lowercase(),
                })
            })
            .collect(),
    )
}

fn layers(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let entity = terrain_of(session, args.int("entity")?)?;
    let action = args.text("action")?.to_owned();
    let editor = session.editor_mut();
    let mut stack = failed(editor.terrain_stack(entity))?;
    let index = || -> Result<usize, ToolError> {
        let index = args
            .opt_int("layer")?
            .ok_or_else(|| ToolError::new(format!("`{action}` needs `layer`")))?
            as usize;
        if index >= stack.len() {
            return Err(ToolError::new(format!(
                "the stack has {} layers; there is no layer {index}",
                stack.len()
            )));
        }
        Ok(index)
    };
    let mut rebuilt = Vec::new();
    match action.as_str() {
        "list" => {}
        "select" => {
            let i = index()?;
            editor.select_terrain_layer(Some(i));
        }
        "start" => failed(editor.start_terrain_stack(entity))?,
        "collapse" => failed(editor.collapse_terrain_stack(entity))?,
        "show" | "hide" | "remove" | "move" | "set" => {
            let i = index()?;
            match action.as_str() {
                "show" => stack[i].visible = true,
                "hide" => stack[i].visible = false,
                "remove" => {
                    stack.remove(i);
                }
                "move" => {
                    let to =
                        (args.opt_int("to")?.unwrap_or(0).max(0) as usize).min(stack.len() - 1);
                    let layer = stack.remove(i);
                    stack.insert(to, layer);
                }
                _ => {
                    if let Some(opacity) = args.opt_number("opacity")? {
                        stack[i].opacity = (opacity as f32).clamp(0.0, 1.0);
                    }
                    if let Some(blend) = args.opt_text("blend")? {
                        stack[i].blend = StackBlend::ALL
                            .into_iter()
                            .find(|b| b.label().eq_ignore_ascii_case(blend))
                            .unwrap_or_default();
                    }
                }
            }
            let label = format!("Terrain layer: {action}");
            rebuilt = failed(editor.set_terrain_stack(entity, stack, &label))?;
        }
        other => return Err(ToolError::new(format!("`{other}` is not a layer action"))),
    }
    editor.end_interaction();
    let stack = failed(editor.terrain_stack(entity))?;
    Ok(ToolOutput::json(compact([
        ("stack", stack_json(&stack)),
        ("selected", maybe(editor.selected_terrain_layer())),
        ("rebuilt", json!(rebuilt.len())),
    ])))
}

/// `terrain.generate`, `terrain.rules` and `terrain.scatter`: the file (written first from
/// `text`) becomes a layer of the stack, or the existing layer naming it is rebuilt.
fn stacked(session: &mut Session, args: &Args, param: &str) -> Result<ToolOutput, ToolError> {
    let entity = terrain_of(session, args.int("entity")?)?;
    let relative = args.text(param)?.to_owned();
    let path = session.asset_path(&relative)?;
    if let Some(text) = args.opt_text("text")? {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ToolError::new(format!("cannot create `{relative}`: {e}")))?;
        }
        std::fs::write(&path, text)
            .map_err(|e| ToolError::new(format!("cannot write `{relative}`: {e}")))?;
    }
    if param == "scatter" && args.bool("keep_clear", false)? {
        let found = failed(session.editor_mut().terrain_obstacles(entity))?;
        let areas = failed(session.editor_mut().terrain_tag_areas(entity))?;
        let text = std::fs::read_to_string(&path)
            .map_err(|e| ToolError::new(format!("cannot read `{relative}`: {e}")))?;
        let mut scatter = ackee_engine::terragen::scatter::Scatter::parse(&text)
            .map_err(|e| ToolError::new(format!("`{relative}`: {e}")))?;
        scatter.obstacles = found;
        scatter.areas = areas;
        std::fs::write(&path, scatter.to_ron())
            .map_err(|e| ToolError::new(format!("cannot write `{relative}`: {e}")))?;
    }
    if param == "graph"
        && let Some(seed) = args.opt_int("seed")?
    {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| ToolError::new(format!("cannot read `{relative}`: {e}")))?;
        let mut graph = ackee_engine::terragen::graph::Graph::parse(&text)
            .map_err(|e| ToolError::new(format!("`{relative}`: {e}")))?;
        graph.seed = seed.max(0) as u32;
        std::fs::write(&path, graph.to_ron())
            .map_err(|e| ToolError::new(format!("cannot write `{relative}`: {e}")))?;
    }
    let editor = session.editor_mut();
    let desc = editor
        .terrain_desc(entity)
        .ok_or_else(|| ToolError::new("the entity is not a terrain"))?;
    let manifest_dir = editor
        .asset_root()
        .join(&desc.asset)
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    let file = path
        .strip_prefix(&manifest_dir)
        .map_err(|_| {
            ToolError::new(format!(
                "`{relative}` must be beside or below the terrain's manifest `{}`",
                desc.asset
            ))
        })?
        .to_string_lossy()
        .replace('\\', "/");
    let source = match param {
        "graph" => StackSource::Generator { graph: file },
        "rules" => StackSource::Rules { rules: file },
        _ => StackSource::Scatter { scatter: file },
    };
    let mut stack = failed(editor.terrain_stack(entity))?;
    let rebuilt = if stack.iter().any(|l| l.source == source) {
        failed(editor.rebuild_terrain_stack(entity))?
    } else if stack.is_empty() && param == "graph" {
        let layer = StackLayer {
            name: "Generator".into(),
            visible: true,
            opacity: 1.0,
            blend: StackBlend::Alpha,
            source,
        };
        stack.push(layer);
        failed(editor.set_terrain_stack(entity, stack, "Generate terrain"))?
    } else {
        let name = match param {
            "graph" => "Generator",
            "rules" => "Rules",
            _ => "Scatter",
        };
        let layer = StackLayer {
            name: name.into(),
            visible: true,
            opacity: 1.0,
            blend: StackBlend::Alpha,
            source,
        };
        failed(editor.add_terrain_layer(entity, layer, None))?
    };
    editor.end_interaction();
    let stack = failed(editor.terrain_stack(entity))?;
    let mut out = vec![
        ("stack", stack_json(&stack)),
        ("rebuilt", json!(rebuilt.len())),
    ];
    if param == "scatter" {
        let trees: usize = (0..desc_tiles(editor, entity).1)
            .flat_map(|z| (0..desc_tiles(editor, entity).0).map(move |x| (x, z)))
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|(x, z)| editor.terrain_tile(entity, x, z).ok())
            .map(|tile| tile.trees().len())
            .sum();
        out.push(("trees", json!(trees)));
        let props = failed(editor.terrain_scatter_props(entity))?;
        out.push(("props", json!(props.len())));
        if args.bool("place_props", false)? && !props.is_empty() {
            let group = failed(editor.place_scatter_props(entity, &props))?;
            out.push(("group", maybe(editor.scene_id(group))));
        }
    }
    Ok(ToolOutput::json(compact(out)))
}

fn desc_tiles(editor: &mut ackee_editor_core::Editor, entity: Entity) -> (u32, u32) {
    editor
        .terrain_manifest(entity)
        .map_or((0, 0), |manifest| manifest.tiles)
}
