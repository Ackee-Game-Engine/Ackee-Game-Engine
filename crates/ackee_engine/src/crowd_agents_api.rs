//! The engine behind the ABI 1.48 calls (Phase 67): the agents of crowds that walk
//! ([`crate::crowds::CrowdSim`]), reached by gameplay through `ackee_script_host`'s
//! [`CrowdAgentsApi`] as the sequence calls are through `ActionApi`.
//!
//! The host carries places on the ground as `[x, z]`, relative to the crowd's entity; the
//! crowd's own are `Vec2`s whose y is the world's z.

use ackee_core::math::Vec2;
use ackee_ecs::{Entity, World};
use ackee_script_host::{CrowdAgentState, CrowdAgentsApi, ScriptHost};

use crate::crowds::{self, NO_AGENT};

/// The agents of crowds that walk, as the ABI reaches them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineCrowdAgents;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.crowd_agents_api().is_none() {
        host.set_crowd_agents_api(Some(Box::new(EngineCrowdAgents)));
    }
    // The agents as data (Phase 67a): module systems name `CrowdAgent` as a query term.
    host.add_engine_term(crowds::engine_term());
    // Engine components as query data (ABI 1.57).
    crate::engine_data::install(host);
}

fn ground([x, z]: [f32; 2]) -> Vec2 {
    Vec2::new(x, z)
}

impl CrowdAgentsApi for EngineCrowdAgents {
    fn agent_count(&self, world: &World, entity: Entity) -> u32 {
        crowds::crowd_agent_count(world, entity)
    }

    fn arrived_count(&self, world: &World, entity: Entity) -> u32 {
        crowds::crowd_arrived_count(world, entity)
    }

    fn add_agent(
        &self,
        world: &mut World,
        entity: Entity,
        position: [f32; 2],
        goal: [f32; 2],
    ) -> Option<u32> {
        let id = crowds::crowd_agent_add(world, entity, ground(position), ground(goal));
        (id != NO_AGENT).then_some(id)
    }

    fn remove_agent(&self, world: &mut World, entity: Entity, agent: u32) -> bool {
        crowds::crowd_agent_remove(world, entity, agent)
    }

    fn set_goal(&self, world: &mut World, entity: Entity, agent: u32, goal: [f32; 2]) -> bool {
        crowds::crowd_agent_set_goal(world, entity, agent, ground(goal))
    }

    fn agent(&self, world: &World, entity: Entity, agent: u32) -> Option<CrowdAgentState> {
        let a = crowds::crowd_agent(world, entity, agent)?;
        Some(CrowdAgentState {
            position: a.position.to_array(),
            velocity: a.velocity.to_array(),
            goal: a.goal.to_array(),
            arrived: a.arrived,
            band: a.band,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entity_that_is_not_a_walking_crowd_has_no_agents() {
        let mut world = World::new();
        let entity = world.spawn();
        let bridge = EngineCrowdAgents;
        assert_eq!(bridge.agent_count(&world, entity), 0);
        assert_eq!(bridge.arrived_count(&world, entity), 0);
        assert_eq!(
            bridge.add_agent(&mut world, entity, [1.0, 2.0], [3.0, 4.0]),
            None
        );
        assert!(!bridge.remove_agent(&mut world, entity, 0));
        assert!(!bridge.set_goal(&mut world, entity, 0, [3.0, 4.0]));
        assert_eq!(bridge.agent(&world, entity, 0), None);
    }

    #[test]
    fn places_on_the_ground_are_x_and_z() {
        assert_eq!(ground([1.5, -2.0]), Vec2::new(1.5, -2.0));
    }
}
