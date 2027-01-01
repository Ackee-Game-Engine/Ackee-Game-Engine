//! A rules file (ADR 0159): rules declared as data. Each says when it runs, which entities it is
//! for and which function it calls with what, so wiring is changed without building code.
//!
//! ```ron
//! (
//!     rules: [
//!         (
//!             name: "flash on landing",
//!             on: Event("lamp.flash"),
//!             with: ["PointLight"],
//!             call: "my_game.set_light",
//!             params: {"lumens": 2400.0},
//!         ),
//!     ],
//! )
//! ```
//!
//! A scene names its file in `rules_file`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::format::PropertyLiteral;

/// What a data rule's label in the schedule starts with: the rule `greet` is `rules.greet`.
pub const LABEL_PREFIX: &str = "rules.";

/// A rules file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RulesFile {
    pub rules: Vec<RuleDesc>,
}

/// One rule of a [`RulesFile`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RuleDesc {
    /// Unique in the file. In the schedule it is `rules.<name>`.
    pub name: String,
    #[serde(skip_serializing_if = "is_default")]
    pub stage: RuleStage,
    /// What makes it run.
    #[serde(skip_serializing_if = "is_default")]
    pub on: RuleTrigger,
    /// The components an entity must have for the rule to be for it: data components, engine
    /// components a query can name, or behaviours.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<String>,
    /// The components it must not have.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub without: Vec<String>,
    /// `module.function`, or a component's function as `Type.function`.
    pub call: String,
    /// The function's parameters, by name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, PropertyLiteral>,
    /// Rules of the same stage it runs before, by label.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<String>,
    /// Rules of the same stage it runs after, by label.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
}

/// The stage a rule runs in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RuleStage {
    PreUpdate,
    FixedUpdate,
    #[default]
    Update,
    PostUpdate,
}

impl RuleStage {
    pub const ALL: [Self; 4] = [
        Self::PreUpdate,
        Self::FixedUpdate,
        Self::Update,
        Self::PostUpdate,
    ];

    /// Its index among the schedule's stages.
    pub fn index(self) -> usize {
        self as usize
    }
}

/// What makes a rule run, as a system's trigger does (ADR 0158).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RuleTrigger {
    /// Every time its stage does.
    #[default]
    EveryRun,
    /// The event was raised.
    Event(String),
    /// The component was added to an entity or changed on one.
    Changed(String),
    /// The component was added to an entity.
    Added(String),
    /// The component left an entity.
    Removed(String),
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl RuleDesc {
    /// Its name in the schedule.
    pub fn label(&self) -> String {
        format!("{LABEL_PREFIX}{}", self.name)
    }
}

impl RulesFile {
    /// Reads a file's text, refusing a rule without a name or a call, and a name used twice.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        file.check()?;
        Ok(file)
    }

    /// What can be told without the modules: names and calls are given, and names are unique.
    pub fn check(&self) -> Result<(), String> {
        let mut names = BTreeSet::new();
        for (i, rule) in self.rules.iter().enumerate() {
            if rule.name.trim().is_empty() {
                return Err(format!("rule {} has no name", i + 1));
            }
            if !names.insert(rule.name.as_str()) {
                return Err(format!("two rules are named `{}`", rule.name));
            }
            if rule.call.trim().is_empty() {
                return Err(format!("rule `{}` calls nothing", rule.name));
            }
        }
        Ok(())
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        let mut text = ron::ser::to_string_pretty(self, config).expect("rules always serialize");
        text.push('\n');
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_reads_back_as_it_was_written() {
        let text = r#"(rules: [
            (name: "flash", stage: FixedUpdate, on: Event("lamp.flash"), with: ["PointLight"],
             call: "game.set_light", params: {"lumens": 2400.0, "warm": true}, after: ["physics"]),
            (name: "tick", call: "Door.update"),
        ])"#;
        let file = RulesFile::parse(text).expect("reads");
        assert_eq!(file.rules[0].label(), "rules.flash");
        assert_eq!(file.rules[1].stage, RuleStage::Update);
        assert_eq!(file.rules[1].on, RuleTrigger::EveryRun);
        assert_eq!(RulesFile::parse(&file.to_ron()).unwrap(), file);
    }

    #[test]
    fn mistakes_are_named() {
        let error = |text: &str| RulesFile::parse(text).unwrap_err();
        assert!(error(r#"(rules: [(call: "a.b")])"#).contains("rule 1 has no name"));
        assert!(error(r#"(rules: [(name: "x")])"#).contains("rule `x` calls nothing"));
        let twice = r#"(rules: [(name: "x", call: "a.b"), (name: "x", call: "a.b")])"#;
        assert!(error(twice).contains("two rules are named `x`"));
        // A misspelt key is an error, not ignored.
        assert!(error(r#"(rules: [(name: "x", cal: "a.b")])"#).contains("cal"));
    }
}
