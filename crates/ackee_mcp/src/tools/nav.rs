//! `nav.*`: baking the scene's navigation and asking it for paths and points (Phase 27).
//!
//! The navigation's settings are the scene's `environment.navigation` (set with
//! `scene.set_environment`), and its links and areas are the `nav_link` and `nav_area`
//! sections (set with `scene.set_section`), so a level is laid out with the scene tools and
//! these only bake it and look at the result. A bake writes `<scene>.nav` beside the scene —
//! the file the player loads — and changes nothing in the scene or its undo history.

use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use ackee_engine::nav::{LinkKind, POINT_LINK};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, failed, maybe};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const POINT: ParamType = ParamType::Array(&ParamType::Number);
const QUERIES: &[&str] = &["nearest", "height", "raycast", "random"];

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "nav.bake",
        title: "Bake navigation",
        summary: "Bakes the scene's navigation meshes and writes them beside the scene.",
        details: "Reads `environment.navigation` (agent types and bake settings), every static \
                  collider, the terrain and the `nav_area` and `nav_link` sections, exactly as \
                  the player does when it loads the scene, and writes `<scene>.nav`, which the \
                  player uses while the scene's colliders and settings still match it. The \
                  other `nav.*` tools answer from the latest bake. Nothing in the scene \
                  changes and nothing goes into the undo history.",
        permission: Permission::Edit,
        params: &[],
        result: "per agent type its polygons and tiles (a flying type has a grid: zero of \
                 each), the milliseconds it took, the file written, its size and its hash.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "nav.path",
        title: "Find a path",
        summary: "The path an agent type would walk between two points.",
        details: "Both ends are snapped to the mesh near them. A path that cannot reach its \
                  goal ends as near as it gets and is `partial`. A point where an off-mesh \
                  link starts names the link's kind and, for a `nav_link`, its entity; the \
                  next point is where the link lands. Bakes first if nothing is baked yet.",
        permission: Permission::Read,
        params: &[
            Param::required("agent", ParamType::Text, "The agent type's name"),
            Param::required("from", POINT, "The start, as [x, y, z]"),
            Param::required("to", POINT, "The goal, as [x, y, z]"),
        ],
        result: "`points` (each `at` [x, y, z], with `link` {kind, entity} where a link \
                 starts), `partial` and `length`, or nothing when the start is nowhere near the \
                 mesh.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "nav.query",
        title: "Ask the navigation",
        summary: "The nearest point on the mesh, the floor height, a walk along the floor or a random point.",
        details: "`nearest` snaps `at` to the mesh within `extents` (half-sizes, 2 m by \
                  default). `height` is the floor under `at` nearest its height. `raycast` walks \
                  the floor from `at` towards `to` and reports the wall it meets. `random` is a \
                  reachable point within `radius` of `at`, the same for the same `seed`. Bakes \
                  first if nothing is baked yet.",
        permission: Permission::Read,
        params: &[
            Param::required("agent", ParamType::Text, "The agent type's name"),
            Param::required("query", ParamType::Enum(QUERIES), "What to ask"),
            Param::required("at", POINT, "The point asked about, as [x, y, z]"),
            Param::optional("to", POINT, "Where a raycast walks to"),
            Param::optional("extents", POINT, "Half-sizes of the box `nearest` looks in"),
            Param::optional(
                "radius",
                ParamType::Number,
                "How far `random` looks, in metres",
            ),
            Param::optional("seed", ParamType::COUNT, "Which random point"),
        ],
        result: "`point` for nearest and random, `height` for height, and for raycast `hit`, \
                 with `point`, `normal` and `fraction` where it met a wall.",
        read_only: true,
        long_running: false,
    },
];

/// The `nav.*` tools.
#[derive(Debug)]
pub struct NavTools {
    session: Shared,
}

impl NavTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for NavTools {
    fn area(&self) -> &'static str {
        "nav"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        let mut session = self.session.borrow_mut();
        let session = &mut session;
        match desc.name {
            "nav.bake" => bake(session, ctx),
            "nav.path" => path(session, args),
            "nav.query" => query(session, args),
            other => Err(ToolError::new(format!("unknown tool `{other}`"))),
        }
    }
}

fn point3(values: &[Value], at: &str) -> Result<Vec3, ToolError> {
    if values.len() != 3 {
        return Err(ToolError::new(format!(
            "`{at}` is [x, y, z], three numbers"
        )));
    }
    let read = |index: usize| {
        values[index]
            .as_f64()
            .map(|value| value as f32)
            .filter(|value| value.is_finite())
            .ok_or_else(|| ToolError::new(format!("`{at}[{index}]` is not a number")))
    };
    Ok(Vec3::new(read(0)?, read(1)?, read(2)?))
}

fn vec(v: Vec3) -> Value {
    json!([v.x, v.y, v.z])
}

fn bake(session: &mut Session, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
    ctx.step("baking the navigation");
    let summary = failed(session.editor_mut().bake_navigation())?;

    let agents: Vec<Value> = summary
        .agents
        .iter()
        .map(|(name, polys, tiles)| json!({ "agent": name, "polygons": polys, "tiles": tiles }))
        .collect();
    Ok(ToolOutput::json(compact([
        ("agents", Value::Array(agents)),
        ("millis", json!((summary.millis * 10.0).round() / 10.0)),
        (
            "file",
            maybe(summary.file.as_ref().map(|f| f.display().to_string())),
        ),
        ("bytes", json!(summary.bytes)),
        ("hash", json!(format!("{:016x}", summary.hash))),
    ])))
}

fn path(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let agent = args.text("agent")?.to_owned();
    let from = point3(args.array("from")?, "from")?;
    let to = point3(args.array("to")?, "to")?;
    let editor = session.editor_mut();
    let Some(path) = failed(editor.nav_path(&agent, from, to))? else {
        return Ok(ToolOutput::json(json!({ "points": [] })));
    };
    let points: Vec<Value> = path
        .points
        .iter()
        .map(|p| {
            let link = (p.flags & POINT_LINK != 0)
                .then_some(p.link)
                .flatten()
                .map(|(kind, id)| {
                    let entity = (id != 0)
                        .then(|| editor.scene_id(Entity::from_bits(id)))
                        .flatten();
                    compact([("kind", json!(kind_name(kind))), ("entity", maybe(entity))])
                });
            compact([("at", vec(p.pos)), ("link", link.unwrap_or(Value::Null))])
        })
        .collect();
    let length: f32 = path
        .points
        .windows(2)
        .map(|w| (w[1].pos - w[0].pos).length())
        .sum();
    Ok(ToolOutput::json(json!({
        "points": points,
        "partial": path.partial,
        "length": (length * 1000.0).round() / 1000.0,
    })))
}

fn kind_name(kind: LinkKind) -> &'static str {
    kind.name()
}

fn query(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let agent = args.text("agent")?.to_owned();
    let at = point3(args.array("at")?, "at")?;
    let editor = session.editor_mut();
    match args.text("query")? {
        "nearest" => {
            let extents = match args.opt_array("extents")? {
                Some(values) => point3(values, "extents")?.abs(),
                None => Vec3::splat(2.0),
            };
            let point = failed(editor.nav_nearest(&agent, at, extents))?;
            Ok(ToolOutput::json(compact([(
                "point",
                maybe(point.map(vec)),
            )])))
        }
        "height" => {
            let height = failed(editor.nav_height(&agent, at))?;
            Ok(ToolOutput::json(compact([("height", maybe(height))])))
        }
        "raycast" => {
            let to = point3(
                args.opt_array("to")?
                    .ok_or_else(|| ToolError::new("a raycast needs `to`"))?,
                "to",
            )?;
            let hit = failed(editor.nav_raycast(&agent, at, to))?;
            Ok(ToolOutput::json(match hit {
                Some(hit) if hit.hit => json!({
                    "hit": true,
                    "point": vec(hit.point),
                    "normal": vec(hit.normal),
                    "fraction": hit.t,
                }),
                Some(_) => json!({ "hit": false }),
                None => json!({ "hit": false, "offMesh": true }),
            }))
        }
        "random" => {
            let radius = args.opt_number("radius")?.unwrap_or(5.0) as f32;
            let seed = args.opt_int("seed")?.unwrap_or(0).max(0) as u64;
            let point = failed(editor.nav_random_point(&agent, at, radius, seed))?;
            Ok(ToolOutput::json(compact([(
                "point",
                maybe(point.map(vec)),
            )])))
        }
        other => Err(ToolError::new(format!("unknown query `{other}`"))),
    }
}
