//! ABI 1.51's calls as graph nodes (ADR 0125), by area.
//!
//! Unlike the older nodes, which call through [`HOST_API`](crate::api::HOST_API)'s `extern "C"`
//! entries in `unsafe` blocks, these call the safe engine function behind each row of
//! `abi_table.rs` directly, through the row's own mode ([`host`], [`parallel`], [`own`]); an
//! out-parameter is the host's own memory ([`ackee_abi_core::Out::to`] and the like). A graph
//! therefore gets exactly what a module's call gets, the decoding of the module's pointers
//! aside, and the nodes add no `unsafe`.

#![allow(dead_code, unused_imports)]

use std::ffi::c_void;

use ackee_ecs::World;
use ackee_reflect::{PropertyValue, TypeDesc};
use ackee_script_api::*;

use crate::api::HostState;
use crate::natives::{Native, results};
use crate::natives_api::{
    Answer, IMPURE, PURE, boolean, color, entity, int, number, out_quat, out_v2, out_v3, quat,
    rect, unsigned, v2, v3, wide,
};
use crate::natives_context::{context, float, target, text, vec};

/// An engine function through the `host` mode: refused in a parallel tick.
pub(crate) fn host<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    crate::api::with_host(host, default, f)
}

/// An engine function through the `parallel` mode.
pub(crate) fn parallel<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    crate::api::with_host_parallel_safe(host, default, f)
}

/// An engine function through the `own(entity)` mode: in a parallel tick, only for the
/// callback's own entity.
pub(crate) fn own<T: Clone>(
    host: *mut c_void,
    entity: AckeeEntity,
    default: T,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    crate::api::with_host_own_entity(host, crate::from_abi_entity(entity), default, f)
}

/// Text an engine function writes through a [`TextOut`](ackee_abi_core::TextOut) answering
/// its whole length, read as a module's SDK reads it: into a buffer, and again into a bigger
/// one when it did not fit.
fn read_text(mut read: impl FnMut(ackee_abi_core::TextOut<'_>) -> usize) -> String {
    let mut buffer = vec![0u8; 64];
    let length = read(ackee_abi_core::TextOut::to(&mut buffer));
    if length > buffer.len() {
        buffer.resize(length, 0);
        let again = read(ackee_abi_core::TextOut::to(&mut buffer));
        buffer.truncate(again.min(length));
    } else {
        buffer.truncate(length);
    }
    String::from_utf8_lossy(&buffer).into_owned()
}

/// Every ABI 1.51 node, area by area, in the order of the table.
pub(crate) fn natives() -> Vec<Native> {
    let mut natives = Vec::new();
    natives.extend(two_d());
    natives
}

// ----- 2D (Phases 58d and 58c) ---------------------------------------------------------------

fn two_d() -> Vec<Native> {
    vec![
        context(
            "skeleton_2d_events",
            PURE,
            &[entity()],
            Some(crate::natives::outputs_struct(
                "skeleton_2d_events",
                &[
                    ("names", TypeDesc::Array(Box::new(TypeDesc::String))),
                    ("kinds", TypeDesc::Array(Box::new(TypeDesc::I32))),
                ],
            )),
            |host, me, args| {
                let who = target(me, &args[0]);
                let count = own(host, who, 0, |state, world| {
                    crate::api_two_d::skeleton2d_event_count(state, world, who)
                });
                let (mut names, mut kinds) = (Vec::new(), Vec::new());
                for index in 0..count {
                    let mut kind = ACKEE_SKELETON_EVENT_EVENT;
                    let mut found = true;
                    let name = read_text(|out| {
                        let length = own(host, who, -1, |state, world| {
                            crate::api_two_d::skeleton2d_event(
                                state,
                                world,
                                who,
                                index,
                                out,
                                ackee_abi_core::OptOut::to(Some(&mut kind)),
                            )
                        });
                        found = length >= 0;
                        usize::try_from(length).unwrap_or(0)
                    });
                    if found {
                        names.push(PropertyValue::String(name));
                        kinds.push(PropertyValue::I32(kind));
                    }
                }
                Ok(Some(results(vec![
                    ("names", PropertyValue::Array(names)),
                    ("kinds", PropertyValue::Array(kinds)),
                ])))
            },
        )
        .at(
            "2D|Skeletons",
            &["skeleton2d_event_count", "skeleton2d_event"],
        ),
        context(
            "set_light_2d_shape",
            IMPURE,
            &[
                entity(),
                ("height", TypeDesc::F32),
                ("softness", TypeDesc::F32),
                ("penetration", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let who = target(me, &args[0]);
                let (height, softness, penetration) =
                    (float(&args[1]), float(&args[2]), float(&args[3]));
                let set = own(host, who, false, |state, world| {
                    crate::api_two_d::light2d_set_shape(
                        state,
                        world,
                        who,
                        height,
                        softness,
                        penetration,
                    )
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("2D|Lights", &["light2d_set_shape"]),
    ]
}
