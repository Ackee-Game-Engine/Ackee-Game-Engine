//! `water.*` (Phase 52h): bodies of water made from the preset library, and changed.

use ackee_engine::core::math::Vec3;
use ackee_engine::water_core::presets::{PRESETS, preset};
use ackee_engine::water_core::{Shape, WaterBody};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, failed, maybe};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const POINT: ParamType = ParamType::Array(&ParamType::Number);
const POINTS: ParamType = ParamType::Array(&POINT);

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "water.create",
        title: "Create water",
        summary: "Adds a body of water to the scene from a preset and a shape.",
        details: "Writes `water/<name>.water.ron` and places it. The presets: calm_lake, \\
                  harbour, open_ocean and mountain_stream. The shape: `ocean` (everywhere), \\
                  `lake` (`points` as [x, z], a closed outline), `river` (`points` as \\
                  [x, level, z] along it, with `width`) or `custom` (`points` as two corners). \\
                  `text` writes a whole `*.water.ron` instead. One undo step for the file, one \\
                  for the entity.",
        permission: Permission::Edit,
        params: &[
            Param::required("name", ParamType::Text, "The body's name, without a path"),
            Param::optional("preset", ParamType::Enum(&PRESETS), "What kind of water"),
            Param::optional(
                "shape",
                ParamType::Enum(&["ocean", "lake", "river", "custom"]),
                "Its shape",
            ),
            Param::optional("points", POINTS, "The shape's points, in the body's space"),
            Param::optional("width", ParamType::Number, "A river's width, metres"),
            Param::optional("level", ParamType::Number, "The rest level, metres"),
            Param::optional("at", POINT, "Where the entity stands, [x, y, z]"),
            Param::optional(
                "text",
                ParamType::Text,
                "A whole `*.water.ron` to use instead",
            ),
        ],
        result: "the entity's scene id and the file written.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "water.set",
        title: "Change water",
        summary: "Changes a body of water's level, depth, waves or colours.",
        details: "Each given value replaces the file's; `text` replaces the whole file. One undo \\
                  step; what floats on it and what is drawn follow.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The water entity's scene id"),
            Param::optional("level", ParamType::Number, "The rest level, metres"),
            Param::optional("depth", ParamType::Number, "How deep it carves, metres"),
            Param::optional(
                "wind_speed",
                ParamType::Number,
                "The wind making its waves, m/s (0: still)",
            ),
            Param::optional(
                "wind_direction",
                ParamType::Number,
                "Degrees from +X towards +Z the waves travel",
            ),
            Param::optional(
                "choppiness",
                ParamType::Number,
                "0 (sine waves) to 1 (sharp crests)",
            ),
            Param::optional("flow_speed", ParamType::Number, "A river's flow, m/s"),
            Param::optional(
                "text",
                ParamType::Text,
                "A whole `*.water.ron` to use instead",
            ),
        ],
        result: "the body as it now is.",
        read_only: false,
        long_running: false,
    },
];

/// The `water.*` tools.
#[derive(Debug)]
pub struct WaterTools {
    session: Shared,
}

impl WaterTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for WaterTools {
    fn area(&self) -> &'static str {
        "water"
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
            "water.create" => create(&mut session, args),
            "water.set" => set(&mut session, args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

fn numbers(value: &Value, n: usize, what: &str) -> Result<Vec<f32>, ToolError> {
    let list = value
        .as_array()
        .ok_or_else(|| ToolError::new(format!("`{what}` is a list of numbers")))?;
    if list.len() != n {
        return Err(ToolError::new(format!("`{what}` has {n} numbers")));
    }
    list.iter()
        .map(|v| {
            v.as_f64()
                .map(|f| f as f32)
                .ok_or_else(|| ToolError::new(format!("`{what}` is a list of numbers")))
        })
        .collect()
}

fn shape(args: &Args) -> Result<Shape, ToolError> {
    let points = args.opt_array("points")?.unwrap_or(&[]);
    match args.opt_text("shape")?.unwrap_or("ocean") {
        "ocean" => Ok(Shape::Ocean),
        "lake" => Ok(Shape::Lake {
            shore: points
                .iter()
                .map(|p| numbers(p, 2, "points").map(|v| [v[0], v[1]]))
                .collect::<Result<_, _>>()?,
        }),
        "river" => Ok(Shape::River {
            points: points
                .iter()
                .map(|p| numbers(p, 3, "points").map(|v| [v[0], v[1], v[2]]))
                .collect::<Result<_, _>>()?,
            width: args.opt_number("width")?.unwrap_or(8.0) as f32,
        }),
        "custom" => {
            let corners: Vec<Vec<f32>> = points
                .iter()
                .map(|p| numbers(p, 2, "points"))
                .collect::<Result<_, _>>()?;
            let [a, b] = corners.as_slice() else {
                return Err(ToolError::new(
                    "a custom body's `points` are its two corners",
                ));
            };
            Ok(Shape::Custom {
                min: [a[0].min(b[0]), a[1].min(b[1])],
                max: [a[0].max(b[0]), a[1].max(b[1])],
            })
        }
        other => Err(ToolError::new(format!("`{other}` is not a shape"))),
    }
}

fn create(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let name = args.text("name")?.to_owned();
    let mut body = match args.opt_text("text")? {
        Some(text) => WaterBody::parse(text).map_err(ToolError::new)?,
        None => {
            let preset_name = args.opt_text("preset")?.unwrap_or("calm_lake");
            preset(preset_name, shape(args)?)
                .ok_or_else(|| ToolError::new(format!("`{preset_name}` is not a preset")))?
        }
    };
    if let Some(level) = args.opt_number("level")? {
        body.level = level as f32;
    }
    let at = match args.opt_array("at")? {
        Some(values) => {
            let v = numbers(&Value::Array(values.to_vec()), 3, "at")?;
            Vec3::new(v[0], v[1], v[2])
        }
        None => Vec3::ZERO,
    };
    let editor = session.editor_mut();
    let entity = failed(editor.create_water(&name, &body, at))?;
    editor.end_interaction();
    let id = session.editor().scene_id(entity);
    Ok(ToolOutput::json(compact([
        ("id", maybe(id)),
        ("asset", json!(format!("water/{name}.water.ron"))),
    ])))
}

fn set(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let id = args.int("entity")?;
    let editor = session.editor_mut();
    let entity = u64::try_from(id)
        .ok()
        .and_then(|id| editor.entity_with_scene_id(id))
        .ok_or_else(|| ToolError::new(format!("no entity in this scene has the id {id}")))?;
    let (_, mut body) = editor
        .water_body(entity)
        .ok_or_else(|| ToolError::new(format!("the entity {id} is not a body of water")))?;
    if let Some(text) = args.opt_text("text")? {
        body = WaterBody::parse(text).map_err(ToolError::new)?;
    }
    if let Some(level) = args.opt_number("level")? {
        body.level = level as f32;
    }
    if let Some(depth) = args.opt_number("depth")? {
        body.depth = depth as f32;
    }
    if let Some(flow) = args.opt_number("flow_speed")? {
        body.flow_speed = flow as f32;
    }
    let wind = args.opt_number("wind_speed")?;
    let direction = args.opt_number("wind_direction")?;
    let chop = args.opt_number("choppiness")?;
    if wind.is_some() || direction.is_some() || chop.is_some() {
        let mut waves = body.waves.unwrap_or_default();
        if let Some(w) = wind {
            waves.wind_speed = w as f32;
        }
        if let Some(d) = direction {
            waves.direction = d as f32;
        }
        if let Some(c) = chop {
            waves.choppiness = (c as f32).clamp(0.0, 1.0);
        }
        body.waves = (waves.wind_speed > 0.0).then_some(waves);
    }
    failed(editor.set_water(entity, &body, None))?;
    editor.end_interaction();
    Ok(ToolOutput::json(
        json!({ "entity": id, "body": body.to_ron() }),
    ))
}
