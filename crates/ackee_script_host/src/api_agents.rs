//! ABI 1.31 engine functions (Phase 45): blackboards, behaviour trees, perception and
//! environment queries.
//!
//! Each goes through the [`AgentApi`] the engine installs, because the systems behind them
//! live in `ackee_engine`. Without one, every call answers as for an entity with none of them:
//! no key, no tree, nothing perceived, no query.

use crate::api::HostState;
use ackee_abi_core::{OptOut, SliceOut, TextOut};

use ackee_ecs::{Entity, World};
use ackee_scene::ai::BlackboardValue;
use ackee_script_api::*;

use crate::api_gameplay::abi_vec3;
use crate::{AgentApi, ScriptHost, from_abi_entity, to_abi_entity};

/// Runs `f` with the agent API the engine installed, or answers `default` without one.
fn with_agents<T>(
    state: &mut HostState,
    world: &mut World,
    default: T,
    f: impl FnOnce(&dyn AgentApi, &mut World) -> T,
) -> T {
    match state.script_host().and_then(ScriptHost::agent_api) {
        Some(api) => f(api, world),
        None => default,
    }
}

/// The null entity is none.
fn optional(entity: AckeeEntity) -> Option<Entity> {
    let entity = from_abi_entity(entity);
    (entity.to_bits() != 0).then_some(entity)
}

/// Reads a key and hands it to `write` when it has the type `write` takes.
fn get(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    write: impl FnOnce(BlackboardValue) -> bool,
) -> bool {
    let value = with_agents(state, world, None, |api, world| {
        api.blackboard_get(world, from_abi_entity(entity), key)
    });
    value.is_some_and(write)
}

/// Writes a key.
fn set(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    value: BlackboardValue,
) -> bool {
    with_agents(state, world, false, |api, world| {
        api.blackboard_set(world, from_abi_entity(entity), key, value)
    })
}

/// Writes `value` through `out` when the module gave one.
fn put<T>(out: &OptOut<'_, T>, value: T) -> bool {
    out.set(value);
    true
}

pub(crate) fn blackboard_get_bool(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    out: OptOut<'_, bool>,
) -> bool {
    get(state, world, entity, key, |v| match v {
        BlackboardValue::Bool(v) => put(&out, v),
        _ => false,
    })
}

pub(crate) fn blackboard_get_int(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    out: OptOut<'_, i32>,
) -> bool {
    get(state, world, entity, key, |v| match v {
        BlackboardValue::Int(v) => put(&out, v),
        _ => false,
    })
}

pub(crate) fn blackboard_get_float(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    out: OptOut<'_, f32>,
) -> bool {
    get(state, world, entity, key, |v| match v {
        BlackboardValue::Float(v) => put(&out, v),
        _ => false,
    })
}

pub(crate) fn blackboard_get_vector(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    out: OptOut<'_, AckeeVec3>,
) -> bool {
    get(state, world, entity, key, |v| match v {
        BlackboardValue::Vector([x, y, z]) => put(&out, AckeeVec3 { x, y, z }),
        _ => false,
    })
}

pub(crate) fn blackboard_get_entity(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    out: OptOut<'_, AckeeEntity>,
) -> bool {
    get(state, world, entity, key, |v| match v {
        BlackboardValue::Entity(bits) => put(&out, to_abi_entity(Entity::from_bits(bits))),
        _ => false,
    })
}

pub(crate) fn blackboard_get_name(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    out: TextOut<'_>,
    written: OptOut<'_, usize>,
) -> bool {
    get(state, world, entity, key, |v| match v {
        BlackboardValue::Name(name) => put(&written, out.put(&name)),
        _ => false,
    })
}

pub(crate) fn blackboard_set_bool(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    value: bool,
) -> bool {
    set(state, world, entity, key, BlackboardValue::Bool(value))
}

pub(crate) fn blackboard_set_int(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    value: i32,
) -> bool {
    set(state, world, entity, key, BlackboardValue::Int(value))
}

pub(crate) fn blackboard_set_float(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    value: f32,
) -> bool {
    if !value.is_finite() {
        return false;
    }
    set(state, world, entity, key, BlackboardValue::Float(value))
}

pub(crate) fn blackboard_set_vector(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    value: AckeeVec3,
) -> bool {
    let Some(value) = Some(crate::api_gameplay::vec3_of(value)).filter(|v| v.is_finite()) else {
        return false;
    };
    set(
        state,
        world,
        entity,
        key,
        BlackboardValue::Vector(value.to_array()),
    )
}

pub(crate) fn blackboard_set_entity(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    value: AckeeEntity,
) -> bool {
    let bits = optional(value).map_or(0, Entity::to_bits);
    set(state, world, entity, key, BlackboardValue::Entity(bits))
}

pub(crate) fn blackboard_set_name(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
    value: &str,
) -> bool {
    set(
        state,
        world,
        entity,
        key,
        BlackboardValue::Name(value.to_owned()),
    )
}

pub(crate) fn blackboard_clear(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
) -> bool {
    with_agents(state, world, false, |api, world| {
        api.blackboard_clear(world, from_abi_entity(entity), key)
    })
}

pub(crate) fn blackboard_is_set(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    key: &str,
) -> bool {
    with_agents(state, world, false, |api, world| {
        api.blackboard_get(world, from_abi_entity(entity), key)
            .is_some_and(|v| v != BlackboardValue::zero(v.type_()))
    })
}

pub(crate) fn behaviour_start(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    path: &str,
) -> bool {
    if path.is_empty() {
        return false;
    }
    with_agents(state, world, false, |api, world| {
        api.behaviour_start(world, from_abi_entity(entity), path)
    })
}

pub(crate) fn behaviour_set_running(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    running: bool,
) -> bool {
    with_agents(state, world, false, |api, world| {
        api.behaviour_set_running(world, from_abi_entity(entity), running)
    })
}

pub(crate) fn behaviour_running(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> bool {
    with_agents(state, world, false, |api, world| {
        api.behaviour_running(world, from_abi_entity(entity))
    })
}

pub(crate) fn behaviour_task(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: TextOut<'_>,
) -> usize {
    with_agents(state, world, 0, |api, world| {
        api.behaviour_task(world, from_abi_entity(entity))
            .map_or(0, |name| out.put(&name))
    })
}

pub(crate) fn behaviour_finish_task(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    succeeded: bool,
) -> bool {
    with_agents(state, world, false, |api, world| {
        api.behaviour_finish_task(world, from_abi_entity(entity), name, succeeded)
    })
}

pub(crate) fn perception_noise(
    state: &mut HostState,
    world: &mut World,
    position: AckeeVec3,
    loudness: f32,
    instigator: AckeeEntity,
) {
    let position = crate::api_gameplay::vec3_of(position);
    with_agents(state, world, (), |api, world| {
        api.noise(world, position.to_array(), loudness, optional(instigator));
    })
}

pub(crate) fn perception_damage(
    state: &mut HostState,
    world: &mut World,
    victim: AckeeEntity,
    instigator: AckeeEntity,
    amount: f32,
) {
    with_agents(state, world, (), |api, world| {
        api.damage(world, from_abi_entity(victim), optional(instigator), amount);
    })
}

pub(crate) fn perception_target(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> AckeeEntity {
    with_agents(state, world, AckeeEntity::default(), |api, world| {
        api.perception_target(world, from_abi_entity(entity))
            .map_or(AckeeEntity::default(), to_abi_entity)
    })
}

pub(crate) fn perception_sense(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    source: AckeeEntity,
) -> u32 {
    let sense = with_agents(state, world, ACKEE_SENSE_NONE, |api, world| {
        api.perception_sense(world, from_abi_entity(entity), from_abi_entity(source))
    });
    sense_for(state.caller_minor, sense)
}

/// A sense as a module built against ABI minor `minor` reads it: before 1.51 there was no team
/// or touch sense, and a teammate's report was answered as the sight it was, a touch as
/// something felt.
pub(crate) fn sense_for(minor: u32, sense: u32) -> u32 {
    match sense {
        ACKEE_SENSE_TEAM if minor < ACKEE_GAME_RULES_MINOR => ACKEE_SENSE_SIGHT,
        ACKEE_SENSE_TOUCH if minor < ACKEE_GAME_RULES_MINOR => ACKEE_SENSE_DAMAGE,
        sense => sense,
    }
}

pub(crate) fn perception_forget(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> bool {
    with_agents(state, world, false, |api, world| {
        api.perception_forget(world, from_abi_entity(entity))
    })
}

pub(crate) fn env_query(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    path: &str,
    out: SliceOut<'_, AckeeQueryItem>,
    count: OptOut<'_, u32>,
) -> bool {
    let Some(items) = with_agents(state, world, None, |api, world| {
        api.env_query(world, from_abi_entity(entity), path)
    }) else {
        return false;
    };
    out.fill(items.iter().map(|(position, score)| AckeeQueryItem {
        position: abi_vec3(ackee_core::math::Vec3::from_array(*position)),
        score: *score,
    }));
    put(&count, u32::try_from(items.len()).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgentApi, ScriptHost};

    /// Perception that has sensed entity 4 by the team sense and entity 5 by touch.
    #[derive(Debug)]
    struct Senses;

    impl AgentApi for Senses {
        fn blackboard_get(
            &self,
            _: &World,
            _: Entity,
            _: &str,
        ) -> Option<ackee_scene::ai::BlackboardValue> {
            None
        }
        fn blackboard_set(
            &self,
            _: &mut World,
            _: Entity,
            _: &str,
            _: ackee_scene::ai::BlackboardValue,
        ) -> bool {
            false
        }
        fn blackboard_clear(&self, _: &mut World, _: Entity, _: &str) -> bool {
            false
        }
        fn behaviour_start(&self, _: &mut World, _: Entity, _: &str) -> bool {
            false
        }
        fn behaviour_set_running(&self, _: &mut World, _: Entity, _: bool) -> bool {
            false
        }
        fn behaviour_running(&self, _: &World, _: Entity) -> bool {
            false
        }
        fn behaviour_task(&self, _: &World, _: Entity) -> Option<String> {
            None
        }
        fn behaviour_finish_task(&self, _: &mut World, _: Entity, _: &str, _: bool) -> bool {
            false
        }
        fn noise(&self, _: &mut World, _: [f32; 3], _: f32, _: Option<Entity>) {}
        fn damage(&self, _: &mut World, _: Entity, _: Option<Entity>, _: f32) {}
        fn perception_target(&self, _: &World, _: Entity) -> Option<Entity> {
            None
        }
        fn perception_sense(&self, _: &World, _: Entity, source: Entity) -> u32 {
            match source.index() {
                4 => ACKEE_SENSE_TEAM,
                5 => ACKEE_SENSE_TOUCH,
                _ => ACKEE_SENSE_HEARING,
            }
        }
        fn perception_forget(&self, _: &mut World, _: Entity) -> bool {
            false
        }
        fn env_query(&self, _: &World, _: Entity, _: &str) -> Option<Vec<([f32; 3], f32)>> {
            None
        }
    }

    /// A module built against ABI 1.50 hears the team sense as sight and touch as damage, as
    /// it did; one built against 1.51 (and graphs, which are the host's own) hears them.
    #[test]
    fn an_older_module_hears_the_senses_it_knew() {
        let mut host = ScriptHost::new();
        host.set_agent_api(Some(Box::new(Senses)));
        let mut world = World::new();
        let mut state = HostState::new(&host);
        let at = |index| AckeeEntity {
            index,
            generation: 0,
        };
        let mut sense = |state: &mut HostState, minor, source| {
            state.caller_minor = minor;
            perception_sense(state, &mut world, at(1), at(source))
        };
        assert_eq!(
            state.caller_minor, ACKEE_API_VERSION_MINOR,
            "the host's own"
        );
        assert_eq!(sense(&mut state, 50, 4), ACKEE_SENSE_SIGHT);
        assert_eq!(sense(&mut state, 50, 5), ACKEE_SENSE_DAMAGE);
        assert_eq!(sense(&mut state, 50, 6), ACKEE_SENSE_HEARING);
        assert_eq!(
            sense(&mut state, ACKEE_GAME_RULES_MINOR, 4),
            ACKEE_SENSE_TEAM
        );
        assert_eq!(
            sense(&mut state, ACKEE_GAME_RULES_MINOR, 5),
            ACKEE_SENSE_TOUCH
        );
        // A callback runs at its type's module's minor and the outer one comes back after.
        state.caller_minor = ACKEE_API_VERSION_MINOR;
        state.call_object_for(
            &mut world,
            Entity::from_bits(1),
            std::ptr::null_mut(),
            50,
            |_| ACKEE_OK,
        );
        assert_eq!(state.caller_minor, ACKEE_API_VERSION_MINOR);
    }
}
