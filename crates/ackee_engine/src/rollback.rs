//! What a rollback puts back (Phase 62): the physics, and the state that lives beside it and
//! moves with it -- which connections of each destructible hold and which body each piece is
//! on, and every soft body's particles.
//!
//! A networked client that predicts the world keeps one of these a tick and restores the one
//! for the tick a server's correction is about before playing the ticks since again
//! ([`crate::netplay`]). An [`ackee_physics::PhysicsSnapshot`] alone would put the debris bodies
//! back where they were with the pieces still on them, and leave the soft bodies where they had
//! got to.

use ackee_ecs::World;
use ackee_physics::{Physics, PhysicsSnapshot};

use crate::destruction::{DestructionSnapshot, restore_destruction, snapshot_destruction};
use crate::soft_bodies::{SoftBodySnapshot, restore_soft_bodies, snapshot_soft_bodies};

/// The simulation at one moment.
#[derive(Debug, Clone)]
pub struct SimulationSnapshot {
    pub physics: PhysicsSnapshot,
    pub destruction: DestructionSnapshot,
    pub soft_bodies: SoftBodySnapshot,
}

/// Copies the simulation; `None` in a world without physics.
pub fn snapshot_simulation(world: &World) -> Option<SimulationSnapshot> {
    let physics = world.resource::<Physics>()?.snapshot(world);
    Some(SimulationSnapshot {
        physics,
        destruction: snapshot_destruction(world),
        soft_bodies: snapshot_soft_bodies(world),
    })
}

/// Puts the simulation back as `snapshot` had it: the physics first, then the pieces onto the
/// bodies they were on, then the soft bodies.
pub fn restore_simulation(world: &mut World, snapshot: &SimulationSnapshot) {
    if world.resource::<Physics>().is_none() {
        return;
    }
    world.resource_scope::<Physics, _>(|world, physics| physics.restore(world, &snapshot.physics));
    // Trees felled since stay down: the snapshot's colliders lose them again.
    crate::terrain_physics::replant(world);
    restore_destruction(world, &snapshot.destruction);
    restore_soft_bodies(world, &snapshot.soft_bodies);
}
