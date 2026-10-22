//! Water (ABI 1.35, Phase 52): the surface over a point, how deep it is and how it flows; a
//! floating body's settings; and whether something is in the water.
//!
//! The water is computed on the CPU from position, time and seed, so every machine sees the
//! same surface on the same tick. On an engine older than 1.35 every call answers `None` or
//! `false`.

use ackee_script_api::*;

use crate::{Context, Entity, Vec3};

impl Context<'_> {
    /// Whether the host has the ABI 1.35 calls.
    pub fn has_water(&self) -> bool {
        self.api().abi_minor >= ACKEE_WATER_MINOR
    }

    fn water_float(
        &self,
        call: unsafe extern "C" fn(*mut std::ffi::c_void, f32, f32, *mut f32) -> bool,
        at: Vec3,
    ) -> Option<f32> {
        if !self.has_water() {
            return None;
        }
        let mut out = 0.0;
        // SAFETY: `out` is writable.
        unsafe { call(self.raw.host, at.x, at.z, &mut out) }.then_some(out)
    }

    /// The water's surface height over a point (its Y is ignored), waves included.
    pub fn water_height_at(&self, at: Vec3) -> Option<f32> {
        self.water_float(self.api().water_height_at, at)
    }

    /// How deep the water is over a point: its surface above the ground under it.
    pub fn water_depth_at(&self, at: Vec3) -> Option<f32> {
        self.water_float(self.api().water_depth_at, at)
    }

    /// The water's velocity at its surface over a point: a river's flow and the waves' orbit.
    pub fn water_flow_at(&self, at: Vec3) -> Option<Vec3> {
        if !self.has_water() {
            return None;
        }
        let mut out = AckeeVec3::default();
        // SAFETY: `out` is writable.
        unsafe { (self.api().water_flow_at)(self.raw.host, at.x, at.z, &mut out) }
            .then(|| Vec3::new(out.x, out.y, out.z))
    }

    /// Changes a floating body's water density (kg/m³) and drags. Whether it floats.
    pub fn set_buoyancy(
        &mut self,
        entity: Entity,
        density: f32,
        linear_drag: f32,
        angular_drag: f32,
    ) -> bool {
        // SAFETY: plain values.
        self.has_water()
            && unsafe {
                (self.api().buoyancy_set)(
                    self.raw.host,
                    entity.0,
                    density,
                    linear_drag,
                    angular_drag,
                )
            }
    }

    /// Whether an entity is in the water: swimming, floating, or under the surface.
    pub fn in_water(&self, entity: Entity) -> bool {
        // SAFETY: a plain value.
        self.has_water() && unsafe { (self.api().in_water)(self.raw.host, entity.0) }
    }
}
