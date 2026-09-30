//! `rooms.*`: the open scene's rooms and portals, for room and portal culling (ADR 0064).
//!
//! Rooms and portals are the `room` and `portal` sections, laid out with `scene.set_section`
//! like any other; these tools read back how the renderer will join them and what a view
//! would reach, and fit a room to a group -- which is how a level already divided into groups
//! for the visibility switch becomes rooms.

use ackee_editor_core::Editor;
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, failed, maybe};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const POINT: ParamType = ParamType::Array(&ParamType::Number);

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "rooms.layout",
        title: "Rooms and portals",
        summary: "The scene's rooms, and which rooms each portal joins.",
        details: "Rooms and portals are the `room` and `portal` sections (`scene.set_section`). \
                  A portal joins the room its front (+Z) looks into within a metre and the \
                  room behind it; a side with no room is the outside (`null`). A portal with \
                  no room either side, or the same room on both, joins nothing and is listed \
                  in `unjoined`: it culls nothing, which is almost always a portal placed a \
                  little off its wall.",
        permission: Permission::Read,
        params: &[],
        result: "`rooms` (id, centre, half extents in world metres), `portals` (id, centre, \
                 open, front and back room ids, `null` for the outside) and `unjoined` ids.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "rooms.visit",
        title: "What a view reaches",
        summary: "The rooms a camera at a point, looking at another, would draw.",
        details: "Walks from the eye's room out through every open portal in view, as the \
                  renderer does each frame, and reports the rooms reached and the portals \
                  crossed. Everything in a room not reached is left out of that frame; the \
                  outside is always drawn.",
        permission: Permission::Read,
        params: &[
            Param::required("eye", POINT, "Where the camera is, as [x, y, z]"),
            Param::required("target", POINT, "What it looks at, as [x, y, z]"),
            Param::optional(
                "fov",
                ParamType::Number,
                "Vertical field of view in degrees (60 by default)",
            ),
            Param::optional(
                "aspect",
                ParamType::Number,
                "Width over height (16:9 by default)",
            ),
        ],
        result: "`camera_room` (null outside every room), `reached` room ids, `outside` \
                 (whether the walk reached the outside) and `crossed` portal ids.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "rooms.fit",
        title: "Fit a room to a group",
        summary: "Makes an entity's room the box around everything under it.",
        details: "Adds a `room` section to the entity, or replaces its box, so that it holds \
                  the entity's children: in the entity's frame, centred by its offset, pulled \
                  in by `inset` metres on every side (a group that holds its walls is fitted \
                  to their inner faces by their thickness). One undo step.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The group's scene id"),
            Param::optional(
                "inset",
                ParamType::Number,
                "Metres to pull the box in by on every side (0 by default)",
            ),
        ],
        result: "the room written: `half_extents` and `offset`.",
        read_only: false,
        long_running: false,
    },
];

/// The `rooms.*` tools.
#[derive(Debug)]
pub struct RoomTools {
    session: Shared,
}

impl RoomTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for RoomTools {
    fn area(&self) -> &'static str {
        "rooms"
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
            "rooms.layout" => layout(session),
            "rooms.visit" => visit(session, args),
            "rooms.fit" => fit(session, args),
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
    let round = |x: f32| (f64::from(x) * 1000.0).round() / 1000.0;
    json!([round(v.x), round(v.y), round(v.z)])
}

fn id(editor: &Editor, entity: Entity) -> Value {
    maybe(editor.scene_id(entity))
}

fn layout(session: &mut Session) -> Result<ToolOutput, ToolError> {
    let editor = session.editor();
    let layout = editor.room_layout();
    let side = |room: Option<Entity>| room.map_or(Value::Null, |room| id(editor, room));
    Ok(ToolOutput::json(json!({
        "rooms": layout
            .rooms
            .iter()
            .map(|room| json!({
                "id": id(editor, room.entity),
                "center": vec(room.center),
                "half_extents": vec(room.half),
            }))
            .collect::<Vec<_>>(),
        "portals": layout
            .portals
            .iter()
            .map(|portal| json!({
                "id": id(editor, portal.entity),
                "center": vec(portal.center),
                "open": portal.open,
                "front": side(portal.front),
                "back": side(portal.back),
            }))
            .collect::<Vec<_>>(),
        "unjoined": layout
            .unjoined
            .iter()
            .map(|&entity| id(editor, entity))
            .collect::<Vec<_>>(),
    })))
}

fn visit(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let eye = point3(args.array("eye")?, "eye")?;
    let target = point3(args.array("target")?, "target")?;
    if (target - eye).length() < 1e-4 {
        return Err(ToolError::new("`target` is where the eye is"));
    }
    let fov = args.opt_number("fov")?.unwrap_or(60.0) as f32;
    let aspect = args.opt_number("aspect")?.unwrap_or(16.0 / 9.0) as f32;
    let editor = session.editor();
    let sight = editor.rooms_seen_from(eye, target, fov.to_radians(), aspect);
    Ok(ToolOutput::json(compact([
        (
            "camera_room",
            sight
                .camera_room
                .map_or(Value::Null, |room| id(editor, room)),
        ),
        (
            "reached",
            json!(
                sight
                    .reached
                    .iter()
                    .map(|&room| id(editor, room))
                    .collect::<Vec<_>>()
            ),
        ),
        ("outside", json!(sight.outside)),
        (
            "crossed",
            json!(
                sight
                    .crossed
                    .iter()
                    .map(|&portal| id(editor, portal))
                    .collect::<Vec<_>>()
            ),
        ),
    ])))
}

fn fit(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let scene_id = args.int("entity")?;
    let entity = u64::try_from(scene_id)
        .ok()
        .and_then(|id| session.editor().entity_with_scene_id(id))
        .ok_or_else(|| ToolError::new(format!("no entity in this scene has the id {scene_id}")))?;
    let inset = args.opt_number("inset")?.unwrap_or(0.0) as f32;
    let room = failed(session.editor_mut().fit_room_to_children(entity, inset))?;
    Ok(ToolOutput::json(json!({
        "half_extents": room.half_extents,
        "offset": room.offset,
    })))
}
