//! The engine behind the ABI 1.31 calls (Phase 45): blackboards, behaviour trees, perception
//! and environment queries, reached by gameplay through `ackee_script_host`'s [`AgentApi`] as
//! the montage calls are through `ActionApi` (see [`crate::action_api`]).

use ackee_ecs::{Entity, World};
use ackee_script_host::ffi::{
    ACKEE_SENSE_DAMAGE, ACKEE_SENSE_HEARING, ACKEE_SENSE_NONE, ACKEE_SENSE_SIGHT,
};
use ackee_script_host::{AgentApi, ScriptHost};

use crate::blackboard::BlackboardValue;
use crate::perception::{Perceiver, Sense};

/// The engine's agents, as the ABI reaches them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineAgents;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.agent_api().is_none() {
        host.set_agent_api(Some(Box::new(EngineAgents)));
    }
}

impl AgentApi for EngineAgents {
    fn blackboard_get(&self, world: &World, entity: Entity, key: &str) -> Option<BlackboardValue> {
        crate::blackboard::blackboard_get(world, entity, key)
    }

    fn blackboard_set(
        &self,
        world: &mut World,
        entity: Entity,
        key: &str,
        value: BlackboardValue,
    ) -> bool {
        crate::blackboard::blackboard_set(world, entity, key, value)
    }

    fn blackboard_clear(&self, world: &mut World, entity: Entity, key: &str) -> bool {
        crate::blackboard::blackboard_clear(world, entity, key)
    }

    fn behaviour_start(&self, world: &mut World, entity: Entity, path: &str) -> bool {
        crate::behaviour::start_behaviour(world, entity, path)
    }

    fn behaviour_set_running(&self, world: &mut World, entity: Entity, running: bool) -> bool {
        crate::behaviour::set_behaviour_running(world, entity, running)
    }

    fn behaviour_running(&self, world: &World, entity: Entity) -> bool {
        crate::behaviour::behaviour_running(world, entity)
    }

    fn behaviour_task(&self, world: &World, entity: Entity) -> Option<String> {
        crate::behaviour::current_task(world, entity)
    }

    fn behaviour_finish_task(
        &self,
        world: &mut World,
        entity: Entity,
        name: &str,
        succeeded: bool,
    ) -> bool {
        crate::behaviour::finish_task(world, entity, name, succeeded)
    }

    fn noise(
        &self,
        world: &mut World,
        position: [f32; 3],
        loudness: f32,
        instigator: Option<Entity>,
    ) {
        crate::perception::report_noise(
            world,
            ackee_core::math::Vec3::from_array(position),
            loudness,
            instigator,
        );
    }

    fn damage(&self, world: &mut World, victim: Entity, instigator: Option<Entity>, amount: f32) {
        crate::perception::report_damage(world, victim, instigator, amount);
    }

    fn perception_target(&self, world: &World, entity: Entity) -> Option<Entity> {
        world.get::<Perceiver>(entity)?.target()?.source
    }

    fn perception_sense(&self, world: &World, entity: Entity, source: Entity) -> u32 {
        match crate::perception::perceives_entity(world, entity, source) {
            None => ACKEE_SENSE_NONE,
            Some(Sense::Hearing) => ACKEE_SENSE_HEARING,
            Some(Sense::Sight) => ACKEE_SENSE_SIGHT,
            Some(Sense::Damage) => ACKEE_SENSE_DAMAGE,
            // Phase 87f's senses have no ABI numbers until the 1.51 step: a teammate's report
            // is passed on as the sight it was, and a touch as something felt.
            Some(Sense::Team) => ACKEE_SENSE_SIGHT,
            Some(Sense::Touch) => ACKEE_SENSE_DAMAGE,
        }
    }

    fn perception_forget(&self, world: &mut World, entity: Entity) -> bool {
        match world.get_mut::<Perceiver>(entity) {
            Some(perceiver) => {
                perceiver.forget();
                true
            }
            None => false,
        }
    }

    fn env_query(&self, world: &World, entity: Entity, path: &str) -> Option<Vec<([f32; 3], f32)>> {
        match crate::env_query::query(world, entity, path) {
            Ok(items) => Some(
                items
                    .into_iter()
                    .map(|i| (i.position.to_array(), i.score))
                    .collect(),
            ),
            Err(error) => {
                ackee_core::log::error!(target: "ai", %error, "the query did not load");
                None
            }
        }
    }
}
