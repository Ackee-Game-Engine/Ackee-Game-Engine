//! Water that fills ground, rises, drains and changes while the game runs (ABI 1.61, ADR 0161).
//!
//! - [`Context::water_fill`] pours water onto a terrain at a point. It finds its own outline:
//!   it runs to the lowest ground it can reach and rises to the level asked for, and when the
//!   ground is dug or dammed it follows.
//! - [`Context::water_set_level`] raises or drains any body, one a scene placed too.
//! - [`Context::water_set_look`] gives it another colour and clearness: mud, algae, a spill.
//! - [`Context::water_add_inflow`] shows water pouring into it from a pipe or a breach.
//! - [`Context::water_keep_out`] holds the sea back from ground that is to be dug and stay dry.
//!
//! A body is an entity with the [`WaterBody`](crate::WaterBody) query term, and what is in water
//! wears [`InWater`](crate::InWater), with the events `water.Enter` and `water.Exit` carrying a
//! [`WaterEvent`](crate::WaterEvent). The calls of ABI 1.35, such as
//! [`Context::water_height_at`], answer for all of it from the next fixed step. Nothing of it is
//! saved. On an older host every call answers `false` or `None` and does nothing.

use ackee_script_api::*;

use crate::{Color, Context, Entity, Vec3};

fn raw(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

fn some(entity: AckeeEntity) -> Option<Entity> {
    (entity != AckeeEntity::default()).then_some(Entity(entity))
}

impl Context<'_> {
    /// Whether the host has the ABI 1.61 water calls.
    pub fn has_water_bodies(&self) -> bool {
        self.api().abi_minor >= ACKEE_WATER_BODIES_MINOR
    }

    /// Pours water onto a terrain at `point`, rising at `rate` metres a second until it stands at
    /// the world height `level`; at once with a rate of 0. Past a ridge it tops, the next hollow
    /// fills before the whole rises on. It rises no higher than where it would run off into the
    /// sea. In water already poured, it sends that body to `level` and answers it.
    ///
    /// `None` off every terrain, over a hole, under a scene's water, where the ground is not
    /// below `level`, for a value that is not finite or a negative rate, and on an older host.
    pub fn water_fill(&mut self, point: Vec3, level: f32, rate: f32) -> Option<Entity> {
        if !self.has_water_bodies() {
            return None;
        }
        some(host_call!(self, water_fill, raw(point), level, rate))
    }

    /// Sends a body to another level at `rate` metres a second, at once with a rate of 0. False
    /// for a river and for an entity that is no water.
    pub fn water_set_level(&mut self, body: Entity, level: f32, rate: f32) -> bool {
        self.has_water_bodies() && host_call!(self, water_set_level, body.0, level, rate)
    }

    /// The level a body stands at now, without waves. `None` for a river and for an entity that
    /// is no water.
    pub fn water_level_of(&self, body: Entity) -> Option<f32> {
        if !self.has_water_bodies() {
            return None;
        }
        let mut out = 0.0;
        host_call!(self, water_level_of, body.0, &mut out).then_some(out)
    }

    /// Changes what a body looks like: its colour, each channel 0 to 1, and the metres of it
    /// through which almost nothing is seen.
    pub fn water_set_look(&mut self, body: Entity, color: Color, clarity: f32) -> bool {
        let color = AckeeColor {
            r: color.r,
            g: color.g,
            b: color.b,
            a: color.a,
        };
        self.has_water_bodies() && host_call!(self, water_set_look, body.0, color, clarity)
    }

    /// Shows water pouring into a body: `width` metres wide from `point` along `direction` at
    /// `strength` metres a second. It falls to the surface, foams where it lands and makes a
    /// current that carries what floats. It adds no water. Up to 16 to a body.
    pub fn water_add_inflow(
        &mut self,
        body: Entity,
        point: Vec3,
        direction: Vec3,
        strength: f32,
        width: f32,
    ) -> bool {
        self.has_water_bodies()
            && host_call!(
                self,
                water_add_inflow,
                body.0,
                raw(point),
                raw(direction),
                strength,
                width
            )
    }

    /// Stops all that pours into a body. True when something did.
    pub fn water_clear_inflows(&mut self, body: Entity) -> bool {
        self.has_water_bodies() && host_call!(self, water_clear_inflows, body.0)
    }

    /// Drains a body at `rate` metres a second and despawns it when it is dry, at once with a
    /// rate of 0.
    pub fn water_remove(&mut self, body: Entity, rate: f32) -> bool {
        self.has_water_bodies() && host_call!(self, water_remove, body.0, rate)
    }

    /// The body whose water is over a point: how to find what a dam parted.
    pub fn water_body_at(&self, x: f32, z: f32) -> Option<Entity> {
        if !self.has_water_bodies() {
            return None;
        }
        some(host_call!(self, water_body_at, x, z))
    }

    /// Keeps every ocean there is off a strip of ground `width` metres wide along `points`, or
    /// with `on` false lets it back. An ocean otherwise covers all ground below its level, so a
    /// canal dug to it would be full before it is let in. [`Context::water_fill`] fills such
    /// ground. True when any of it changed.
    pub fn water_keep_out(&mut self, points: &[Vec3], width: f32, on: bool) -> bool {
        let path: Vec<AckeeVec3> = points.iter().copied().map(raw).collect();
        let Ok(count) = u32::try_from(path.len()) else {
            return false;
        };
        self.has_water_bodies() && host_call!(self, water_keep_out, path.as_ptr(), count, width, on)
    }
}
