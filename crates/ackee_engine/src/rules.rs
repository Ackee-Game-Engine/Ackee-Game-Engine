//! Rules (ADR 0156): the schedule's named systems as entities that gameplay, a project and a
//! scene switch on and off. The schedule makes the entities and reads them
//! ([`crate::schedule`]); [`ackee_ecs::Rules`] finds them by name.
//!
//! - A project's `[rules] disabled` starts rules off ([`start_off`]).
//! - A scene's `rules` map switches rules when it loads and switches them back when it goes
//!   ([`apply_scene`], [`undo_scene`]).
//! - A save records every rule gameplay left other than how the game starts it ([`capture`]).

use std::collections::BTreeMap;

use ackee_ecs::{Rule, Rules, World};

/// Rules a scene switched and how each was before, so a scene change can put them back.
#[derive(Debug, Default)]
pub struct SceneRules(Vec<(String, bool)>);

/// Starts the rules `names` switched off: those the schedule has now are switched off, and the
/// others start off when they appear (a module loaded later).
pub fn start_off(world: &mut World, names: &[String]) {
    if world.resource::<Rules>().is_none() {
        world.insert_resource(Rules::default());
    }
    for name in names {
        if let Some(rules) = world.resource_mut::<Rules>() {
            rules.preset(name.clone(), true);
        }
        let _ = ackee_ecs::set_rule_enabled(world, name, false);
    }
}

/// Switches the rules a scene names, remembering how each was. A rule the schedule does not
/// have yet starts as the scene says when it appears.
pub fn apply_scene(world: &mut World, rules: &BTreeMap<String, bool>) {
    if rules.is_empty() {
        return;
    }
    if world.resource::<Rules>().is_none() {
        world.insert_resource(Rules::default());
    }
    let mut before = Vec::new();
    for (name, &on) in rules {
        match ackee_ecs::rule(world, name).map(|r| r.enabled) {
            Some(was) => {
                if let Err(error) = ackee_ecs::set_rule_enabled(world, name, on) {
                    ackee_core::log::warn!(rule = %name, %error, "the scene's rule was not switched");
                    continue;
                }
                before.push((name.clone(), was));
            }
            None => {
                let starts_off = world
                    .resource::<Rules>()
                    .is_some_and(|r| r.starts_off(name));
                if let Some(table) = world.resource_mut::<Rules>() {
                    table.preset(name.clone(), !on);
                }
                before.push((name.clone(), !starts_off));
            }
        }
    }
    world.insert_resource(SceneRules(before));
}

/// Switches back the rules the outgoing scene switched.
pub fn undo_scene(world: &mut World) {
    let Some(SceneRules(before)) = world.remove_resource::<SceneRules>() else {
        return;
    };
    for (name, was) in before.into_iter().rev() {
        if ackee_ecs::rule(world, &name).is_some() {
            let _ = ackee_ecs::set_rule_enabled(world, &name, was);
        } else if let Some(table) = world.resource_mut::<Rules>() {
            table.preset(name, !was);
        }
    }
}

/// Every rule whose switch differs from how the game starts it: what a save records.
pub fn capture(world: &World) -> BTreeMap<String, bool> {
    let Some(rules) = world.resource::<Rules>() else {
        return BTreeMap::new();
    };
    rules
        .iter()
        .filter_map(|(name, entity)| {
            let rule = world.get::<Rule>(entity)?;
            (rule.enabled == rules.starts_off(name)).then(|| (name.to_owned(), rule.enabled))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{Schedule, Stage, system};

    fn schedule_with(names: &[&'static str]) -> (Schedule, World) {
        let mut schedule = Schedule::new();
        for &name in names {
            schedule.add_system(Stage::Update, system(|_| {}).label(name));
        }
        let mut world = World::new();
        world.insert_resource(ackee_core::Time::default());
        (schedule, world)
    }

    #[test]
    fn a_project_starts_rules_off_before_and_after_they_exist() {
        let (mut schedule, mut world) = schedule_with(&["weather", "water"]);
        start_off(&mut world, &["weather".into()]);
        schedule.run_stage(Stage::Update, &mut world);
        assert_eq!(
            ackee_ecs::rule_state(&world, "weather"),
            Some(ackee_ecs::RuleState::Off)
        );
        start_off(&mut world, &["water".into()]);
        assert_eq!(
            ackee_ecs::rule_state(&world, "water"),
            Some(ackee_ecs::RuleState::Off)
        );
        // How the game starts them, so a save records neither.
        assert!(capture(&world).is_empty());
        ackee_ecs::set_rule_enabled(&mut world, "water", true).unwrap();
        assert_eq!(capture(&world), BTreeMap::from([("water".into(), true)]));
    }

    #[test]
    fn a_scene_switches_rules_and_its_change_puts_them_back() {
        let (mut schedule, mut world) = schedule_with(&["weather", "water"]);
        schedule.run_stage(Stage::Update, &mut world);
        apply_scene(
            &mut world,
            &BTreeMap::from([("weather".into(), false), ("later".into(), false)]),
        );
        assert_eq!(
            ackee_ecs::rule_state(&world, "weather"),
            Some(ackee_ecs::RuleState::Off)
        );
        assert!(world.resource::<Rules>().unwrap().starts_off("later"));
        undo_scene(&mut world);
        assert_eq!(
            ackee_ecs::rule_state(&world, "weather"),
            Some(ackee_ecs::RuleState::On)
        );
        assert!(!world.resource::<Rules>().unwrap().starts_off("later"));
    }
}
