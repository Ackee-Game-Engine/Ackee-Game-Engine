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

/// Every ABI 1.51 node, area by area, in the order of the table.
pub(crate) fn natives() -> Vec<Native> {
    #[allow(unused_mut)]
    let mut natives = Vec::new();
    natives
}
