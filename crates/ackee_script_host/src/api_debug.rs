//! ABI 1.22 engine function: debug lines from gameplay.
//!
//! A line goes into the frame's [`DebugLines`], which the engine drains into the renderer's
//! debug lines beside the physics ones at the end of the frame, or drops where the project's
//! `[debug] lines` is off. It is refused in a parallel tick: the queue is the world's.

use std::ffi::c_void;

use ackee_scene::{DebugLineRequest, DebugLines};
use ackee_script_api::*;

use crate::api::with_host;

pub(crate) unsafe extern "C" fn debug_line(
    host: *mut c_void,
    from: *const AckeeVec3,
    to: *const AckeeVec3,
    color: *const AckeeColor,
    on_top: bool,
) {
    // SAFETY: the module passes null or readable values.
    let (Some(from), Some(to)) = (unsafe { from.as_ref() }, unsafe { to.as_ref() }) else {
        return;
    };
    // SAFETY: as above.
    let color = unsafe { color.as_ref() }.map_or([1.0; 4], |c| [c.r, c.g, c.b, c.a]);
    let line = DebugLineRequest {
        from: [from.x, from.y, from.z],
        to: [to.x, to.y, to.z],
        color,
        on_top,
    };
    if !line.from.iter().chain(&line.to).all(|v| v.is_finite()) {
        return;
    }
    with_host(host, (), |_, world| {
        if world.resource::<DebugLines>().is_none() {
            world.insert_resource(DebugLines::default());
        }
        world
            .resource_mut::<DebugLines>()
            .expect("inserted above")
            .lines
            .push(line);
    });
}
