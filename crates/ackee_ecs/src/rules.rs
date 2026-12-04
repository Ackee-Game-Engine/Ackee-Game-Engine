//! Rules (ADR 0156): every named system of a schedule, the engine's and the modules', as an
//! entity of the world it runs on.
//!
//! A rule entity carries a [`Rule`]: the system's name, its stage, the module it came from (none
//! for the engine's own), whether it is on, and the module system that replaces it, if one
//! does. The schedule makes the entities, keeps them as its systems come and go, and reads them
//! at the start of every stage: a rule that is off is passed over, keeping its place in the
//! order, so turning it on again puts it back where it was.
//!
//! Turning a rule off is editing its component, through [`set_rule_enabled`] or directly. The
//! [`Rules`] resource finds a rule's entity by name and remembers what was switched off before
//! the rule existed (a project's `[rules]`, a scene's `rules`), for when it appears.

use std::collections::{HashMap, HashSet};

use crate::component::Component;
use crate::entity::Entity;
use crate::world::World;

/// One named system of the schedule, as an entity's component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Its label: `physics`, `water`, `my_game.steer`.
    pub name: String,
    /// The stage, by index: 0 pre-update, 1 fixed update, 2 update, 3 post-update.
    pub stage: usize,
    /// The module it came from; none for the engine's own.
    pub module: Option<String>,
    /// Whether it runs.
    pub enabled: bool,
    /// The module system that runs in its place (`replaces` in the system's declaration). A
    /// replaced rule does not run whatever `enabled` says.
    pub replaced_by: Option<String>,
}

impl Component for Rule {}

impl Rule {
    /// Whether the schedule runs it.
    pub fn runs(&self) -> bool {
        self.enabled && self.replaced_by.is_none()
    }
}

/// What a rule is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleState {
    On,
    Off,
    /// A module system runs in its place.
    Replaced,
}

/// Why a rule could not be switched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleError {
    /// No rule has that name.
    Unknown,
    /// A module system replaces it; turning it on would run both.
    Replaced(String),
}

impl std::fmt::Display for RuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown => f.write_str("no rule has that name"),
            Self::Replaced(by) => write!(f, "`{by}` replaces it"),
        }
    }
}

impl std::error::Error for RuleError {}

/// The schedule's rule entities by name, in the order the schedule runs them (stage by stage,
/// in serial order), and the names switched off before their rule existed. A world resource.
#[derive(Debug, Default)]
pub struct Rules {
    order: Vec<(String, Entity)>,
    by_name: HashMap<String, Entity>,
    /// Names to start switched off when their rule appears.
    preset_off: HashSet<String>,
    /// Preset names already reported as having no rule.
    reported: HashSet<String>,
}

impl Rules {
    /// The entity of the rule called `name`.
    pub fn entity(&self, name: &str) -> Option<Entity> {
        self.by_name.get(name).copied()
    }

    /// How many rules there are.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// The `index`th rule's name and entity, in the schedule's order.
    pub fn get(&self, index: usize) -> Option<(&str, Entity)> {
        self.order.get(index).map(|(n, e)| (n.as_str(), *e))
    }

    /// Every rule's name and entity, in the schedule's order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, Entity)> {
        self.order.iter().map(|(n, e)| (n.as_str(), *e))
    }

    /// Starts the rule `name` switched off when it appears, or on again (`off` false). A rule
    /// that already exists is not changed: switch it with [`set_rule_enabled`].
    pub fn preset(&mut self, name: impl Into<String>, off: bool) {
        let name = name.into();
        match off {
            true => self.preset_off.insert(name),
            false => self.preset_off.remove(&name),
        };
    }

    /// Whether `name` starts switched off.
    pub fn starts_off(&self, name: &str) -> bool {
        self.preset_off.contains(name)
    }

    /// The names switched off before their rule existed that no rule has yet, each once: the
    /// schedule warns about them, as a name with no rule is usually a misspelling.
    pub fn take_unknown_presets(&mut self) -> Vec<String> {
        let mut unknown: Vec<String> = self
            .preset_off
            .iter()
            .filter(|n| !self.by_name.contains_key(*n) && !self.reported.contains(*n))
            .cloned()
            .collect();
        unknown.sort();
        self.reported.extend(unknown.iter().cloned());
        unknown
    }

    /// Replaces the table: the schedule calls this when its systems change.
    pub fn set_order(&mut self, order: Vec<(String, Entity)>) {
        self.by_name = order.iter().map(|(n, e)| (n.clone(), *e)).collect();
        self.order = order;
    }
}

/// The rule called `name`, read from its entity.
pub fn rule<'w>(world: &'w World, name: &str) -> Option<&'w Rule> {
    let entity = world.resource::<Rules>()?.entity(name)?;
    world.get::<Rule>(entity)
}

/// What the rule called `name` is doing; none for no such rule.
pub fn rule_state(world: &World, name: &str) -> Option<RuleState> {
    rule(world, name).map(|r| match (r.replaced_by.is_some(), r.enabled) {
        (true, _) => RuleState::Replaced,
        (false, true) => RuleState::On,
        (false, false) => RuleState::Off,
    })
}

/// Switches the rule called `name` on or off. It takes effect at the start of the next stage.
/// Switching a replaced rule off is allowed (it already does not run); on is refused.
pub fn set_rule_enabled(world: &mut World, name: &str, enabled: bool) -> Result<(), RuleError> {
    let entity = world
        .resource::<Rules>()
        .and_then(|r| r.entity(name))
        .ok_or(RuleError::Unknown)?;
    let rule = world.get_mut::<Rule>(entity).ok_or(RuleError::Unknown)?;
    if enabled && let Some(by) = &rule.replaced_by {
        return Err(RuleError::Replaced(by.clone()));
    }
    if rule.enabled != enabled {
        rule.enabled = enabled;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world_with(rules: &[(&str, bool, Option<&str>)]) -> World {
        let mut world = World::new();
        let mut order = Vec::new();
        for (name, enabled, by) in rules {
            let entity = world.spawn_bundle((Rule {
                name: (*name).into(),
                stage: 2,
                module: None,
                enabled: *enabled,
                replaced_by: by.map(str::to_owned),
            },));
            order.push(((*name).to_owned(), entity));
        }
        let mut table = Rules::default();
        table.set_order(order);
        world.insert_resource(table);
        world
    }

    #[test]
    fn a_rule_is_switched_through_its_entity() {
        let mut world = world_with(&[("physics", true, None), ("water", true, None)]);
        assert_eq!(rule_state(&world, "physics"), Some(RuleState::On));
        set_rule_enabled(&mut world, "physics", false).unwrap();
        assert_eq!(rule_state(&world, "physics"), Some(RuleState::Off));
        assert!(!rule(&world, "physics").unwrap().runs());
        assert_eq!(rule_state(&world, "water"), Some(RuleState::On));
        assert_eq!(
            set_rule_enabled(&mut world, "wind", false),
            Err(RuleError::Unknown)
        );
        assert_eq!(rule_state(&world, "wind"), None);
    }

    #[test]
    fn a_replaced_rule_stays_off() {
        let mut world = world_with(&[("physics", true, Some("game.physics"))]);
        assert_eq!(rule_state(&world, "physics"), Some(RuleState::Replaced));
        assert!(!rule(&world, "physics").unwrap().runs());
        assert_eq!(
            set_rule_enabled(&mut world, "physics", true),
            Err(RuleError::Replaced("game.physics".into()))
        );
        assert!(set_rule_enabled(&mut world, "physics", false).is_ok());
    }

    #[test]
    fn presets_wait_for_their_rule() {
        let mut rules = Rules::default();
        rules.preset("weather", true);
        assert!(rules.starts_off("weather"));
        rules.preset("weather", false);
        assert!(!rules.starts_off("weather"));
        rules.preset("wether", true);
        assert_eq!(rules.take_unknown_presets(), ["wether"]);
        assert!(rules.take_unknown_presets().is_empty(), "each name once");
    }
}
