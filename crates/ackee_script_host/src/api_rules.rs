//! ABI 1.56 engine functions (ADR 0156): rules. Every named system of the schedule, the
//! engine's and the modules', is an entity with a [`Rule`]; gameplay lists them, reads what
//! they are doing and switches them on and off.
//!
//! The schedule makes the rule entities and reads them at the start of every stage, so a switch
//! takes effect from the next stage on.

use crate::api::HostState;

use ackee_abi_core::TextOut;
use ackee_ecs::{Rule, RuleState, Rules, World};
use ackee_script_api::*;

pub(crate) fn rule_count(_: &mut HostState, world: &mut World) -> u32 {
    world
        .resource::<Rules>()
        .map_or(0, |r| u32::try_from(r.len()).unwrap_or(u32::MAX))
}

pub(crate) fn rule_name(
    _: &mut HostState,
    world: &mut World,
    index: u32,
    out: TextOut<'_>,
) -> usize {
    let Some(rules) = world.resource::<Rules>() else {
        return 0;
    };
    match rules.get(index as usize) {
        Some((name, _)) => out.put(name),
        None => 0,
    }
}

pub(crate) fn rule_state(_: &mut HostState, world: &mut World, name: &str) -> i32 {
    match ackee_ecs::rule_state(world, name) {
        Some(RuleState::On) => ACKEE_RULE_ON,
        Some(RuleState::Off) => ACKEE_RULE_OFF,
        Some(RuleState::Replaced) => ACKEE_RULE_REPLACED,
        None => ACKEE_RULE_UNKNOWN,
    }
}

pub(crate) fn rule_stage(_: &mut HostState, world: &mut World, name: &str) -> i32 {
    ackee_ecs::rule(world, name).map_or(ACKEE_RULE_UNKNOWN, |r: &Rule| r.stage as i32)
}

pub(crate) fn rule_set_enabled(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    enabled: bool,
) -> bool {
    match ackee_ecs::set_rule_enabled(world, name, enabled) {
        Ok(()) => true,
        Err(error) => {
            ackee_core::log::debug!(rule = name, enabled, %error, "a rule was not switched");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> World {
        let mut world = World::new();
        let mut order = Vec::new();
        for (name, stage, by) in [
            ("physics", 1, None),
            ("water", 1, None),
            ("weather", 2, Some("game.weather")),
        ] {
            let entity = world.spawn_bundle((Rule {
                name: name.into(),
                stage,
                module: None,
                enabled: true,
                replaced_by: by.map(str::to_owned),
            },));
            order.push((name.to_owned(), entity));
        }
        let mut rules = Rules::default();
        rules.set_order(order);
        world.insert_resource(rules);
        world
    }

    #[test]
    fn rules_are_listed_read_and_switched() {
        let mut world = world();
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        assert_eq!(rule_count(&mut state, &mut world), 3);
        assert_eq!(rule_state(&mut state, &mut world, "physics"), ACKEE_RULE_ON);
        assert_eq!(
            rule_stage(&mut state, &mut world, "physics"),
            ACKEE_STAGE_FIXED_UPDATE as i32
        );
        assert!(rule_set_enabled(&mut state, &mut world, "physics", false));
        assert_eq!(
            rule_state(&mut state, &mut world, "physics"),
            ACKEE_RULE_OFF
        );
        assert_eq!(
            rule_state(&mut state, &mut world, "weather"),
            ACKEE_RULE_REPLACED
        );
        assert!(!rule_set_enabled(&mut state, &mut world, "weather", true));
        assert!(!rule_set_enabled(&mut state, &mut world, "wind", false));
        assert_eq!(
            rule_state(&mut state, &mut world, "wind"),
            ACKEE_RULE_UNKNOWN
        );
        assert_eq!(
            rule_stage(&mut state, &mut world, "wind"),
            ACKEE_RULE_UNKNOWN
        );
    }
}
