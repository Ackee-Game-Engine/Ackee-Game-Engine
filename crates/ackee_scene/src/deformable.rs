//! What a scene says of an entity that dents, and of the parts that come off it (ABI 1.66, ADR
//! 0167).

use ackee_reflect::Reflect;
use serde::{Deserialize, Serialize};

/// An entity whose mesh is dented by what it hits. Its collider keeps its shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct DeformableDesc {
    /// The change of speed an impact does nothing below, metres a second.
    #[reflect(range(0.0, 100.0), step = 0.1)]
    pub harmless: f32,
    /// Metres it gives for each metre a second past that.
    #[reflect(range(0.0, 1.0), step = 0.005)]
    pub give: f32,
    /// How far about an impact it is dented, and how deep at most, metres.
    #[reflect(range(0.01, 20.0), step = 0.05)]
    pub radius: f32,
    #[reflect(range(0.0, 10.0), step = 0.01)]
    pub deepest: f32,
    /// What comes off it or breaks.
    pub parts: Vec<DeformPartDesc>,
    /// The dents it has, in a save.
    #[reflect(hidden)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dents: Vec<DentDesc>,
}

impl Default for DeformableDesc {
    fn default() -> Self {
        Self {
            harmless: 1.5,
            give: 0.03,
            radius: 0.7,
            deepest: 0.35,
            parts: Vec::new(),
            dents: Vec::new(),
        }
    }
}

/// A part of a [`DeformableDesc`]: an entity below it, which dents with it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct DeformPartDesc {
    /// The name of the entity.
    pub name: String,
    /// The changes of speed past the harmless one, added up, that it takes near it; any number at 0.
    #[reflect(range(0.0, 1000.0), step = 0.5)]
    pub holds: f32,
    /// It breaks and is seen no more, where another comes off as a body.
    pub glass: bool,
    /// Half the size of the body it comes off as, and its mass in kilograms. A part with a
    /// collider of its own keeps that.
    pub half_extents: [f32; 3],
    pub mass: f32,
    /// How much of `holds` it has taken, in a save, and whether it is broken.
    #[reflect(hidden)]
    #[serde(skip_serializing_if = "is_none")]
    pub taken: f32,
    #[reflect(hidden)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub broken: bool,
}

fn is_none(v: &f32) -> bool {
    *v == 0.0
}

impl Default for DeformPartDesc {
    fn default() -> Self {
        Self {
            name: String::new(),
            holds: 10.0,
            glass: false,
            half_extents: [0.3, 0.1, 0.3],
            mass: 15.0,
            taken: 0.0,
            broken: false,
        }
    }
}

/// A dent, in the entity's own space.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct DentDesc {
    pub at: [f32; 3],
    /// Which way and how far it goes in, metres.
    pub push: [f32; 3],
    pub radius: f32,
}
