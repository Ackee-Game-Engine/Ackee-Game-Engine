//! ABI 1.22 engine function: debug lines from gameplay.
//!
//! A line goes into the frame's [`DebugLines`], which the engine drains into the renderer's
//! debug lines beside the physics ones at the end of the frame, or drops where the project's
//! `[debug] lines` is off. It is refused in a parallel tick: the queue is the world's.

use crate::api::HostState;
use ackee_ecs::World;

use ackee_scene::{DebugLineRequest, DebugLines};
use ackee_script_api::*;

pub(crate) fn debug_line(
    _: &mut HostState,
    world: &mut World,
    from: AckeeVec3,
    to: AckeeVec3,
    color: Option<AckeeColor>,
    on_top: bool,
) {
    let color = color.map_or([1.0; 4], |c| [c.r, c.g, c.b, c.a]);
    let line = DebugLineRequest {
        from: [from.x, from.y, from.z],
        to: [to.x, to.y, to.z],
        color,
        on_top,
    };
    if !line.from.iter().chain(&line.to).all(|v| v.is_finite()) {
        return;
    }
    if world.resource::<DebugLines>().is_none() {
        world.insert_resource(DebugLines::default());
    }
    world
        .resource_mut::<DebugLines>()
        .expect("inserted above")
        .lines
        .push(line);
}
