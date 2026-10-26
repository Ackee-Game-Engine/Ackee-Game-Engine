//! What a scene says about its agents (Phase 45): a `blackboard` of typed keys, a `behaviour`
//! tree to run, `perception` of what is around, and `perceivable` for what can be seen; and
//! (Phase 87a) a `state_machine` graph to run. The
//! engine's `ackee_engine::ai` runs them; this is only what a scene file says.

use std::collections::BTreeMap;

use ackee_reflect::Reflect;
use serde::{Deserialize, Serialize};

use crate::format::PropertyLiteral;

/// The type of a blackboard key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Reflect)]
pub enum BlackboardKeyType {
    #[default]
    Bool,
    Int,
    Float,
    Vector,
    Entity,
    Name,
}

/// One key of a blackboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlackboardKeyDesc {
    pub name: String,
    #[serde(rename = "type")]
    pub type_: BlackboardKeyType,
    /// The value it starts with; the type's zero without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<PropertyLiteral>,
    /// Sent from the server to clients in networked play, as replicated properties are.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub replicated: bool,
}

impl Default for BlackboardKeyDesc {
    fn default() -> Self {
        Self {
            name: String::new(),
            type_: BlackboardKeyType::Bool,
            default: None,
            replicated: false,
        }
    }
}

/// A `blackboard` entity section: an agent's memory, typed keys that every gameplay language,
/// behaviour trees and perception read and write.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlackboardDesc {
    pub keys: Vec<BlackboardKeyDesc>,
}

/// A `behaviour` entity section: the `*.behaviour.ron` tree the agent runs on the fixed step.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct BehaviourDesc {
    /// The tree, relative to the asset directory.
    pub tree: String,
    /// Whether it runs from the start; gameplay can start and stop it.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub running: bool,
}

/// A `state_machine` entity section (Phase 87a): the `*.states.ron` graph the entity runs on
/// the fixed step.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct StateMachineDesc {
    /// The graph, relative to the asset directory.
    pub machine: String,
    /// Whether it runs from the start; gameplay can start and stop it.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub running: bool,
}

fn yes() -> bool {
    true
}

fn is_yes(value: &bool) -> bool {
    *value
}

/// Sight: a cone in front of the agent's eye, a range, and a line of sight on layers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct SightDesc {
    /// Metres.
    #[reflect(range(0.0, 1000.0), step = 0.5)]
    pub range: f32,
    /// The cone's whole width, in degrees.
    #[reflect(range(0.0, 360.0), step = 1.0)]
    pub angle: f32,
    /// The eye, above the entity's origin, in metres.
    #[reflect(range(0.0, 10.0), step = 0.05)]
    pub eye_height: f32,
    /// The collision layers that block sight; empty is every layer.
    pub layers: Vec<String>,
}

impl Default for SightDesc {
    fn default() -> Self {
        Self {
            range: 20.0,
            angle: 120.0,
            eye_height: 1.6,
            layers: Vec::new(),
        }
    }
}

/// Hearing: noises within their loudness of the agent, scaled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct HearingDesc {
    /// How far the agent hears, as a share of a noise's loudness: 2 hears twice as far.
    #[reflect(range(0.0, 10.0), step = 0.05)]
    pub sensitivity: f32,
}

impl Default for HearingDesc {
    fn default() -> Self {
        Self { sensitivity: 1.0 }
    }
}

/// A `perception` entity section: what the agent sees, hears and feels, remembered for a time
/// and handed to its blackboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerceptionDesc {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sight: Option<SightDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hearing: Option<HearingDesc>,
    /// Damage events are felt (a `perception_damage` naming the agent).
    pub damage: bool,
    /// Touch (Phase 87f): what the agent's collider is in contact with, on a team it
    /// perceives, and touches gameplay reports, are felt.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub touch: bool,
    /// The team sense (Phase 87f): what teammates within a radius saw, felt or touched this
    /// step is known to the agent too, as a weaker sense than its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_sense: Option<TeamSenseDesc>,
    /// Seconds a stimulus is remembered after it was last sensed.
    pub memory: f32,
    /// The teams it perceives; empty is every team but its own.
    pub teams: Vec<String>,
    /// The blackboard key that gets the target it is most aware of (an entity), and the one
    /// that gets where it last sensed it (a vector). Left out, the blackboard is not written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location_key: Option<String>,
}

/// The team sense: how far a teammate's knowledge carries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct TeamSenseDesc {
    /// Metres between the agents' eyes.
    #[reflect(range(0.0, 1000.0), step = 0.5)]
    pub radius: f32,
}

impl Default for TeamSenseDesc {
    fn default() -> Self {
        Self { radius: 20.0 }
    }
}

impl Default for PerceptionDesc {
    fn default() -> Self {
        Self {
            sight: Some(SightDesc::default()),
            hearing: None,
            damage: true,
            touch: false,
            team_sense: None,
            memory: 5.0,
            teams: Vec::new(),
            target_key: None,
            location_key: None,
        }
    }
}

/// A `perceivable` entity section: what agents' sight can find, and on which team.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct PerceivableDesc {
    pub team: String,
    /// Where an agent looks at, above the origin, in metres.
    #[reflect(range(0.0, 10.0), step = 0.05)]
    pub height: f32,
}

impl Default for PerceivableDesc {
    fn default() -> Self {
        Self {
            team: "player".into(),
            height: 1.0,
        }
    }
}

/// A key's value as a blackboard holds it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BlackboardValue {
    Bool(bool),
    Int(i32),
    Float(f32),
    Vector([f32; 3]),
    /// Entity bits (generation high, index low); 0 is none.
    Entity(u64),
    Name(String),
}

impl BlackboardValue {
    /// The type's zero.
    pub fn zero(type_: BlackboardKeyType) -> Self {
        match type_ {
            BlackboardKeyType::Bool => Self::Bool(false),
            BlackboardKeyType::Int => Self::Int(0),
            BlackboardKeyType::Float => Self::Float(0.0),
            BlackboardKeyType::Vector => Self::Vector([0.0; 3]),
            BlackboardKeyType::Entity => Self::Entity(0),
            BlackboardKeyType::Name => Self::Name(String::new()),
        }
    }

    pub fn type_(&self) -> BlackboardKeyType {
        match self {
            Self::Bool(_) => BlackboardKeyType::Bool,
            Self::Int(_) => BlackboardKeyType::Int,
            Self::Float(_) => BlackboardKeyType::Float,
            Self::Vector(_) => BlackboardKeyType::Vector,
            Self::Entity(_) => BlackboardKeyType::Entity,
            Self::Name(_) => BlackboardKeyType::Name,
        }
    }

    /// A literal of `type_` as a value; `None` when it does not fit. Entity literals are not
    /// resolved here (a blackboard's entity keys start as none).
    pub fn from_literal(type_: BlackboardKeyType, literal: &PropertyLiteral) -> Option<Self> {
        Some(match (type_, literal) {
            (BlackboardKeyType::Bool, PropertyLiteral::Bool(b)) => Self::Bool(*b),
            (BlackboardKeyType::Int, PropertyLiteral::Number(n)) if n.fract() == 0.0 => {
                Self::Int(i32::try_from(*n as i64).ok()?)
            }
            (BlackboardKeyType::Float, PropertyLiteral::Number(n)) => Self::Float(*n as f32),
            (BlackboardKeyType::Vector, PropertyLiteral::Vector(v)) if v.len() == 3 => {
                Self::Vector([v[0] as f32, v[1] as f32, v[2] as f32])
            }
            (BlackboardKeyType::Name, PropertyLiteral::Text(t)) => Self::Name(t.clone()),
            (BlackboardKeyType::Entity, PropertyLiteral::Number(n)) if *n == 0.0 => Self::Entity(0),
            _ => return None,
        })
    }
}

/// The keys a [`BlackboardDesc`] starts with, by name. A key declared twice takes the first.
pub fn initial_values(desc: &BlackboardDesc) -> BTreeMap<String, BlackboardValue> {
    let mut values = BTreeMap::new();
    for key in &desc.keys {
        let value = key
            .default
            .as_ref()
            .and_then(|literal| BlackboardValue::from_literal(key.type_, literal))
            .unwrap_or_else(|| BlackboardValue::zero(key.type_));
        values.entry(key.name.clone()).or_insert(value);
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_start_at_their_defaults_or_their_type_zero() {
        let desc: BlackboardDesc = ron::from_str(
            r#"(keys: [
                (name: "alert", type: Bool, default: Some(true)),
                (name: "ammo", type: Int, default: Some(12)),
                (name: "home", type: Vector, default: Some((1.0, 2.0, 3.0))),
                (name: "target", type: Entity),
                (name: "mood", type: Name, default: Some("calm")),
                (name: "bad", type: Int, default: Some("twelve")),
            ])"#,
        )
        .unwrap();
        let values = initial_values(&desc);
        assert_eq!(values["alert"], BlackboardValue::Bool(true));
        assert_eq!(values["ammo"], BlackboardValue::Int(12));
        assert_eq!(values["home"], BlackboardValue::Vector([1.0, 2.0, 3.0]));
        assert_eq!(values["target"], BlackboardValue::Entity(0));
        assert_eq!(values["mood"], BlackboardValue::Name("calm".into()));
        assert_eq!(
            values["bad"],
            BlackboardValue::Int(0),
            "a default that does not fit"
        );
    }
}
