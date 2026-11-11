//! Splines at run time (ABI 1.51, Phase 78b): the curve of an entity's `spline` section, for
//! gameplay that follows a road, a rail or a patrol path.
//!
//! The editor bakes a spline into a bent mesh and instances; the engine keeps the curve too.
//! It is asked of in the world, through the entity's transform: distances are world metres
//! along it. On an older host every call answers `None`.

use ackee_script_api::*;

use crate::{Context, Entity, Vec3};

/// Where along a spline, and which way is which there ([`Context::spline_at`]): upright in
/// the world, turned about `forward` by the points' roll.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SplineFrame {
    pub position: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

fn vec3(v: AckeeVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

impl Context<'_> {
    /// Whether the host has the ABI 1.51 spline calls.
    pub fn has_splines(&self) -> bool {
        self.api().abi_minor >= ACKEE_SPLINES_MINOR
    }

    /// The frame `distance` metres along `entity`'s spline (clamped to its ends, or wrapped
    /// round a closed one), in the world. `None` for an entity without a spline, a distance
    /// that is not finite, and on an older host.
    pub fn spline_at(&self, entity: Entity, distance: f32) -> Option<SplineFrame> {
        if !self.has_splines() {
            return None;
        }
        let mut out = AckeeSplineFrame::default();
        host_call!(self, spline_sample, entity.0, distance, &mut out).then(|| SplineFrame {
            position: vec3(out.position),
            forward: vec3(out.forward),
            right: vec3(out.right),
            up: vec3(out.up),
        })
    }

    /// `entity`'s spline's length in world metres; `None` for an entity without one and on an
    /// older host.
    pub fn spline_length(&self, entity: Entity) -> Option<f32> {
        if !self.has_splines() {
            return None;
        }
        let length = host_call!(self, spline_length, entity.0);
        (length >= 0.0).then_some(length)
    }

    /// How far along `entity`'s spline (world metres from its start) the point of it nearest
    /// `point` is; `None` for an entity without one and on an older host.
    pub fn spline_nearest(&self, entity: Entity, point: Vec3) -> Option<f32> {
        if !self.has_splines() {
            return None;
        }
        let point = AckeeVec3 {
            x: point.x,
            y: point.y,
            z: point.z,
        };
        let distance = host_call!(self, spline_nearest, entity.0, point);
        (distance >= 0.0).then_some(distance)
    }
}
