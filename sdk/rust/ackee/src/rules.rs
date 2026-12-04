//! Rules (ABI 1.56, ADR 0156): every named system of the engine's schedule, the engine's own
//! (`"physics"`, `"water"`, `"crowds"`, ...) and the modules' (`"my_game.steer"`), is a rule
//! that gameplay can switch off, switch on again, or replace with a system of its own.
//!
//! - [`Context::set_rule_enabled`] switches a rule from the next stage on. A rule that is off
//!   keeps its place in the order, so switching it on puts it back where it was.
//! - [`Context::rule_state`] says what a rule is doing; [`Context::rules`] lists them all.
//! - `#[system(replaces = "physics")]` runs a module system in an engine rule's place while the
//!   module is loaded.
//!
//! A project's `[rules] disabled` starts rules off, and a scene's `rules` map switches them while
//! it is loaded. On an older host every call answers as if no rule existed.

use ackee_script_api::*;

use crate::Context;

/// What a rule is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleState {
    /// It runs.
    On,
    /// It is switched off.
    Off,
    /// A module system runs in its place.
    Replaced,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.56 rule calls.
    pub fn has_rules(&self) -> bool {
        self.api().abi_minor >= ACKEE_RULES_MINOR
    }

    /// What the rule `name` is doing; `None` for no such rule, in a parallel tick, and on an
    /// older host.
    pub fn rule_state(&self, name: &str) -> Option<RuleState> {
        if !self.has_rules() {
            return None;
        }
        match host_call!(self, rule_state, name.as_ptr().cast(), name.len()) {
            ACKEE_RULE_ON => Some(RuleState::On),
            ACKEE_RULE_OFF => Some(RuleState::Off),
            ACKEE_RULE_REPLACED => Some(RuleState::Replaced),
            _ => None,
        }
    }

    /// The stage the rule `name` runs in (an `ACKEE_STAGE_*` constant); `None` for no such rule.
    pub fn rule_stage(&self, name: &str) -> Option<u32> {
        if !self.has_rules() {
            return None;
        }
        let stage = host_call!(self, rule_stage, name.as_ptr().cast(), name.len());
        u32::try_from(stage).ok()
    }

    /// Switches the rule `name` on or off, from the next stage on. False for no such rule, for
    /// switching on a rule a module system replaces, in a parallel tick, and on an older host.
    pub fn set_rule_enabled(&mut self, name: &str, enabled: bool) -> bool {
        if !self.has_rules() {
            return false;
        }
        host_call!(
            self,
            rule_set_enabled,
            name.as_ptr().cast(),
            name.len(),
            enabled
        )
    }

    /// Every rule's name, in the schedule's order (stage by stage).
    pub fn rules(&self) -> Vec<String> {
        if !self.has_rules() {
            return Vec::new();
        }
        let count = host_call!(self, rule_count);
        (0..count)
            .filter_map(|index| {
                let length = host_call!(self, rule_name, index, std::ptr::null_mut(), 0);
                let mut buffer = vec![0u8; length];
                host_call!(self, rule_name, index, buffer.as_mut_ptr().cast(), length);
                String::from_utf8(buffer).ok()
            })
            .collect()
    }
}
