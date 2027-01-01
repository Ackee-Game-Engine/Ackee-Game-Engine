//! Bodies that float (Phase 52f): a [`Floating`] dynamic body is pushed up by the water it
//! displaces, dragged by it and carried by its flow, every fixed step before the solver, from
//! the CPU water surface alone. The water's clock is the simulation's and is in snapshots, so a
//! networked boat predicts and rewinds like a vehicle.

use std::collections::HashMap;
use std::sync::Arc;

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity};
use ackee_water::{Buoyancy, WaterBody, WaterField};

use crate::Physics;

/// What gameplay is told about the water over a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterQuery {
    /// The surface height, waves included.
    pub height: f32,
    /// How deep the water is there.
    pub depth: f32,
    /// The water's velocity at the surface.
    pub flow: Vec3,
}

/// A body of water placed at its entity.
#[derive(Debug, Clone, PartialEq)]
pub struct WaterBodyComponent {
    /// The `*.water.ron`, relative to the asset root; empty for water made by gameplay.
    pub asset: String,
    pub body: WaterBody,
}

impl Component for WaterBodyComponent {}

/// A dynamic body that floats.
#[derive(Debug, Clone, PartialEq)]
pub struct Floating {
    pub buoyancy: Buoyancy,
}

impl Component for Floating {}

/// What the physics keeps of the water: the bodies, and the simulation's time on their clock.
#[derive(Debug, Clone, Default)]
pub(crate) struct WaterState {
    pub field: Arc<WaterField>,
    /// Seconds simulated since the water was set.
    pub time: f64,
    pub floats: HashMap<Entity, Buoyancy>,
    /// How submerged each floating body was after its last step, 0 to 1.
    pub submerged: HashMap<Entity, f32>,
    /// Characters swimming after their last move.
    pub swimming: std::collections::HashSet<Entity>,
}

impl WaterState {
    /// Moves the water with the world (see `Physics::shift_origin`).
    pub(crate) fn shift_origin(&mut self, delta: ackee_core::math::Vec3) {
        if !self.field.bodies.is_empty() {
            self.field = Arc::new(self.field.shifted(delta));
        }
    }
}

/// A character controller that swims in deep water (Phase 52f).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swimmer(pub ackee_scene::water::SwimmerDesc);

impl Component for Swimmer {}

impl Physics {
    /// Gives the physics the world's water bodies (the engine does whenever they change). The
    /// water's clock keeps running.
    pub fn set_water(&mut self, field: Arc<WaterField>) {
        self.water.field = field;
    }

    /// The water bodies the physics floats bodies on.
    pub fn water(&self) -> &WaterField {
        &self.water.field
    }

    /// The same, shared.
    pub fn water_shared(&self) -> Arc<WaterField> {
        self.water.field.clone()
    }

    /// Seconds of simulation the water has run for: the time its waves are at.
    pub fn water_time(&self) -> f64 {
        self.water.time
    }

    /// How submerged a floating body was after the last step (0 to 1); `None` for a body that
    /// does not float.
    pub fn submerged(&self, entity: Entity) -> Option<f32> {
        self.water
            .floats
            .contains_key(&entity)
            .then(|| self.water.submerged.get(&entity).copied().unwrap_or(0.0))
    }

    /// Whether a character was swimming after its last move.
    pub fn is_swimming(&self, entity: Entity) -> bool {
        self.water.swimming.contains(&entity)
    }

    /// What a swimmer's move becomes in deep water: its asked-for vertical (gravity, a jump)
    /// set aside for a rise to its float depth under the surface, its horizontal slowed to its
    /// swimming speed and carried by the flow. Out of the water, or for a character that does
    /// not swim, the move is as asked.
    pub(crate) fn swim(
        &mut self,
        world: &ackee_ecs::World,
        entity: Entity,
        at: Vec3,
        desired: Vec3,
        dt: f32,
    ) -> Vec3 {
        let Some(Swimmer(desc)) = world.get::<Swimmer>(entity).copied() else {
            self.water.swimming.remove(&entity);
            return desired;
        };
        let Some(water) = self.water.field.at(at.x, at.z, self.water.time) else {
            self.water.swimming.remove(&entity);
            return desired;
        };
        let under = water.height - at.y;
        // A little hysteresis, so a swimmer at the edge of its depth doesn't flicker.
        let was = self.water.swimming.contains(&entity);
        let enough = if was { desc.depth - 0.2 } else { desc.depth };
        if under < enough {
            self.water.swimming.remove(&entity);
            return desired;
        }
        self.water.swimming.insert(entity);
        let target = water.height - desc.float_depth;
        let rise = ((target - at.y) * (4.0 * dt).min(1.0)).clamp(-2.0 * dt, 2.0 * dt);
        Vec3::new(
            desired.x * desc.speed + water.velocity.x * dt,
            rise,
            desired.z * desc.speed + water.velocity.z * dt,
        )
    }

    /// The water over a world point now: its surface height, how deep it is there (the
    /// surface above whatever a ray down from it hits first, or the body's own depth where it
    /// hits nothing within a kilometre) and its velocity at the surface.
    pub fn water_query(&self, x: f32, z: f32) -> Option<WaterQuery> {
        let point = self.water.field.at(x, z, self.water.time)?;
        let below = self
            .raycast(Vec3::new(x, point.height, z), Vec3::NEG_Y, 1000.0, None)
            .map(|hit| hit.distance);
        let depth = below.unwrap_or(self.water.field.bodies[point.body].body.depth);
        Some(WaterQuery {
            height: point.height,
            depth,
            flow: point.velocity,
        })
    }

    /// Whether an entity is in the water: a swimmer swimming, a floating body touching it, or
    /// anything else with its origin under the surface (`origin`, its world position).
    pub fn in_water(&self, entity: Entity, origin: Option<Vec3>) -> bool {
        if self.is_swimming(entity) {
            return true;
        }
        if let Some(submerged) = self.submerged(entity) {
            return submerged > 0.0;
        }
        origin.is_some_and(|at| {
            self.water
                .field
                .at(at.x, at.z, self.water.time)
                .is_some_and(|w| w.height > at.y)
        })
    }

    pub(crate) fn sync_floats(&mut self, world: &ackee_ecs::World) {
        let mut seen = HashMap::new();
        for (entity, floating) in world.query_ref::<(Entity, &Floating)>() {
            seen.insert(entity, floating.buoyancy.clone());
        }
        self.water.floats = seen;
    }

    /// Pushes every floating body by the water, before the solver.
    pub(crate) fn update_floats(&mut self, dt: f32) {
        self.water.time += f64::from(dt);
        if self.water.floats.is_empty() || self.water.field.bodies.is_empty() || dt <= 0.0 {
            return;
        }
        let time = self.water.time;
        let field = self.water.field.clone();
        let mut entities: Vec<Entity> = self.water.floats.keys().copied().collect();
        entities.sort_by_key(|e| e.to_bits());
        for entity in entities {
            let Some(handle) = self.records.get(&entity).map(|r| r.body) else {
                continue;
            };
            let Some(body) = self.world.bodies.get_mut(handle) else {
                continue;
            };
            if !body.is_dynamic() {
                continue;
            }
            let pose = *body.position();
            let centre: Vec3 = body.center_of_mass();
            let forces = self.water.floats[&entity].forces(
                pose.translation,
                pose.rotation,
                body.linvel(),
                body.angvel(),
                body.mass(),
                |x, z| field.water_at(x, z, time),
            );
            // The pontoons are about the body's origin; carry the torque to its centre of mass.
            let lever = pose.translation - centre;
            let torque = forces.torque + lever.cross(forces.force);
            body.apply_impulse(forces.force * dt, true);
            body.apply_torque_impulse(torque * dt, true);
            self.water.submerged.insert(entity, forces.submerged);
        }
    }
}
