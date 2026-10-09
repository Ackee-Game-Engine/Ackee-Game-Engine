//! The engine behind the ABI 1.43 calls (Phase 62): destruction ([`crate::destruction`]) and
//! soft bodies ([`crate::soft_bodies`]), reached by gameplay through `ackee_script_host`'s
//! [`DestructionApi`] as the sequence calls are through `ActionApi`.

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_script_host::{DestructionApi, ScriptHost};

use crate::destruction::{Debris, Destructible, PieceOf};
use crate::soft_bodies::SoftBodyState;

/// Destruction and soft bodies, as the ABI reaches them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineDestruction;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.destruction_api().is_none() {
        host.set_destruction_api(Some(Box::new(EngineDestruction)));
    }
}

/// The destructible an entity belongs to: itself, the collection a piece is in, or the one a
/// broken-off body came from.
fn root(world: &World, entity: Entity) -> Option<Entity> {
    if world.get::<Destructible>(entity).is_some() {
        return Some(entity);
    }
    world
        .get::<PieceOf>(entity)
        .map(|p| p.root)
        .or_else(|| world.get::<Debris>(entity).map(|d| d.root))
}

impl DestructionApi for EngineDestruction {
    fn damage(
        &self,
        world: &mut World,
        entity: Option<Entity>,
        point: [f32; 3],
        radius: f32,
        amount: f32,
    ) -> u32 {
        if entity.is_some_and(|e| root(world, e).is_none()) {
            return 0;
        }
        crate::destruction::damage_at(world, entity, Vec3::from(point), radius, amount)
    }

    fn shatter(&self, world: &mut World, entity: Entity) -> u32 {
        if world
            .resource::<ackee_net::NetRole>()
            .is_some_and(|r| *r == ackee_net::NetRole::Client)
        {
            return 0;
        }
        crate::destruction::shatter(world, entity)
    }

    fn state(&self, world: &World, entity: Entity) -> Option<[u32; 4]> {
        let root = root(world, entity)?;
        let d = world.get::<Destructible>(root)?;
        Some([
            d.piece_count() as u32,
            d.pieces_off(root) as u32,
            d.collection.connections.len() as u32,
            d.state.broken_count() as u32,
        ])
    }

    fn hash(&self, world: &World, entity: Entity) -> u64 {
        root(world, entity)
            .and_then(|r| world.get::<Destructible>(r))
            .map_or(0, |d| d.collection.hash)
    }

    fn soft_impulse(
        &self,
        world: &mut World,
        entity: Entity,
        point: [f32; 3],
        radius: f32,
        impulse: [f32; 3],
    ) -> bool {
        crate::soft_bodies::apply_impulse(
            world,
            entity,
            Vec3::from(point),
            radius,
            Vec3::from(impulse),
        )
    }

    fn soft_volume(&self, world: &World, entity: Entity) -> Option<f32> {
        world
            .get::<SoftBodyState>(entity)
            .map(SoftBodyState::volume_ratio)
    }

    fn soft_set_compliance(
        &self,
        world: &mut World,
        entity: Entity,
        edge: f32,
        volume: f32,
    ) -> bool {
        match world.get_mut::<SoftBodyState>(entity) {
            Some(state) if edge.is_finite() && volume.is_finite() => {
                state.body.settings.edge_compliance = edge.max(0.0);
                state.body.settings.volume_compliance = volume.max(0.0);
                true
            }
            _ => false,
        }
    }
}
